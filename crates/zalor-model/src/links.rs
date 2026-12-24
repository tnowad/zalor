//! The `zalo.me` links zalor opens itself instead of handing them to the browser: a group, a phone
//! number, a username. Read by the command line and URL handler and by clicks inside the app.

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
