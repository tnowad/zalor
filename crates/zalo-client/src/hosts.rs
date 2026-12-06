//! Domain types and the host map (`docs/re/pc-network.md` §1.1, §1.2).
//!
//! Every endpoint has a domain type. The host list for each type comes from
//! `zpw_service_map_v3` in the `getLoginInfo` / `getServerInfo` response;
//! `zpw_service_map_new` optionally names the preferred host. The official
//! domain manager rotates to the next host on HTTP 4xx/5xx (at most once per
//! 5 s) and goes back to the main host after 300 s; [`HostMap`] does the same
//! and also rotates on connect errors.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default auth host (`DEFAULT_AUTH_DOMAIN` in Zalo PC's main.js).
pub const DEFAULT_AUTH_HOST: &str = "https://wpa.zaloapp.com";
/// Second auth host tried on failover. zca-js and the web client use it.
pub const FALLBACK_AUTH_HOST: &str = "https://wpa.chat.zalo.me";

/// Minimum time between two host switches for one domain type.
pub const SWITCH_THROTTLE: Duration = Duration::from_secs(5);
/// After this long on a backup host, go back to the main host.
pub const REVERT_TO_MAIN_AFTER: Duration = Duration::from_mins(5);

macro_rules! domain_types {
    ($( $(#[$doc:meta])* $variant:ident => $key:literal ),+ $(,)?) => {
        /// A domain type: the key that selects a host list in the service map.
        ///
        /// Variant names follow the DLMS enum keys used as Appendix A headings
        /// (`CHAT_E2EE` -> `ChatE2ee`); [`DomainType::service_key`] is the
        /// service-map key (`chat_e2e`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum DomainType {
            $( $(#[$doc])* #[serde(rename = $key)] $variant, )+
        }

        impl DomainType {
            pub const ALL: &'static [DomainType] = &[$(DomainType::$variant),+];

            /// The key in `zpw_service_map_v3` / `zpw_service_map_new`.
            pub fn service_key(self) -> &'static str {
                match self { $(DomainType::$variant => $key,)+ }
            }

            pub fn from_service_key(key: &str) -> Option<Self> {
                match key { $($key => Some(DomainType::$variant),)+ _ => None }
            }
        }
    };
}

domain_types! {
    /// `config.authDomain`; not part of the service map.
    Auth => "auth",
    Alias => "alias",
    Chat => "chat",
    Conversation => "conversation",
    File => "file",
    /// `PHOTO` in Appendix A.
    Photo => "up_file",
    /// `PHOTO_ORIGINAL` in Appendix A.
    PhotoOriginal => "zcloud_up_file",
    Friend => "friend",
    FriendBoard => "friend_board",
    Group => "group",
    GroupBoard => "group_board",
    GroupPoll => "group_poll",
    Label => "label",
    MediaStore => "media_store",
    MediaStoreSend2me => "media_store_send2me",
    OtherContact => "other_contact",
    Profile => "profile",
    SpContact => "sp_contact",
    Sticker => "sticker",
    VoiceCall => "voice_call",
    FriendLan => "friendLan",
    /// `BOARD` in Appendix A.
    Board => "boards",
    Reaction => "reaction",
    AutoReply => "auto_reply",
    QuickMessage => "quick_message",
    RecentSearch => "recent_search",
    Catalog => "catalog",
    /// `GROUP_CLOUD` in Appendix A.
    GroupCloud => "group_cloud_message",
    /// `CHAT_E2EE` in Appendix A.
    ChatE2ee => "chat_e2e",
    /// `CHAT_E2EE_GROUP` in Appendix A.
    ChatE2eeGroup => "group_e2e",
    QrCode => "qr_code",
    SyncAction => "sync_action",
    PushAct => "push_act",
    Zcloud => "zcloud",
    Zfamily => "zfamily",
    FallbackLp => "fallback_LP",
    /// `ZINSTANT_MSG` in Appendix A.
    ZinstantMsg => "zimsg",
    Consent => "consent",
    Aext => "aext",
    Maintenance => "maintenance",
    BackupPcMobile => "backuppcmobile",
    EmojiStt => "emoji_stt",
    AiFeatures => "ai_features",
    Banner => "banner",
}

impl DomainType {
    /// Hosts used when the service map has none for this type (the
    /// hard-coded fallbacks in the official getters, §1.1).
    ///
    /// `aext` has none here: the getter's fallback (`aextra-wpa.chat.zalo.me`,
    /// §1.1) is not the host the server hands out in `zpw_service_map_v3.aext`
    /// (`docs/re/capture-2026-12-06-qr-login.md` §2.6, M4), and every `aext`
    /// call (`/api/exta/rnw`, `/api/devices/linked`, kickout info) runs after
    /// login, when the map from `getLoginInfo` is loaded. A missing map is
    /// then [`crate::Error::NoHost`] rather than a request to a stale host.
    pub fn default_hosts(self) -> &'static [&'static str] {
        match self {
            Self::Auth => &[DEFAULT_AUTH_HOST, FALLBACK_AUTH_HOST],
            Self::Zcloud => &["https://zcld.chat.zalo.me"],
            Self::Zfamily => &["https://zfml.chat.zalo.me"],
            Self::ZinstantMsg => &["https://zimsg.chat.zalo.me"],
            Self::Consent => &["https://consent.zalo.me"],
            Self::Maintenance => &["https://maint.chat.zalo.me"],
            Self::BackupPcMobile => &["https://bkpc2mb.zaloapp.com"],
            _ => &[],
        }
    }
}

/// Hosts for one domain type plus failover state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEntry {
    pub hosts: Vec<String>,
    /// Index of the main (preferred) host.
    #[serde(default)]
    pub main: usize,
    /// Index of the host currently in use.
    #[serde(default)]
    pub active: usize,
    #[serde(skip)]
    switched_at: Option<Instant>,
}

impl HostEntry {
    pub fn new(hosts: Vec<String>) -> Self {
        Self {
            hosts,
            main: 0,
            active: 0,
            switched_at: None,
        }
    }

    fn clamp(&mut self) {
        if self.main >= self.hosts.len() {
            self.main = 0;
        }
        if self.active >= self.hosts.len() {
            self.active = self.main;
        }
    }
}

/// Domain type -> hosts, plus the realtime URL lists from the login response.
///
/// Keys are service-map keys, so types this crate does not know yet are kept
/// as well.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostMap {
    #[serde(default)]
    services: BTreeMap<String, HostEntry>,
    /// `zpw_ws`: websocket URLs.
    #[serde(default)]
    pub ws: Vec<String>,
    /// `zpw_chts_new`: chat long-poll URLs.
    #[serde(default)]
    pub chat_polling: Vec<String>,
    /// `zpw_ctrs_new`: control long-poll URLs.
    #[serde(default)]
    pub ctrl_polling: Vec<String>,
}

impl HostMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// A map filled from a `getLoginInfo` / `getServerInfo` `data` object.
    pub fn from_login(data: &Value) -> Self {
        let mut m = Self::new();
        m.apply_login(data);
        m
    }

    /// Merges `zpw_service_map_v3`, `zpw_service_map_new`, `zpw_ws`,
    /// `zpw_chts_new` and `zpw_ctrs_new` from a login/server-info `data`
    /// object (`mergeServicesMap_v3`). Missing or empty fields leave the
    /// current values alone.
    pub fn apply_login(&mut self, data: &Value) {
        if let Some(Value::Object(map)) = data.get("zpw_service_map_v3") {
            for (key, v) in map {
                let hosts = host_list(v);
                if hosts.is_empty() {
                    continue;
                }
                let old = self.services.get(key);
                let keep = old.is_some_and(|e| e.hosts == hosts);
                if !keep {
                    self.services.insert(key.clone(), HostEntry::new(hosts));
                }
            }
        }
        if let Some(Value::Object(map)) = data.get("zpw_service_map_new") {
            for (key, v) in map {
                if let Some(preferred) = host_list(v).into_iter().next() {
                    self.set_preferred(key, preferred);
                }
            }
        }
        for (field, target) in [
            ("zpw_ws", &mut self.ws),
            ("zpw_chts_new", &mut self.chat_polling),
            ("zpw_ctrs_new", &mut self.ctrl_polling),
        ] {
            let list = data.get(field).map(url_list).unwrap_or_default();
            if !list.is_empty() {
                *target = list;
            }
        }
    }

    fn set_preferred(&mut self, key: &str, host: String) {
        let entry = self
            .services
            .entry(key.to_owned())
            .or_insert_with(|| HostEntry::new(Vec::new()));
        let idx = if let Some(i) = entry.hosts.iter().position(|h| *h == host) {
            i
        } else {
            entry.hosts.insert(0, host);
            0
        };
        entry.main = idx;
        entry.active = idx;
        entry.switched_at = None;
    }

    /// Replaces the host list for a domain type (e.g. a `zauthdm` override).
    pub fn set_hosts(&mut self, domain: DomainType, hosts: impl IntoIterator<Item = String>) {
        let hosts: Vec<String> = hosts
            .into_iter()
            .filter_map(|h| normalize_host(&h))
            .collect();
        self.services
            .insert(domain.service_key().to_owned(), HostEntry::new(hosts));
    }

    /// The entry for a domain type, if the service map has one.
    pub fn entry(&self, domain: DomainType) -> Option<&HostEntry> {
        self.services.get(domain.service_key())
    }

    /// All hosts for `domain`: the service map's list, or the built-in
    /// defaults when it has none.
    pub fn hosts(&self, domain: DomainType) -> Vec<String> {
        match self.services.get(domain.service_key()) {
            Some(e) if !e.hosts.is_empty() => e.hosts.clone(),
            _ => domain
                .default_hosts()
                .iter()
                .map(|h| (*h).to_owned())
                .collect(),
        }
    }

    /// Number of hosts available for `domain`.
    pub fn host_count(&self, domain: DomainType) -> usize {
        match self.services.get(domain.service_key()) {
            Some(e) if !e.hosts.is_empty() => e.hosts.len(),
            _ => domain.default_hosts().len(),
        }
    }

    /// The host to use now (`getActiveDomain`).
    pub fn active_host(&mut self, domain: DomainType) -> Option<String> {
        self.active_host_at(domain, Instant::now())
    }

    /// [`HostMap::active_host`] with an explicit clock.
    pub fn active_host_at(&mut self, domain: DomainType, now: Instant) -> Option<String> {
        let entry = self.entry_mut(domain)?;
        entry.clamp();
        if entry.active != entry.main
            && entry
                .switched_at
                .is_some_and(|t| now.saturating_duration_since(t) >= REVERT_TO_MAIN_AFTER)
        {
            entry.active = entry.main;
            entry.switched_at = None;
        }
        entry.hosts.get(entry.active).cloned()
    }

    /// Records that `failed_host` failed (`switchDomain`). Returns `true` when
    /// the active host is now a different one, so the caller may retry.
    pub fn report_failure(&mut self, domain: DomainType, failed_host: &str) -> bool {
        self.report_failure_at(domain, failed_host, Instant::now())
    }

    /// [`HostMap::report_failure`] with an explicit clock.
    pub fn report_failure_at(
        &mut self,
        domain: DomainType,
        failed_host: &str,
        now: Instant,
    ) -> bool {
        let Some(entry) = self.entry_mut(domain) else {
            return false;
        };
        entry.clamp();
        if entry.hosts.len() < 2 {
            return false;
        }
        if entry.hosts[entry.active] != failed_host {
            // Someone already switched away from the failed host.
            return true;
        }
        if entry
            .switched_at
            .is_some_and(|t| now.saturating_duration_since(t) < SWITCH_THROTTLE)
        {
            return false;
        }
        entry.active = (entry.active + 1) % entry.hosts.len();
        entry.switched_at = Some(now);
        true
    }

    /// The entry for `domain`, created from the defaults if the service map
    /// has none. `None` when there is no host at all.
    fn entry_mut(&mut self, domain: DomainType) -> Option<&mut HostEntry> {
        let key = domain.service_key();
        let needs_default = self.services.get(key).is_none_or(|e| e.hosts.is_empty());
        if needs_default {
            let defaults = domain.default_hosts();
            if defaults.is_empty() {
                return None;
            }
            self.services.insert(
                key.to_owned(),
                HostEntry::new(defaults.iter().map(|h| (*h).to_owned()).collect()),
            );
        }
        self.services.get_mut(key)
    }
}

/// `"https://a/"`, `"a"` or `["a", "b"]` -> normalised `https://` hosts.
fn host_list(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        if let Some(h) = normalize_host(s)
            && !out.contains(&h)
        {
            out.push(h);
        }
    };
    match v {
        Value::String(s) => push(s),
        Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(push),
        _ => {}
    }
    out
}

/// Like [`host_list`] but keeps the scheme as given (`wss://`, `https://`).
fn url_list(v: &Value) -> Vec<String> {
    let items: Vec<&str> = match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<String> = Vec::new();
    for s in items {
        let s = s.trim().trim_end_matches('/');
        if !s.is_empty() && !out.iter().any(|o| o == s) {
            out.push(s.to_owned());
        }
    }
    out
}

/// Trims, drops a trailing `/` and adds `https://` when no scheme is given.
pub fn normalize_host(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    if s.contains("://") {
        Some(s.to_owned())
    } else {
        Some(format!("https://{s}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "zpw_service_map_v3": {
                "chat": ["https://tt-chat1-wpa.chat.zalo.me", "tt-chat3-wpa.api.zaloapp.com/"],
                "group": "https://tt-group-wpa.zaloapp.com",
                "future_thing": ["https://x.zalo.me"],
                "empty": []
            },
            "zpw_service_map_new": { "chat": "https://tt-chat3-wpa.api.zaloapp.com" },
            "zpw_ws": ["wss://ws1-msg.chat.zalo.me", "wss://ws2-msg.chat.zalo.me/"],
            "zpw_chts_new": ["https://lp1.chat.zalo.me"],
        })
    }

    #[test]
    fn keys_round_trip() {
        for d in DomainType::ALL {
            assert_eq!(DomainType::from_service_key(d.service_key()), Some(*d));
        }
        assert_eq!(
            serde_json::to_string(&DomainType::ChatE2ee).unwrap(),
            "\"chat_e2e\""
        );
    }

    #[test]
    fn fills_from_login_and_prefers_service_map_new() {
        let mut m = HostMap::from_login(&sample());
        assert_eq!(
            m.hosts(DomainType::Chat),
            vec![
                "https://tt-chat1-wpa.chat.zalo.me",
                "https://tt-chat3-wpa.api.zaloapp.com"
            ]
        );
        assert_eq!(
            m.active_host(DomainType::Chat).as_deref(),
            Some("https://tt-chat3-wpa.api.zaloapp.com")
        );
        assert_eq!(
            m.active_host(DomainType::Group).as_deref(),
            Some("https://tt-group-wpa.zaloapp.com")
        );
        assert_eq!(
            m.ws,
            vec!["wss://ws1-msg.chat.zalo.me", "wss://ws2-msg.chat.zalo.me"]
        );
        assert_eq!(m.chat_polling.len(), 1);
        assert!(m.active_host(DomainType::Profile).is_none());
        // Unknown keys survive.
        assert!(m.services.contains_key("future_thing"));
        assert!(!m.services.contains_key("empty"));
    }

    #[test]
    fn auth_defaults_to_wpa_zaloapp() {
        let mut m = HostMap::new();
        assert_eq!(
            m.active_host(DomainType::Auth).as_deref(),
            Some(DEFAULT_AUTH_HOST)
        );
        assert_eq!(m.host_count(DomainType::Auth), 2);
        m.set_hosts(DomainType::Auth, ["wpa.example.com".to_owned()]);
        assert_eq!(
            m.active_host(DomainType::Auth).as_deref(),
            Some("https://wpa.example.com")
        );
    }

    #[test]
    fn failover_rotates_throttles_and_reverts() {
        let mut m = HostMap::from_login(&json!({
            "zpw_service_map_v3": { "chat": ["https://a", "https://b", "https://c"] }
        }));
        let t0 = Instant::now();
        assert_eq!(
            m.active_host_at(DomainType::Chat, t0).as_deref(),
            Some("https://a")
        );
        assert!(m.report_failure_at(DomainType::Chat, "https://a", t0));
        assert_eq!(
            m.active_host_at(DomainType::Chat, t0).as_deref(),
            Some("https://b")
        );
        // A stale report for `a` does not rotate again, but the caller may retry.
        assert!(m.report_failure_at(DomainType::Chat, "https://a", t0));
        assert_eq!(
            m.active_host_at(DomainType::Chat, t0).as_deref(),
            Some("https://b")
        );
        // Within 5 s the active host is not switched again.
        assert!(!m.report_failure_at(DomainType::Chat, "https://b", t0 + Duration::from_secs(1)));
        let t1 = t0 + Duration::from_secs(6);
        assert!(m.report_failure_at(DomainType::Chat, "https://b", t1));
        assert_eq!(
            m.active_host_at(DomainType::Chat, t1).as_deref(),
            Some("https://c")
        );
        // Back to the main host after 300 s.
        let t2 = t1 + REVERT_TO_MAIN_AFTER;
        assert_eq!(
            m.active_host_at(DomainType::Chat, t2).as_deref(),
            Some("https://a")
        );
    }

    #[test]
    fn single_host_cannot_fail_over() {
        let mut m = HostMap::from_login(&json!({ "zpw_service_map_v3": { "group": "g.zalo.me" } }));
        assert!(!m.report_failure(DomainType::Group, "https://g.zalo.me"));
    }

    #[test]
    fn serde_round_trip() {
        let m = HostMap::from_login(&sample());
        let s = serde_json::to_string(&m).unwrap();
        let back: HostMap = serde_json::from_str(&s).unwrap();
        assert_eq!(m, back);
    }
}
