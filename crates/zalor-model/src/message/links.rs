//! The `zalo.me` links zalor opens itself instead of handing them to the browser: a group, a phone
//! number, a username. Read by the command line and URL handler and by clicks inside the app.

use std::ops::Range;

/// The domains a Zalo link may be on (the original client also accepts `zaloapp.com`).
const DOMAINS: [&str; 2] = ["zalo.me", "zaloapp.com"];

/// Single path segments on those domains that are pages, not usernames.
const PAGES: [&str; 8] = [
    "creategroup",
    "download",
    "privacy",
    "policy",
    "business",
    "support",
    "zaloapp",
    "account",
];

/// A link to a Zalo person or group.
#[derive(Clone, PartialEq, Eq)]
pub enum Link {
    /// `.../g/<id>`: the canonical `https://zalo.me/g/<id>`.
    Group(String),
    /// `.../phone/<n>` or `.../<n>`: the number, digits only.
    Phone(String),
    /// `.../<username>`: a person or Official Account.
    Username(String),
    /// `zalo://creategroup`.
    CreateGroup,
}

zalo_redact::redacted_debug!(
    enum Link {
        Group,
        Phone,
        Username,
        CreateGroup,
    }
);

/// Reads a `zalo:` or `https://zalo.me/...` link. Anything else is `None`.
pub fn parse_link(text: &str) -> Option<Link> {
    let text = text.trim();
    // The original client turns `zalo://` into `https://` and then matches the domain, so
    // `zalo://zalo.me/g/x` is the usual shape; `zalo://creategroup` and `zalo://g/x` are the
    // short ones.
    let rest = if let Some(rest) = text.strip_prefix("zalo://") {
        let host_first = DOMAINS.iter().any(|d| rest.starts_with(d)) || rest.starts_with("www.");
        if host_first {
            rest.to_owned()
        } else {
            format!("zalo.me/{rest}")
        }
    } else {
        let rest = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))?;
        rest.to_owned()
    };
    let rest = rest.strip_prefix("www.").unwrap_or(&rest);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !DOMAINS.contains(&host) {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    let path = path.trim_matches('/');
    if path == "creategroup" {
        return Some(Link::CreateGroup);
    }
    if path.starts_with("g/") {
        return crate::group_admin::parse_group_link(&format!("zalo.me/{path}")).map(Link::Group);
    }
    let number = path.strip_prefix("phone/").unwrap_or(path);
    phone_number(number)
        .map(Link::Phone)
        .or_else(|| username(path).map(Link::Username))
}

/// A phone number out of a link segment: digits, optionally written `+84 912 345 678`. 8 to 15
/// digits, like the lookup requires.
fn phone_number(text: &str) -> Option<String> {
    let text = percent_decode(text);
    if !text
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '.' | '-'))
    {
        return None;
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (8..=15).contains(&digits.len()).then_some(digits)
}

/// A username segment: 5 to 32 of `a-z 0-9 . _` with at least one letter, and not a page's name.
fn username(text: &str) -> Option<String> {
    let fits = (5..=32).contains(&text.len())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
        && text.chars().any(|c| c.is_ascii_alphabetic())
        && !PAGES.contains(&text.to_ascii_lowercase().as_str())
        // A page such as `index.html`.
        && !text.contains(".htm")
        && !text.contains(".php");
    fits.then(|| text.to_owned())
}

/// `%XX` escapes decoded; anything malformed is kept as written.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).and_then(|b| hex(*b)),
                bytes.get(i + 2).and_then(|b| hex(*b)),
            )
        {
            out.push(u8::try_from(hi * 16 + lo).unwrap_or(b'?'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The host an http(s) address names, only when it is written plainly (letters, digits, dots
/// and hyphens, no user name), so that what is shown and compared is what is connected to.
pub fn plain_host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = match authority.split_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return None,
        None => authority,
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
    (!host.is_empty() && host.bytes().all(plain)).then(|| host.to_ascii_lowercase())
}

/// Whether a picture at `url` comes from Zalo, so that it may be fetched without the user
/// asking: Zalo's domains, and the two more its files and videos come from
/// (`docs/re/message-types.md`).
pub fn is_zalo_media(url: &str) -> bool {
    plain_host(url).is_some_and(|host| {
        ZALO_DOMAINS
            .iter()
            .chain(&["dlfl.vn", "dlmd.me"])
            .any(|d| within(&host, d))
    })
}

/// The fragment on an address whose download must not leave Zalo's hosts, redirects
/// included; the transport (`zalo-client`) reads it. A fragment is never sent to a server.
pub const ZALO_ONLY: &str = "zalor-zalo-only";

/// `url` marked with [`ZALO_ONLY`] in place of any fragment of its own.
pub fn zalo_only(url: &str) -> String {
    let bare = url.split_once('#').map_or(url, |(bare, _)| bare);
    format!("{bare}#{ZALO_ONLY}")
}

/// What is asked of the server for a media download that no press asked for, or for one whose
/// first address is Zalo's: such a download keeps to Zalo's hosts on every redirect. Another
/// site's address, which only a press fetches, is left as it is.
pub fn keep_on_zalo(target: &str) -> String {
    if is_zalo_media(target) {
        zalo_only(target)
    } else {
        target.to_owned()
    }
}

/// Whether `url` is an https address of one of Zalo's own domains, the ones a client fetches
/// from without asking (the official client's widget documents come from `zadn.vn`,
/// docs/re/pc-network.md).
pub fn is_zalo_address(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        && plain_host(url).is_some_and(|host| ZALO_DOMAINS.iter().any(|d| within(&host, d)))
}

const ZALO_DOMAINS: [&str; 6] = [
    "zalo.me",
    "zaloapp.com",
    "zalo.vn",
    "zdn.vn",
    "zadn.vn",
    "zapps.vn",
];

/// Whether `host` is `domain` or under it.
fn within(host: &str, domain: &str) -> bool {
    host.trim_end_matches('.')
        .strip_suffix(domain)
        .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
}

/// Byte ranges of the links in `text`: `http://`, `https://` and `www.` up to whitespace, without
/// trailing punctuation.
pub fn find_links(text: &str) -> Vec<Range<usize>> {
    // Most messages have no link: skip the per-word scan for them.
    let marker = text.contains("://")
        || text
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"www."));
    if !marker {
        return Vec::new();
    }
    let mut links = Vec::new();
    let mut start = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim_end();
        let lower = trimmed.to_ascii_lowercase();
        let offset = ["https://", "http://", "www."]
            .iter()
            .filter_map(|scheme| lower.find(scheme))
            .min();
        if let Some(offset) = offset
            && (offset == 0 || !trimmed.as_bytes()[offset - 1].is_ascii_alphanumeric())
        {
            let link = trimmed[offset..]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"', '>']);
            let bare = ["https://", "http://", "www."]
                .iter()
                .any(|s| link.eq_ignore_ascii_case(s));
            if !bare {
                links.push(start + offset..start + offset + link.len());
            }
        }
        start += word.len();
    }
    links
}

/// The URL to open for a link found by [`find_links`].
pub fn link_url(link: &str) -> String {
    if link
        .get(..4)
        .is_some_and(|w| w.eq_ignore_ascii_case("www."))
    {
        format!("https://{link}")
    } else {
        link.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_usernames_and_leaves_pages() {
        let user = |u: &str| Some(Link::Username(u.into()));
        assert_eq!(parse_link("https://zalo.me/tiki.vn"), user("tiki.vn"));
        assert_eq!(
            parse_link("https://www.zalo.me/some_shop?x=1"),
            user("some_shop")
        );
        for text in [
            "https://zalo.me/pc",
            "https://zalo.me/download",
            "https://zalo.me/index.html",
            "https://zalo.me/s/abcdef",
            "https://id.zalo.me/account",
            "https://zalo.me/a b c d e",
        ] {
            assert_eq!(parse_link(text), None, "{text}");
        }
    }
}

#[cfg(test)]
mod address_tests {
    use super::*;

    #[test]
    fn only_https_addresses_of_zalo_count() {
        for yes in [
            "https://zalo-zinstant.zadn.vn/a?b=1",
            "HTTPS://Photo.ZDN.vn:443/x",
            "https://zalo.me",
        ] {
            assert!(is_zalo_address(yes), "{yes}");
        }
        for no in [
            "http://zalo.me/x",
            "https://zalo.me.example.com/x",
            "https://notzalo.me/x",
            "https://zalo.me@example.com/x",
            "https://example.com\\@zalo.me/x",
            "https://example.com/?u=https://zalo.me",
            "https://example.com#.zalo.me",
            "https://exa%6dple.zalo.me/",
            "https://zalo.me:abc/",
            "https://\u{ff5a}alo.me/",
        ] {
            assert!(!is_zalo_address(no), "{no}");
        }
        assert_eq!(
            plain_host("http://a.Example.com:8/x").as_deref(),
            Some("a.example.com")
        );
        assert_eq!(plain_host("https://a b/"), None);
    }
}

#[cfg(test)]
mod media_tests {
    use super::{is_zalo_address, is_zalo_media, parse_link, plain_host, zalo_only};

    /// Seeded mixtures of the pieces an address is made of.
    #[test]
    fn damaged_addresses_do_not_panic() {
        const PIECES: [&str; 18] = [
            "https", "http", "zalo", ":", "//", "/", "@", "?", "#", "&", "=", "%", "%ff", ".me",
            "zalo.me", "g/", "\u{e9}", "[",
        ];
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % n as u64).unwrap()
        };
        for _ in 0..20_000 {
            let url: String = (0..next(14)).map(|_| PIECES[next(PIECES.len())]).collect();
            let _ = (parse_link(&url), plain_host(&url), zalo_only(&url));
            let _ = (is_zalo_address(&url), is_zalo_media(&url));
        }
    }

    #[test]
    fn pictures_from_zalos_hosts_need_no_press() {
        for ok in [
            "https://f2-zpg-r.zdn.vn/a.jpg",
            "http://photo-stal-1.zadn.vn/a",
            "https://file-stal-3.dlfl.vn/x",
            "https://video-stal-1.dlmd.me/x",
            "https://zalo-api.zadn.vn/api/emoticon/sticker",
        ] {
            assert!(is_zalo_media(ok), "{ok}");
        }
        for foreign in [
            "https://example.com/a.jpg",
            "https://evilzdn.vn/a",
            "https://zdn.vn.example.com/a",
            "https://zdn.vn@example.com/a",
            "",
        ] {
            assert!(!is_zalo_media(foreign), "{foreign}");
        }
    }
}

#[cfg(test)]
mod keep_tests {
    #[test]
    fn only_zalos_addresses_are_marked() {
        let marked = super::keep_on_zalo("https://v.dlmd.me/a?x=1#old");
        assert_eq!(marked, "https://v.dlmd.me/a?x=1#zalor-zalo-only");
        let other = "https://example.com/a#old";
        assert_eq!(super::keep_on_zalo(other), other);
    }
}

#[cfg(test)]
mod hostile_tests {
    use super::*;

    /// A link comes from a message, a web page or another app: any text is a link or nothing.
    #[test]
    fn any_text_is_a_link_or_nothing() {
        const PARTS: [&str; 16] = [
            "zalo://",
            "https://",
            "zalo.me",
            "www.",
            "/",
            "g/",
            "phone/",
            "%",
            "%2",
            "%ff",
            "+84",
            "?#",
            "..",
            "\u{202e}",
            "é",
            "912345678",
        ];
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % n as u64).unwrap()
        };
        for _ in 0..20_000 {
            let text: String = (0..next(10)).map(|_| PARTS[next(PARTS.len())]).collect();
            match parse_link(&text) {
                Some(Link::Phone(p)) => assert!(p.chars().all(|c| c.is_ascii_digit()), "{text}"),
                Some(Link::Username(u)) => assert!(u.is_ascii() && !u.contains('/'), "{text}"),
                Some(Link::Group(g)) => assert!(g.starts_with("https://zalo.me/g/"), "{text}"),
                Some(Link::CreateGroup) | None => {}
            }
        }
    }
}
