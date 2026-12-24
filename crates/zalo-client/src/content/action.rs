//! What a card button, list row or quick-reply chip of an Official Account does: the official
//! clients' `action.*` names with their data (docs/re/oa-templates.md §6).
//!
//! Only actions whose data shape is known are read; anything else is `None` and stays inert.
//! `action.query.hide` (a message the sender does not see) and the `zinstant` actions are left
//! out on purpose.

use serde_json::Value;

use super::{first, s};

/// The most messages one click may send, and the longest each may be.
const MAX_TEXTS: usize = 3;
const MAX_TEXT_CHARS: usize = 2000;
/// Android shows at most five chips.
const MAX_QUICK_REPLIES: usize = 5;

#[derive(Clone, PartialEq, Eq)]
pub enum CardAction {
    /// A web link.
    Open(String),
    /// Send these texts into the conversation as the user (`action.query.show[.v2]`).
    Send(Vec<String>),
    /// `action.copy.clipboard`.
    Copy(String),
    /// `action.open.profile`, `action.follow.oa`: the person or account's profile.
    Profile(String),
    /// `action.open.chat`: the conversation with them.
    Chat(String),
    /// `action.open.phone`: digits, optionally with a leading `+`.
    Call(String),
    /// `action.open.sms`.
    Sms { number: String, body: String },
}

zalo_redact::redacted_debug!(
    enum CardAction {
        Open,
        Send,
        Copy,
        Profile,
        Chat,
        Call,
        Sms,
    }
);

/// A chip under an Official Account's message (`quickReply[]`).
#[derive(Clone, PartialEq, Eq)]
pub struct QuickReply {
    pub title: String,
    pub action: CardAction,
}

zalo_redact::redacted_debug!(
    struct QuickReply {}
);

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// `data` as JSON: an object kept, a JSON string decoded, anything else a plain string.
fn json(data: &Value) -> Value {
    match data {
        Value::String(t) if t.trim_start().starts_with('{') => {
            serde_json::from_str(t).unwrap_or_else(|_| data.clone())
        }
        _ => data.clone(),
    }
}

fn plain(data: &Value) -> String {
    match data {
        Value::String(t) => t.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// An id: the data itself, or its `id` / `uid` / `userId`; digits only.
fn id(data: &Value) -> Option<String> {
    let mut v = plain(data);
    if v.is_empty() || v.starts_with('{') {
        v = first(data, &["id", "uid", "userId"]);
    }
    (!v.is_empty() && v.chars().all(|c| c.is_ascii_digit())).then_some(v)
}

fn number(data: &Value) -> Option<String> {
    let mut v = plain(data);
    if v.is_empty() || v.starts_with('{') {
        v = first(data, &["phoneNumber", "phoneCode", "phone"]);
    }
    let v: String = v
        .chars()
        .filter(|c| !matches!(c, ' ' | '.' | '-'))
        .collect();
    let digits = v.strip_prefix('+').unwrap_or(&v);
    ((3..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())).then_some(v)
}

fn texts<'a>(list: impl IntoIterator<Item = &'a str>) -> Option<CardAction> {
    let out: Vec<String> = list
        .into_iter()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(MAX_TEXTS)
        .map(|t| t.chars().take(MAX_TEXT_CHARS).collect())
        .collect();
    (!out.is_empty()).then_some(CardAction::Send(out))
}

/// Reads `action` with its data (a string, or an object).
pub fn parse(action: &str, data: &Value) -> Option<CardAction> {
    let data = json(data);
    match action {
        "action.open.inapp" | "action.open.outapp" | "action.open.url" => {
            let mut url = plain(&data);
            if !is_web(&url) {
                url = first(&data, &["url", "link", "href"]);
            }
            is_web(&url).then_some(CardAction::Open(url))
        }
        "action.query.show" => texts([plain(&data).as_str()]),
        "action.query.show.v2" => {
            let list: Vec<String> = data
                .get("content")?
                .as_array()?
                .iter()
                .filter(|c| s(c, "type") == "webchat")
                .filter_map(|c| c.get("data").map(|d| s(d, "msg")))
                .collect();
            texts(list.iter().map(String::as_str))
        }
        "action.copy.clipboard" => {
            let mut text = first(&data, &["content"]);
            if text.is_empty() {
                text = plain(&data);
            }
            (!text.is_empty() && !text.starts_with('{')).then_some(CardAction::Copy(text))
        }
        "action.open.profile" | "action.follow.oa" => id(&data).map(CardAction::Profile),
        "action.open.chat" => id(&data).map(CardAction::Chat),
        "action.open.phone" => number(&data).map(CardAction::Call),
        "action.open.sms" => number(&data).map(|number| CardAction::Sms {
            number,
            body: first(&data, &["content"]),
        }),
        _ => None,
    }
}

/// The chips of a message: `[{title, actionType, actionData}]`, as an array or its JSON text.
pub fn quick_replies(value: Option<&Value>) -> Vec<QuickReply> {
    let decoded;
    let list = match value {
        Some(Value::String(t)) => {
            decoded = serde_json::from_str::<Value>(t).unwrap_or_default();
            decoded.as_array()
        }
        Some(v) => v.as_array(),
        None => None,
    };
    list.map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let title = s(r, "title").trim().to_owned();
            let data = r.get("actionData").unwrap_or(&Value::Null);
            let action = parse(&s(r, "actionType"), data)?;
            (!title.is_empty()).then_some(QuickReply { title, action })
        })
        .take(MAX_QUICK_REPLIES)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_the_known_actions() {
        let send = |t: &str| Some(CardAction::Send(vec![t.into()]));
        assert_eq!(parse("action.query.show", &json!("#price")), send("#price"));
        let v2 =
            json!({"query":"q","content":[{"type":"webchat","data":{"msg":"hi"}},{"type":"x"}]});
        assert_eq!(parse("action.query.show.v2", &v2), send("hi"));
        assert_eq!(
            parse("action.query.show.v2", &json!(v2.to_string())),
            send("hi")
        );
        assert_eq!(
            parse("action.open.inapp", &json!("https://a.vn")),
            Some(CardAction::Open("https://a.vn".into()))
        );
        assert_eq!(parse("action.open.outapp", &json!("intent://x")), None);
        assert_eq!(
            parse("action.copy.clipboard", &json!({"content":"ABC"})),
            Some(CardAction::Copy("ABC".into()))
        );
        assert_eq!(
            parse("action.follow.oa", &json!(r#"{"id":"123"}"#)),
            Some(CardAction::Profile("123".into()))
        );
        assert_eq!(
            parse("action.open.chat", &json!("456")),
            Some(CardAction::Chat("456".into()))
        );
        assert_eq!(
            parse("action.open.phone", &json!({"phoneNumber":"1900 1234"})),
            Some(CardAction::Call("19001234".into()))
        );
        assert_eq!(
            parse(
                "action.open.sms",
                &json!({"phoneNumber":"+8491","content":"hi"})
            ),
            Some(CardAction::Sms {
                number: "+8491".into(),
                body: "hi".into()
            })
        );
        assert_eq!(parse("action.open.phone", &json!("1;rm")), None);
        assert_eq!(parse("action.query.hide", &json!("x")), None);
        assert_eq!(parse("action.query.show", &json!("  ")), None);
    }

    #[test]
    fn reads_quick_replies_and_drops_the_unknown() {
        let v = json!([
            {"title":"Price","actionType":"action.query.show","actionData":"#price"},
            {"title":"Game","actionType":"action.open.game","actionData":"1"},
            {"title":"","actionType":"action.query.show","actionData":"x"},
        ]);
        let got = quick_replies(Some(&v));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].title, "Price");
        assert_eq!(quick_replies(Some(&json!(v.to_string()))), got);
        assert!(quick_replies(None).is_empty());
    }
}
