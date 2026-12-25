//! Link previews in the composer (Zalo PC `_checkInputLink` / `_controlPreviews`, the
//! `linkPreview` data of the chat box and the `MSG_LINK_CLIENT` send; docs/re/link-preview.md).
//!
//! The model owns what the official chat box keeps per conversation: the URL it is previewing,
//! the card once the server answered, and the last link it checked (so closing the card with its
//! X does not bring it back while the user keeps typing). The UI reports every change of the
//! draft ([`crate::State::link_text_changed`]), draws the card ([`crate::State::link_preview`])
//! and sends through [`crate::State::send_with_link`].

use std::collections::HashMap;

use crate::content::LinkPreview;
use crate::{ConvId, LocalId, RichText};

/// `ParserConfig.max_url_character`: a longer URL gets no preview.
pub const MAX_URL_CHARACTERS: usize = 500;

/// A card PC would send: what `parselink` returned (`LinkParser.parse` of the server parser:
/// `href, title, desc, thumb, src, media`).
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutLink {
    /// `getUrlWithHttpProtocol(url)`: the URL with `https://` when it had no scheme.
    pub href: String,
    pub title: String,
    pub desc: String,
    pub thumb: String,
    /// The site shown on the card's last line.
    pub src: String,
    /// The `media` object as JSON text; sent back as it came (`{}` when the server had none).
    pub media: String,
    /// `media.type` (0 for a plain page).
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct OutLink { kind });

/// The host of a web address, lower case and without `www.`.
fn web_host(url: &str) -> Option<String> {
    let url = url_with_protocol(url);
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?;
    // A port follows the last colon outside an IPv6 address's brackets.
    let host = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    (!host.is_empty()).then(|| host.to_owned())
}

impl OutLink {
    /// The picture to show while the link is still being composed: none when it would have to
    /// be fetched from the linked site itself, which must not hear of a draft.
    pub fn draft_thumb(&self) -> Option<&str> {
        let own = web_host(&self.href);
        let thumb = web_host(&self.thumb)?;
        (own.as_deref() != Some(thumb.as_str())).then_some(self.thumb.as_str())
    }

    /// The card as the log shows it: the same fields the receive side maps from a
    /// `recommened.link` message, so a pending message and its echo look alike.
    /// `text` is the message's text, the whole draft as PC sends it.
    pub fn card(&self, text: &str) -> LinkPreview {
        let title = if !self.title.is_empty() {
            self.title.clone()
        } else if !self.src.is_empty() {
            self.src.clone()
        } else {
            self.href.clone()
        };
        LinkPreview {
            url: self.href.clone(),
            title,
            description: self.desc.clone(),
            thumb_url: (!self.thumb.is_empty()).then(|| self.thumb.clone()),
            site: self.src.clone(),
            sticker_pack: None,
            text: text.to_owned(),
        }
    }
}

/// What the link preview asks of the client.
#[derive(Clone, PartialEq, Eq)]
pub enum LinkCommand {
    /// Fetch the card of `url` for `conv` (`parselink`; answer [`LinkEvent::Loaded`]).
    Load { conv: ConvId, url: String },
    /// Send `link` as a link message (`message/link`, `group/sendlink`). `text` is the message
    /// text (the whole draft when it has no styles), possibly empty.
    Send {
        conv: ConvId,
        local_id: LocalId,
        text: Box<RichText>,
        link: Box<OutLink>,
    },
}

zalo_redact::redacted_debug!(
    enum LinkCommand {
        Load,
        Send,
    }
);

/// What the client tells back.
#[derive(Clone, PartialEq, Eq)]
pub enum LinkEvent {
    /// The answer to [`LinkCommand::Load`]; `None` when `parselink` failed or gave nothing to
    /// show (the draft then goes out as plain text).
    Loaded {
        conv: ConvId,
        url: String,
        link: Option<OutLink>,
    },
}

zalo_redact::redacted_debug!(
    enum LinkEvent {
        Loaded,
    }
);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Slot {
    Loading,
    Ready(OutLink),
}

#[derive(Clone, Default)]
struct ConvLink {
    /// The link being previewed and its card.
    current: Option<(String, Slot)>,
    /// PC `isLastCheckLinkOfConv`: the link last looked at; the same link is not fetched again.
    last_checked: Option<String>,
}

zalo_redact::redacted_debug!(
    struct ConvLink {}
);

/// The link previews of every conversation's composer.
#[derive(Clone, Debug, Default)]
pub struct LinkPreviews {
    convs: HashMap<ConvId, ConvLink>,
    /// What a retry of a failed link message needs: its text and card.
    sent: HashMap<LocalId, (RichText, OutLink)>,
}

impl LinkPreviews {
    /// The card ready to show or send for `conv`.
    pub fn ready(&self, conv: &ConvId) -> Option<&OutLink> {
        match &self.convs.get(conv)?.current {
            Some((_, Slot::Ready(link))) => Some(link),
            _ => None,
        }
    }

    /// The draft of `conv` changed to `text` (`pasted` when the change was a paste). Returns the
    /// fetch to start, if any (`_checkInputLink`).
    pub fn text_changed(
        &mut self,
        conv: &ConvId,
        text: &str,
        pasted: bool,
        has_quote: bool,
    ) -> Option<LinkCommand> {
        if text.is_empty() {
            // The input was cleared (PC closes the card with the box); the next link is new.
            self.convs.remove(conv);
            return None;
        }
        let c = self.convs.entry(conv.clone()).or_default();
        if has_quote {
            // `_controlPreviews`: a reply banner and a link card do not go together.
            c.current = None;
            return None;
        }
        // A link at the very end counts once the user pasted it or a card is already shown;
        // otherwise a space or a line break has to follow it.
        let ready = matches!(c.current, Some((_, Slot::Ready(_))));
        let Some(url) = find_first_url(text, pasted || ready) else {
            // PC leaves the card; it is of no use once its link is gone from the text.
            if let Some((link, _)) = &c.current
                && !text.contains(link.as_str())
            {
                c.current = None;
                c.last_checked = None;
            }
            return None;
        };
        if is_multi_url(text) {
            c.last_checked = None;
            c.current = None;
            return None;
        }
        if url.chars().count() > MAX_URL_CHARACTERS {
            c.current = None;
            return None;
        }
        let same = c.current.as_ref().is_some_and(|(u, _)| *u == url);
        if same || c.last_checked.as_deref() == Some(url.as_str()) {
            return None;
        }
        c.last_checked = Some(url.clone());
        c.current = Some((url.clone(), Slot::Loading));
        Some(LinkCommand::Load {
            conv: conv.clone(),
            url,
        })
    }

    /// `parselink` answered for `url`.
    pub fn loaded(&mut self, conv: &ConvId, url: &str, link: Option<OutLink>) {
        let Some(c) = self.convs.get_mut(conv) else {
            return;
        };
        // An answer for a link the user already moved on from is stale (PC's version counter).
        if !matches!(&c.current, Some((u, Slot::Loading)) if u == url) {
            return;
        }
        c.current = link.map(|l| (url.to_owned(), Slot::Ready(l)));
    }

    /// The card's X: send without a preview. The link stays "checked", so it does not come back.
    pub fn close(&mut self, conv: &ConvId) {
        if let Some(c) = self.convs.get_mut(conv) {
            c.current = None;
        }
    }

    /// Takes the card for a send and forgets the conversation's link state.
    pub(crate) fn take_for_send(&mut self, conv: &ConvId) -> Option<OutLink> {
        let link = self.ready(conv).cloned();
        self.convs.remove(conv);
        link
    }

    pub(crate) fn remember_sent(&mut self, id: LocalId, text: RichText, link: OutLink) {
        self.sent.insert(id, (text, link));
    }

    pub(crate) fn sent(&self, id: LocalId) -> Option<&(RichText, OutLink)> {
        self.sent.get(&id)
    }

    pub(crate) fn clear(&mut self) {
        self.convs.clear();
        self.sent.clear();
    }
}

/// `getUrlWithHttpProtocol`: the URL as it is when it has a scheme, else with `https://`.
pub fn url_with_protocol(url: &str) -> String {
    let has_scheme = url.find(':').is_some_and(|i| {
        let s = &url[..i];
        s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if has_scheme {
        url.to_owned()
    } else {
        format!("https://{url}")
    }
}

// ---- URL detection -----------------------------------------------------------------------------

/// The TLDs a bare `name.tld` needs to count as a link (`_isPopularDomain`).
const POPULAR_TLDS: [&str; 14] = [
    "vn", "com", "net", "info", "io", "ai", "org", "uk", "in", "jp", "my", "edu", "me", "sg",
];

/// Characters that end a URL (`_matchUrl`).
const URL_END: [char; 5] = ['\n', '\r', '\t', ' ', '"'];

fn closer(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '<' => Some('>'),
        _ => None,
    }
}

/// `_matchProtocol`: `www.` or a known scheme followed by `://` at `t` (returns its length
/// including `://`). `next_proto` is the index of the next `://` at or after `t`.
fn match_protocol(lower: &[char], t: usize, next_proto: Option<usize>) -> Option<usize> {
    if lower
        .get(t..t + 4)
        .is_some_and(|w| w == ['w', 'w', 'w', '.'])
    {
        return Some(4);
    }
    let a = next_proto?;
    if a <= t || a - t > MAX_SCHEME {
        return None;
    }
    let scheme: String = lower[t..a].iter().collect();
    SCHEMES.contains(&scheme.as_str()).then_some(a - t + 3)
}

/// `_matchUrl`: from `t` up to whitespace or a quote, minus trailing `,` `.` and the closing
/// bracket of the open one.
fn match_url(chars: &[char], t: usize, open: Option<char>) -> usize {
    let mut end = t;
    while end < chars.len() && !URL_END.contains(&chars[end]) {
        end += 1;
    }
    let close = open.and_then(closer);
    while end > t && (matches!(chars[end - 1], ',' | '.') || Some(chars[end - 1]) == close) {
        end -= 1;
    }
    end - t
}

/// `_matchEmailPrefix`: the run of `[A-Za-z0-9.\-_]` at `t`, empty when it is 65 or longer.
fn email_prefix(chars: &[char], t: usize) -> &[char] {
    let mut end = t;
    while end < chars.len() && (chars[end].is_ascii_alphanumeric() || "-._".contains(chars[end])) {
        end += 1;
        if end - t >= 65 {
            return &[];
        }
    }
    &chars[t..end]
}

/// `_findUrl`: the length of the link starting at `t`, or `None`.
fn url_len_at(
    chars: &[char],
    lower: &[char],
    t: usize,
    next_proto: Option<usize>,
    open: Option<char>,
) -> Option<usize> {
    let Some(p) = match_protocol(lower, t, next_proto) else {
        let n = email_prefix(lower, t);
        let popular = n.len() >= 2
            && !n.windows(2).any(|w| w == ['.', '.'])
            && n.iter()
                .rposition(|c| *c == '.')
                .filter(|i| *i > 0)
                .is_some_and(|i| {
                    let tld: String = n[i + 1..].iter().collect();
                    POPULAR_TLDS.contains(&tld.as_str())
                });
        return popular
            .then(|| match_url(chars, t, open))
            .filter(|l| *l > 0);
    };
    let body = match_url(chars, t + p, open);
    (body > 0).then_some(p + body)
}

/// PC's `findFirstUrl(text, allowAtEnd, false)`: the first link in `text`. Unless `allow_at_end`
/// it only counts when a space or a line break follows it, and a link that is not terminated
/// ends the search. Links right after an `@`, or containing one, are skipped (not a link).
pub fn find_first_url(text: &str, allow_at_end: bool) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 4 {
        return None;
    }
    let lower: Vec<char> = chars.iter().map(char::to_ascii_lowercase).collect();
    // Where each `://` is, to find the next one from any position.
    let protos: Vec<usize> = (0..lower.len().saturating_sub(2))
        .filter(|i| lower[*i..*i + 3] == [':', '/', '/'])
        .collect();
    let mut open: Option<char> = None;
    let mut l = 0;
    while l < chars.len() {
        if closer(chars[l]).is_some() {
            open = Some(chars[l]);
        }
        if open.is_some() && matches!(chars[l], '}' | ')' | ']' | '>') {
            open = None;
        }
        let next_proto = protos.iter().copied().find(|p| *p >= l);
        if let Some(c) = url_len_at(&chars, &lower, l, next_proto, open) {
            let end = l + c;
            let terminated = matches!(chars.get(end), Some(' ' | '\n'));
            if allow_at_end || terminated {
                let url: String = chars[l..end].iter().collect();
                if l > 0 && chars[l - 1] == '@' {
                    l = end;
                    continue;
                }
                return (!url.contains('@')).then_some(url);
            }
            return None;
        }
        l += 1;
    }
    None
}

/// PC's `isMultiURL(text, true, false)`: more than one link in `text`.
pub fn is_multi_url(text: &str) -> bool {
    let mut rest = text.to_owned();
    let mut count = 0;
    while count < 2 {
        let Some(url) = find_first_url(&rest, true) else {
            break;
        };
        count += 1;
        let at = rest.find(&url).map_or(0, |i| i + url.len());
        rest = rest[at..].to_owned();
    }
    count > 1
}

/// Longest scheme in [`SCHEMES`].
const MAX_SCHEME: usize = 30;

/// The URL schemes PC takes before `://` (`mapPrefix`: IANA's list plus `zalo`).
const SCHEMES: [&str; 267] = [
    "zalo",
    "aaa",
    "aaas",
    "about",
    "acap",
    "acct",
    "acr",
    "adiumxtra",
    "afp",
    "afs",
    "aim",
    "appdata",
    "apt",
    "attachment",
    "aw",
    "barion",
    "beshare",
    "bitcoin",
    "blob",
    "bolo",
    "browserext",
    "callto",
    "cap",
    "chrome",
    "chrome-extension",
    "cid",
    "coap",
    "coap+tcp",
    "coaps",
    "coaps+tcp",
    "com-eventbrite-attendee",
    "content",
    "crid",
    "cvs",
    "data",
    "dav",
    "dict",
    "dis",
    "dlna-playcontainer",
    "dlna-playsingle",
    "dns",
    "dntp",
    "dtn",
    "dvb",
    "ed2k",
    "example",
    "facetime",
    "fax",
    "feed",
    "feedready",
    "file",
    "filesystem",
    "finger",
    "fish",
    "ftp",
    "geo",
    "gg",
    "git",
    "gizmoproject",
    "go",
    "gopher",
    "graph",
    "gtalk",
    "h323",
    "ham",
    "hcp",
    "http",
    "https",
    "hxxp",
    "hxxps",
    "hydrazone",
    "iax",
    "icap",
    "icon",
    "im",
    "imap",
    "info",
    "iotdisco",
    "ipn",
    "ipp",
    "ipps",
    "irc",
    "irc6",
    "ircs",
    "iris",
    "iris.beep",
    "iris.lwz",
    "iris.xpc",
    "iris.xpcs",
    "isostore",
    "itms",
    "jabber",
    "jar",
    "jms",
    "keyparc",
    "lastfm",
    "ldap",
    "ldaps",
    "lvlt",
    "magnet",
    "mailserver",
    "mailto",
    "maps",
    "market",
    "message",
    "mid",
    "mms",
    "modem",
    "mongodb",
    "moz",
    "ms-access",
    "ms-browser-extension",
    "ms-drive-to",
    "ms-enrollment",
    "ms-excel",
    "ms-gamebarservices",
    "ms-getoffice",
    "ms-help",
    "ms-infopath",
    "ms-media-stream-id",
    "ms-officeapp",
    "ms-people",
    "ms-project",
    "ms-powerpoint",
    "ms-publisher",
    "ms-search-repair",
    "ms-secondary-screen-controller",
    "ms-secondary-screen-setup",
    "ms-settings",
    "ms-settings-airplanemode",
    "ms-settings-bluetooth",
    "ms-settings-camera",
    "ms-settings-cellular",
    "ms-settings-cloudstorage",
    "ms-settings-connectabledevices",
    "ms-settings-displays-topology",
    "ms-settings-emailandaccounts",
    "ms-settings-language",
    "ms-settings-location",
    "ms-settings-lock",
    "ms-settings-nfctransactions",
    "ms-settings-notifications",
    "ms-settings-power",
    "ms-settings-privacy",
    "ms-settings-proximity",
    "ms-settings-screenrotation",
    "ms-settings-wifi",
    "ms-settings-workplace",
    "ms-spd",
    "ms-sttoverlay",
    "ms-transit-to",
    "ms-virtualtouchpad",
    "ms-visio",
    "ms-walk-to",
    "ms-whiteboard",
    "ms-whiteboard-cmd",
    "ms-word",
    "msnim",
    "msrp",
    "msrps",
    "mtqp",
    "mumble",
    "mupdate",
    "mvn",
    "news",
    "nfs",
    "ni",
    "nih",
    "nntp",
    "notes",
    "ocf",
    "oid",
    "onenote",
    "onenote-cmd",
    "opaquelocktoken",
    "pack",
    "palm",
    "paparazzi",
    "pkcs11",
    "platform",
    "pop",
    "pres",
    "prospero",
    "proxy",
    "pwid",
    "psyc",
    "qb",
    "query",
    "redis",
    "rediss",
    "reload",
    "res",
    "resource",
    "rmi",
    "rsync",
    "rtmfp",
    "rtmp",
    "rtsp",
    "rtsps",
    "rtspu",
    "secondlife",
    "service",
    "session",
    "sftp",
    "sgn",
    "shttp",
    "sieve",
    "sip",
    "sips",
    "skype",
    "smb",
    "sms",
    "smtp",
    "snews",
    "snmp",
    "soap.beep",
    "soap.beeps",
    "soldat",
    "spotify",
    "ssh",
    "steam",
    "stun",
    "stuns",
    "submit",
    "svn",
    "tag",
    "teamspeak",
    "tel",
    "teliaeid",
    "telnet",
    "tftp",
    "things",
    "thismessage",
    "tip",
    "tn3270",
    "tool",
    "turn",
    "turns",
    "tv",
    "udp",
    "unreal",
    "urn",
    "ut2004",
    "v-event",
    "vemmi",
    "ventrilo",
    "videotex",
    "vnc",
    "view-source",
    "wais",
    "webcal",
    "wpid",
    "ws",
    "wss",
    "wtai",
    "wyciwyg",
    "xcon",
    "xcon-userid",
    "xfire",
    "xmlrpc.beep",
    "xmlrpc.beeps",
    "xmpp",
    "xri",
    "ymsgr",
    "z39.50",
    "z39.50r",
    "z39.50s",
];

#[cfg(test)]
mod tests;
