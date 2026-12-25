//! Contacts and conversations in the desktop's own search, with no network access.
//!
//! One D-Bus service, `io.github.tnowad.Zalor.SearchProvider`, owned by the running app, with two
//! objects:
//!
//! - `/runner`: KDE `KRunner`'s `org.kde.krunner1` (`Match`, `Actions`, `Run`), announced by
//!   `packaging/linux/io.github.tnowad.Zalor.runner.desktop`;
//! - `/io/github/tnowad/Zalor/SearchProvider`: GNOME Shell's `org.gnome.Shell.SearchProvider2`,
//!   announced by `packaging/linux/io.github.tnowad.Zalor.search-provider.ini`.
//!
//! The service has a name and paths of its own, so it does not interact with the single-instance
//! lock or any activation name of the app. Neither shell starts the app: with zalor not running
//! there is no owner of the name and the shells show nothing from it.
//!
//! Matching ([`find`]) runs over the model's caches (conversations and known profiles), folds
//! case and Vietnamese diacritics like the in-app search, and ranks by match quality, then by
//! how recent the conversation is. Activating a result sends the existing
//! [`ShellRequest::OpenConversation`], which shows and focuses the window.
//!
//! D-Bus work runs on a thread of its own and the zbus executor; the model is locked only for the
//! time of one match. Everything is gated by the "Show in desktop search" setting, read on every
//! call so a change applies at once.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use zalor_model::search::Query;
use zalor_model::{ConvId, Conversation, ConversationKind, State, UserId};
use zalor_ui::{SharedModel, ShellRequest, ShellSender};

use crate::settings::SharedSettings;

/// The well-known name of the service.
pub const BUS_NAME: &str = "io.github.tnowad.Zalor.SearchProvider";
/// The `KRunner` object (`X-Plasma-DBusRunner-Path`).
pub const RUNNER_PATH: &str = "/runner";
/// The GNOME Shell object (`ObjectPath` of the search-provider file).
pub const GNOME_PATH: &str = "/io/github/tnowad/Zalor/SearchProvider";

/// Results asked of one search.
const MAX_RESULTS: usize = 20;
/// Characters of a last message kept in the subtitle.
const SUBTITLE_CHARS: usize = 80;

/// One result, before its picture is looked up on disk.
#[derive(Clone, PartialEq, Eq)]
pub struct Hit {
    /// `c:<conversation id>` or `u:<user id>` (a friend with no conversation yet).
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub avatar_url: Option<String>,
    /// [`Query::score`]: 100 is the whole name.
    pub score: u32,
    /// Last activity of the conversation; 0 for a person without one.
    pub activity: i64,
}

zalo_redact::redacted_debug!(struct Hit { score, activity });

/// A result as the shells get it.
#[derive(Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    /// An absolute path of the cached avatar, else the app icon's name.
    pub icon: String,
    pub score: u32,
}

zalo_redact::redacted_debug!(struct Found { score });

/// What the service needs of the app. A trait so the D-Bus side is tested without a model.
pub trait Backend: Send + Sync + 'static {
    /// The results for `query` (words separated by spaces), best first. Empty when switched off.
    fn search(&self, query: &str) -> Vec<Found>;
    /// The results for exactly these ids, in this order; ones that are gone are left out.
    fn describe(&self, ids: &[String]) -> Vec<Found>;
    /// Shows the window and opens the result `id`.
    fn open(&self, id: &str);
    /// Shows the window.
    fn show(&self);
}

fn first_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or_default();
    if line.chars().count() <= SUBTITLE_CHARS {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(SUBTITLE_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// "Group · N members", or, with `previews`, the last message of a chat.
fn subtitle(conv: &Conversation, previews: bool) -> String {
    if previews && let Some(last) = &conv.last_message {
        let text = first_line(&zalor_ui::system_line::localize(&last.text));
        if !text.is_empty() {
            return text;
        }
    }
    match conv.kind {
        ConversationKind::Group { member_count } => {
            zalor_ui::i18n::tf("conv.search_group", &[("n", &member_count.to_string())])
        }
        ConversationKind::Direct { .. } => String::new(),
    }
}

fn conv_hit(conv: &Conversation, score: u32, previews: bool) -> Hit {
    Hit {
        id: format!("c:{}", conv.id.as_str()),
        name: conv.name.clone(),
        subtitle: subtitle(conv, previews),
        avatar_url: conv.avatar_url.clone(),
        score,
        activity: conv.last_activity.0,
    }
}

/// The conversations and friends of `state` matching `raw`, best first: by match quality, then
/// the most recent conversation, then by name. Hidden conversations (behind the PIN) are never
/// listed. A friend with a conversation is that conversation's one result.
pub fn find(state: &State, raw: &str, limit: usize, previews: bool) -> Vec<Hit> {
    let Some(q) = Query::new(raw) else {
        return Vec::new();
    };
    let mut hits: Vec<Hit> = Vec::new();
    let mut peers: HashSet<&UserId> = HashSet::new();
    for conv in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        if let ConversationKind::Direct { peer } = &conv.kind {
            peers.insert(peer);
        }
        if let Some(score) = q.score(&conv.name) {
            hits.push(conv_hit(conv, score, previews));
        }
    }
    for p in state.profiles() {
        // Hidden or not, a person who has a conversation is found through it.
        if peers.contains(&p.user_id) || state.direct_conversation(&p.user_id).is_some() {
            continue;
        }
        if let Some(score) = q.score(&p.display_name) {
            hits.push(Hit {
                id: format!("u:{}", p.user_id.as_str()),
                name: p.display_name.clone(),
                subtitle: String::new(),
                avatar_url: p.avatar_url.clone(),
                score,
                activity: 0,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(b.activity.cmp(&a.activity))
            .then_with(|| a.name.cmp(&b.name))
    });
    hits.truncate(limit);
    hits
}

/// The hits for result ids handed out earlier, in the order asked.
pub fn describe(state: &State, ids: &[String], previews: bool) -> Vec<Hit> {
    ids.iter()
        .filter_map(|id| {
            if let Some(conv) = id.strip_prefix("c:") {
                let conv = state.conversation(&ConvId::new(conv))?;
                (!state.is_hidden(&conv.id)).then(|| conv_hit(conv, 0, previews))
            } else if let Some(user) = id.strip_prefix("u:") {
                let user = UserId::new(user);
                // The id may be older than the hiding of the person's chat.
                if state
                    .direct_conversation(&user)
                    .is_some_and(|c| state.is_hidden(c))
                {
                    return None;
                }
                let p = state.profiles().find(|p| p.user_id == user)?;
                Some(Hit {
                    id: id.clone(),
                    name: p.display_name.clone(),
                    subtitle: String::new(),
                    avatar_url: p.avatar_url.clone(),
                    score: 0,
                    activity: 0,
                })
            } else {
                None
            }
        })
        .collect()
}

/// The picture of a result: the cached avatar's file, else the app icon.
fn found(hit: Hit) -> Found {
    let icon = hit
        .avatar_url
        .as_deref()
        .and_then(crate::real::cached_picture_path)
        .map_or_else(
            || crate::notify::DESKTOP_ENTRY.to_owned(),
            |p: PathBuf| p.to_string_lossy().into_owned(),
        );
    Found {
        id: hit.id,
        name: hit.name,
        subtitle: hit.subtitle,
        icon,
        score: hit.score,
    }
}

/// The app's side of the service: the model's caches, the setting and the window.
pub struct ModelBackend {
    pub model: SharedModel,
    pub settings: SharedSettings,
    pub shell: ShellSender,
}

impl ModelBackend {
    fn enabled(&self) -> bool {
        // Locked: the desktop's search finds nothing and opens nothing.
        self.settings.get().desktop_search && !zalor_ui::app_lock_ui::is_locked()
    }
}

impl Backend for ModelBackend {
    fn search(&self, query: &str) -> Vec<Found> {
        if !self.enabled() {
            return Vec::new();
        }
        let previews = self.settings.get().desktop_search_previews;
        let hits = find(self.model.lock().state(), query, MAX_RESULTS, previews);
        hits.into_iter().map(found).collect()
    }

    fn describe(&self, ids: &[String]) -> Vec<Found> {
        if !self.enabled() {
            return Vec::new();
        }
        let previews = self.settings.get().desktop_search_previews;
        let hits = describe(self.model.lock().state(), ids, previews);
        hits.into_iter().map(found).collect()
    }

    fn open(&self, id: &str) {
        if !self.enabled() {
            return;
        }
        if let Some(conv) = id.strip_prefix("c:") {
            self.shell
                .send(ShellRequest::OpenConversation(ConvId::new(conv)));
        } else if let Some(user) = id.strip_prefix("u:") {
            // A friend with no conversation yet: make the empty one, as the Contacts page does.
            let opened = {
                let mut core = self.model.lock();
                let opened = core.state_mut().open_direct(&UserId::new(user), None, None);
                if let Some((_, commands)) = &opened {
                    core.dispatch_all(commands.iter().cloned());
                }
                opened
            };
            match opened {
                Some((conv, _)) => {
                    self.shell.send(ShellRequest::OpenConversation(conv));
                }
                None => {
                    self.shell.send(ShellRequest::Show);
                }
            }
        }
    }

    fn show(&self) {
        if self.enabled() {
            self.shell.send(ShellRequest::Show);
        }
    }
}

/// The running service; dropping it takes the name off the bus.
pub struct Service {
    _stop: std::sync::mpsc::Sender<()>,
}

impl Service {
    /// Connects to the session bus on a thread of its own and serves `backend`. `None` when
    /// there is no thread; a missing bus or a taken name is only logged.
    pub fn spawn(backend: Arc<dyn Backend>) -> Option<Self> {
        imp::spawn(backend, None)
    }
}

#[cfg(target_os = "linux")]
#[allow(
    clippy::needless_pass_by_value,
    clippy::unused_self,
    clippy::used_underscore_binding,
    reason = "zbus passes arguments by value and by name"
)]
mod imp {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::mpsc;

    use zbus::blocking::connection::Builder;
    use zbus::zvariant::Value;

    use super::{BUS_NAME, Backend, GNOME_PATH, RUNNER_PATH, Service};

    /// `KRunner`'s `Plasma::QueryMatch::Type` values.
    const POSSIBLE_MATCH: i32 = 30;
    const EXACT_MATCH: i32 = 100;
    /// A `KRunner` result: id, text, icon, type, relevance, properties.
    type RunnerMatch = (
        String,
        String,
        String,
        i32,
        f64,
        HashMap<String, Value<'static>>,
    );

    struct Runner(Arc<dyn Backend>);

    /// `org.kde.krunner1`.
    #[zbus::interface(name = "org.kde.krunner1")]
    impl Runner {
        #[zbus(name = "Match")]
        fn match_query(&self, query: &str) -> Vec<RunnerMatch> {
            self.0
                .search(query)
                .into_iter()
                .map(|f| {
                    let mut props: HashMap<String, Value<'static>> = HashMap::new();
                    if !f.subtitle.is_empty() {
                        props.insert("subtext".into(), Value::from(f.subtitle));
                    }
                    let kind = if f.score >= 100 {
                        EXACT_MATCH
                    } else {
                        POSSIBLE_MATCH
                    };
                    (
                        f.id,
                        f.name,
                        f.icon,
                        kind,
                        f64::from(f.score) / 100.0,
                        props,
                    )
                })
                .collect()
        }

        fn actions(&self) -> Vec<(String, String, String)> {
            Vec::new()
        }

        fn run(&self, match_id: &str, _action_id: &str) {
            self.0.open(match_id);
        }
    }

    struct Gnome(Arc<dyn Backend>);

    impl Gnome {
        fn ids(&self, terms: &[String]) -> Vec<String> {
            self.0
                .search(&terms.join(" "))
                .into_iter()
                .map(|f| f.id)
                .collect()
        }
    }

    /// `org.gnome.Shell.SearchProvider2`.
    #[zbus::interface(name = "org.gnome.Shell.SearchProvider2")]
    impl Gnome {
        fn get_initial_result_set(&self, terms: Vec<String>) -> Vec<String> {
            self.ids(&terms)
        }

        /// A longer query only narrows the earlier results, but searching afresh is as cheap
        /// and also covers a changed cache.
        fn get_subsearch_result_set(
            &self,
            previous_results: Vec<String>,
            terms: Vec<String>,
        ) -> Vec<String> {
            let _ = previous_results;
            self.ids(&terms)
        }

        fn get_result_metas(
            &self,
            identifiers: Vec<String>,
        ) -> Vec<HashMap<String, Value<'static>>> {
            self.0
                .describe(&identifiers)
                .into_iter()
                .map(|f| {
                    let mut meta: HashMap<String, Value<'static>> = HashMap::new();
                    meta.insert("id".into(), Value::from(f.id));
                    meta.insert("name".into(), Value::from(f.name));
                    meta.insert("description".into(), Value::from(f.subtitle));
                    // A serialized GIcon: a file path or a themed icon name.
                    meta.insert("gicon".into(), Value::from(f.icon));
                    meta
                })
                .collect()
        }

        fn activate_result(&self, identifier: &str, _terms: Vec<String>, _timestamp: u32) {
            self.0.open(identifier);
        }

        fn launch_search(&self, _terms: Vec<String>, _timestamp: u32) {
            self.0.show();
        }
    }

    fn serve(
        builder: Builder<'static>,
        backend: Arc<dyn Backend>,
    ) -> zbus::Result<zbus::blocking::Connection> {
        builder
            .name(BUS_NAME)?
            .serve_at(RUNNER_PATH, Runner(Arc::clone(&backend)))?
            .serve_at(GNOME_PATH, Gnome(backend))?
            .build()
    }

    /// `address`: a bus other than the session bus (tests).
    pub(super) fn spawn(backend: Arc<dyn Backend>, address: Option<String>) -> Option<Service> {
        let (stop, parked) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("zalor-search".into())
            .spawn(move || {
                let builder = match &address {
                    Some(a) => Builder::address(a.as_str()),
                    None => Builder::session(),
                };
                let conn = match builder.and_then(|b| serve(b, backend)) {
                    Ok(conn) => conn,
                    Err(e) => {
                        log::debug!("desktop search is not offered: {e}");
                        return;
                    }
                };
                log::debug!("desktop search served as {BUS_NAME}");
                // Holds the name until the service is dropped.
                let _ = parked.recv();
                drop(conn);
            })
            .map_err(|e| log::debug!("cannot start the desktop search thread: {e}"))
            .ok()?;
        Some(Service { _stop: stop })
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::sync::Arc;

    use super::{Backend, Service};

    pub(super) fn spawn(_backend: Arc<dyn Backend>, _address: Option<String>) -> Option<Service> {
        None
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, Preview, Profile, Timestamp,
    };

    use super::*;

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let direct = |id: &str, peer: &str, name: &str, at: i64, text: Option<&str>| {
            let mut c = Conversation::new(
                ConvId::new(id),
                ConversationKind::Direct {
                    peer: UserId::new(peer),
                },
                name,
            );
            c.last_activity = Timestamp(at);
            c.last_message = text.map(|t| Preview {
                sender: UserId::new(peer),
                text: t.into(),
                ts: Timestamp(at),
            });
            c
        };
        let mut group = Conversation::new(
            ConvId::new("g1"),
            ConversationKind::Group { member_count: 7 },
            "Nhóm Gia Đình",
        );
        group.last_activity = Timestamp(300);
        s.apply(ClientEvent::ConversationsLoaded(vec![
            direct(
                "d1",
                "u1",
                "Nguyễn Văn An",
                100,
                Some("hẹn mai nhé\nsecond line"),
            ),
            direct("d2", "u2", "Trần Thị Ánh", 900, None),
            direct("d3", "u3", "An Nhiên", 500, Some("ok")),
            group,
        ]));
        let profile = |id: &str, name: &str| Profile {
            user_id: UserId::new(id),
            display_name: name.into(),
            avatar_url: Some(format!("https://example.test/{id}.jpg")),
        };
        s.apply(ClientEvent::ProfilesLoaded(vec![
            profile("u1", "Nguyễn Văn An"),
            profile("u9", "Lê Anh Dũng"),
        ]));
        s
    }

    fn names(hits: &[Hit]) -> Vec<&str> {
        hits.iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn matches_without_diacritics() {
        let s = state();
        assert_eq!(names(&find(&s, "thi anh", 10, false)), ["Trần Thị Ánh"]);
        assert_eq!(names(&find(&s, "gia dinh", 10, false)), ["Nhóm Gia Đình"]);
        assert_eq!(names(&find(&s, "GIA ĐÌNH", 10, false)), ["Nhóm Gia Đình"]);
        assert_eq!(names(&find(&s, "nguyen van", 10, false)), ["Nguyễn Văn An"]);
        assert!(find(&s, "zzz", 10, false).is_empty());
        assert!(find(&s, "   ", 10, false).is_empty());
    }

    #[test]
    fn better_matches_first_then_recent_conversations() {
        let s = state();
        // "An Nhiên" starts with the query. The other three only have a word starting with it:
        // the more recent conversation first, the friend with no conversation last.
        let hits = find(&s, "an", 10, false);
        assert_eq!(
            names(&hits),
            ["An Nhiên", "Trần Thị Ánh", "Nguyễn Văn An", "Lê Anh Dũng"]
        );
    }

    #[test]
    fn recency_breaks_ties() {
        let mut s = State::new();
        let mut a = Conversation::new(
            ConvId::new("old"),
            ConversationKind::Group { member_count: 3 },
            "Team Old",
        );
        a.last_activity = Timestamp(10);
        let mut b = Conversation::new(
            ConvId::new("new"),
            ConversationKind::Group { member_count: 3 },
            "Team New",
        );
        b.last_activity = Timestamp(20);
        s.apply(ClientEvent::ConversationsLoaded(vec![a, b]));
        let hits = find(&s, "team", 10, false);
        assert_eq!(names(&hits), ["Team New", "Team Old"]);
        assert_eq!(find(&s, "team", 1, false).len(), 1);
    }

    #[test]
    fn a_friend_with_a_conversation_is_one_result() {
        let s = state();
        let hits = find(&s, "nguyen van an", 10, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "c:d1");
        assert_eq!(hits[0].score, 100);
    }

    #[test]
    fn friends_without_a_conversation_are_found() {
        let s = state();
        let hits = find(&s, "dung", 10, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "u:u9");
        assert_eq!(hits[0].activity, 0);
        assert_eq!(
            hits[0].avatar_url.as_deref(),
            Some("https://example.test/u9.jpg")
        );
    }

    #[test]
    fn subtitles() {
        zalor_ui::i18n::set_language(zalor_ui::Lang::En);
        let s = state();
        let by_id = |id: &str| describe(&s, &[id.to_owned()], true).remove(0);
        // The last message, first line only.
        assert_eq!(by_id("c:d1").subtitle, "hẹn mai nhé");
        assert_eq!(by_id("c:g1").subtitle, "Group · 7 members");
        // No message and not a group: nothing.
        assert_eq!(by_id("c:d2").subtitle, "");
        let long = first_line(&"x".repeat(200));
        assert_eq!(long.chars().count(), SUBTITLE_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn describe_keeps_order_and_drops_unknown_ids() {
        let s = state();
        let ids = ["c:g1", "c:nope", "bogus", "u:u9", "c:d1"].map(String::from);
        let got = describe(&s, &ids, false);
        assert_eq!(
            got.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            ["c:g1", "u:u9", "c:d1"]
        );
    }

    #[test]
    fn messages_are_shown_only_when_asked_for() {
        let s = state();
        let hit = describe(&s, &["c:d1".to_owned()], false).remove(0);
        assert_eq!(hit.subtitle, "");
        let found = find(&s, "nguyen van an", 10, false);
        assert_eq!(found[0].subtitle, "");
    }

    #[test]
    fn the_service_gives_names_only_until_previews_are_switched_on() {
        use crate::settings::{Settings, SharedSettings};
        let (tx, _rx) = std::sync::mpsc::channel::<zalor_model::Command>();
        let model = SharedModel::new(Box::new(tx), &zalor_ui::ModelOptions::default());
        *model.lock().state_mut() = state();
        let (shell, _requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let backend = ModelBackend {
            model,
            settings: SharedSettings::new(Settings::default(), None),
            shell,
        };
        assert_eq!(backend.search("nguyen van an")[0].subtitle, "");
        backend
            .settings
            .update(|s| s.desktop_search_previews = true);
        assert_eq!(backend.search("nguyen van an")[0].subtitle, "hẹn mai nhé");
    }

    #[test]
    fn a_hidden_persons_name_is_not_given_for_an_older_id() {
        let mut s = state();
        s.hide_conversation(&ConvId::new("d2"), true);
        let peer = match &s.conversation(&ConvId::new("d2")).unwrap().kind {
            ConversationKind::Direct { peer } => peer.as_str().to_owned(),
            ConversationKind::Group { .. } => unreachable!("d2 is direct"),
        };
        assert!(describe(&s, &[format!("u:{peer}")], false).is_empty());
    }

    #[test]
    fn hidden_conversations_are_not_offered() {
        let mut s = state();
        s.hide_conversation(&ConvId::new("d2"), true);
        assert!(s.is_hidden(&ConvId::new("d2")));
        assert!(find(&s, "thi anh", 10, false).is_empty());
        assert!(describe(&s, &["c:d2".to_owned()], true).is_empty());
    }

    #[cfg(target_os = "linux")]
    mod bus {
        use std::process::{Child, Command, Stdio};
        use std::sync::Mutex;

        use zbus::blocking::Connection;
        use zbus::blocking::connection::Builder;
        use zbus::zvariant::OwnedValue;

        use super::*;

        struct Fake {
            opened: Mutex<Vec<String>>,
            shown: Mutex<u32>,
        }

        fn found(id: &str, name: &str, score: u32) -> Found {
            Found {
                id: id.into(),
                name: name.into(),
                subtitle: format!("about {name}"),
                icon: "io.github.tnowad.Zalor".into(),
                score,
            }
        }

        impl Backend for Fake {
            fn search(&self, query: &str) -> Vec<Found> {
                if query == "an" {
                    vec![found("c:1", "An", 100), found("c:2", "Lan", 50)]
                } else {
                    Vec::new()
                }
            }
            fn describe(&self, ids: &[String]) -> Vec<Found> {
                ids.iter().map(|i| found(i, "An", 0)).collect()
            }
            fn open(&self, id: &str) {
                self.opened.lock().unwrap().push(id.to_owned());
            }
            fn show(&self) {
                *self.shown.lock().unwrap() += 1;
            }
        }

        /// A private session bus, so the test never touches the user's.
        struct PrivateBus(Child, String);

        impl PrivateBus {
            fn start() -> Option<Self> {
                let mut child = Command::new("dbus-daemon")
                    .args(["--session", "--nofork", "--print-address"])
                    .stdout(Stdio::piped())
                    .spawn()
                    .ok()?;
                let mut line = String::new();
                std::io::BufRead::read_line(
                    &mut std::io::BufReader::new(child.stdout.take()?),
                    &mut line,
                )
                .ok()?;
                Some(Self(child, line.trim().to_owned()))
            }
        }

        impl Drop for PrivateBus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn call<B: serde::Serialize + zbus::zvariant::DynamicType, R>(
            conn: &Connection,
            path: &str,
            interface: &str,
            method: &str,
            body: &B,
        ) -> R
        where
            R: serde::de::DeserializeOwned + zbus::zvariant::Type,
        {
            conn.call_method(Some(BUS_NAME), path, Some(interface), method, body)
                .unwrap()
                .body()
                .deserialize()
                .unwrap()
        }

        #[test]
        #[allow(clippy::too_many_lines, clippy::items_after_statements)]
        fn both_shells_get_their_answers() {
            let Some(bus) = PrivateBus::start() else {
                eprintln!("no dbus-daemon; skipping");
                return;
            };
            let backend = Arc::new(Fake {
                opened: Mutex::default(),
                shown: Mutex::default(),
            });
            let service = imp::spawn(backend.clone(), Some(bus.1.clone())).unwrap();
            let client = Builder::address(bus.1.as_str()).unwrap().build().unwrap();
            // The service comes up on its own thread.
            let mut tries = 0;
            while !client
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "NameHasOwner",
                    &(BUS_NAME,),
                )
                .unwrap()
                .body()
                .deserialize::<bool>()
                .unwrap()
            {
                tries += 1;
                assert!(tries < 100, "the service never took its name");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }

            // `KRunner`.
            type M = (
                String,
                String,
                String,
                i32,
                f64,
                std::collections::HashMap<String, OwnedValue>,
            );
            let matches: Vec<M> = call(&client, RUNNER_PATH, "org.kde.krunner1", "Match", &("an",));
            assert_eq!(matches.len(), 2);
            assert_eq!(matches[0].0, "c:1");
            assert_eq!(matches[0].3, 100);
            assert_eq!(matches[1].3, 30);
            assert_eq!(
                String::try_from(matches[0].5["subtext"].try_clone().unwrap()).unwrap(),
                "about An"
            );
            let none: Vec<M> = call(&client, RUNNER_PATH, "org.kde.krunner1", "Match", &("zz",));
            assert!(none.is_empty());
            let actions: Vec<(String, String, String)> =
                call(&client, RUNNER_PATH, "org.kde.krunner1", "Actions", &());
            assert!(actions.is_empty());
            let _: () = call(
                &client,
                RUNNER_PATH,
                "org.kde.krunner1",
                "Run",
                &("c:1", ""),
            );

            // GNOME Shell.
            let gnome = "org.gnome.Shell.SearchProvider2";
            let ids: Vec<String> = call(
                &client,
                GNOME_PATH,
                gnome,
                "GetInitialResultSet",
                &(vec!["an"],),
            );
            assert_eq!(ids, ["c:1", "c:2"]);
            let ids: Vec<String> = call(
                &client,
                GNOME_PATH,
                gnome,
                "GetSubsearchResultSet",
                &(ids.clone(), vec!["an"]),
            );
            assert_eq!(ids.len(), 2);
            let metas: Vec<std::collections::HashMap<String, OwnedValue>> =
                call(&client, GNOME_PATH, gnome, "GetResultMetas", &(ids,));
            assert_eq!(metas.len(), 2);
            assert_eq!(
                String::try_from(metas[0]["gicon"].try_clone().unwrap()).unwrap(),
                "io.github.tnowad.Zalor"
            );
            assert_eq!(
                String::try_from(metas[0]["id"].try_clone().unwrap()).unwrap(),
                "c:1"
            );
            let _: () = call(
                &client,
                GNOME_PATH,
                gnome,
                "ActivateResult",
                &("c:2", vec!["an"], 0u32),
            );
            let _: () = call(
                &client,
                GNOME_PATH,
                gnome,
                "LaunchSearch",
                &(vec!["an"], 0u32),
            );
            assert_eq!(*backend.opened.lock().unwrap(), ["c:1", "c:2"]);
            assert_eq!(*backend.shown.lock().unwrap(), 1);
            drop(service);
        }
    }
}
