//! Template messages (docs/re/oa-templates.md): Official Account lists (`chat.list.action`),
//! e-cards (`chat.ecard`), server widgets (`chat.webcontent`, "zinstant") and a generic card
//! for anything else that has a title, text, picture or link.

use serde_json::Value;

use super::action::{self, CardAction};
use super::{first, localised, object, pic, s};

/// The kind of template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateKind {
    OaList,
    Ecard,
    Widget,
    Generic,
}

/// A header or row: title, text, picture, link.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TemplateItem {
    pub title: String,
    pub description: String,
    pub thumb: String,
    /// Opened on click; empty for actions the desktop cannot do.
    pub url: String,
    /// What a click does when it is not a web link.
    pub action: Option<CardAction>,
}

zalo_redact::redacted_debug!(
    struct TemplateItem {}
);

#[derive(Clone, Default, PartialEq, Eq)]
pub struct TemplateButton {
    pub label: String,
    /// Empty for phone-only actions.
    pub url: String,
    /// What a click does when it is not a web link.
    pub action: Option<CardAction>,
}

zalo_redact::redacted_debug!(
    struct TemplateButton {}
);

#[derive(Clone, PartialEq, Eq)]
pub struct Template {
    pub kind: TemplateKind,
    pub header: Option<TemplateItem>,
    pub rows: Vec<TemplateItem>,
    pub buttons: Vec<TemplateButton>,
    pub avatar: String,
    pub preview: String,
    /// A widget's layout document (`params.item.data_url`); empty for other templates.
    pub data_url: String,
    /// A birthday e-card (`type` 1): whose birthday (`params.descInfo[0].uid`), empty when the
    /// card does not name them.
    pub birthday: Option<String>,
}

zalo_redact::redacted_debug!(
    struct Template {}
);

impl Template {
    fn new(kind: TemplateKind) -> Self {
        Self {
            kind,
            header: None,
            rows: Vec::new(),
            buttons: Vec::new(),
            avatar: String::new(),
            preview: String::new(),
            data_url: String::new(),
            birthday: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.header.is_none() && self.rows.is_empty() && self.buttons.is_empty()
    }
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// `url` if it is a web link, else empty.
fn web(url: String) -> String {
    if is_web(&url) { url } else { String::new() }
}

/// The item of an OA part: `href` opens for `action` `""` / `action.open.inapp` (what the official
/// client does); other known actions read `params.data` (else `href`); popups, login-device
/// screens and other phone actions do nothing here.
fn oa_item(part: &Value) -> TemplateItem {
    let action = s(part, "action");
    let opens = matches!(
        action.as_str(),
        "" | "action.open.inapp" | "action.open.outapp" | "action.open.url"
    );
    let act = if opens {
        None
    } else {
        let params = object(part.get("params"));
        let data = params
            .get("data")
            .or_else(|| part.get("href"))
            .unwrap_or(&Value::Null);
        action::parse(&action, data)
    };
    TemplateItem {
        title: s(part, "title"),
        description: s(part, "description"),
        thumb: pic(web(s(part, "thumb"))),
        url: if opens {
            web(s(part, "href"))
        } else {
            String::new()
        },
        action: act,
    }
}

/// `chat.list.action`: an array of parts (or `{items: [...]}` or one part). `l.a.header.*` parts
/// make the header (banner, title, text); `l.a.child.*` parts the rows. Parts of other types
/// that have a title become rows too. `None` when nothing has a title or a picture.
pub fn oa_list(content: &Value) -> Option<Template> {
    let parts: Vec<&Value> = match content {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o
            .get("items")
            .and_then(Value::as_array)
            .map_or_else(|| vec![content], |a| a.iter().collect()),
        _ => Vec::new(),
    };
    let mut t = Template::new(TemplateKind::OaList);
    for part in parts {
        let item = oa_item(part);
        if item.title.is_empty() && item.thumb.is_empty() && item.description.is_empty() {
            continue;
        }
        let kind = s(part, "type");
        if kind.starts_with("l.a.header") && t.header.is_none() {
            t.header = Some(item);
        } else {
            t.rows.push(item);
        }
    }
    // A list without a header part: its first row leads.
    if t.header.is_none() && !t.rows.is_empty() && t.rows.len() == 1 {
        t.header = Some(t.rows.remove(0));
    }
    t.preview = t
        .header
        .as_ref()
        .map(|h| h.title.clone())
        .unwrap_or_default();
    (!t.is_empty()).then_some(t)
}

/// `chat.ecard`: `href` the background picture, `thumb` the avatar, `params.actions[].name` the
/// buttons, `params.previewTxt` the chat-list line.
pub fn ecard(content: &Value, params: &Value) -> Template {
    let mut t = Template::new(TemplateKind::Ecard);
    t.header = Some(TemplateItem {
        title: s(content, "title"),
        description: s(content, "description"),
        thumb: pic(web(s(content, "href"))),
        url: String::new(),
        action: None,
    });
    t.avatar = pic(web(s(content, "thumb")));
    t.buttons = buttons(params.get("actions"), &["name", "actionLabel"]);
    t.preview = s(params, "previewTxt");
    if s(content, "type") == "1" {
        let who = params.get("descInfo").and_then(|d| d.get(0));
        t.birthday = Some(who.map(|w| s(w, "uid")).unwrap_or_default());
    }
    t
}

/// Buttons from an action list: the label (localised `actionLabelv2` first), and a URL when the
/// action data is a web link (directly or as `{url}` / `{link}` JSON).
fn buttons(actions: Option<&Value>, label_keys: &[&str]) -> Vec<TemplateButton> {
    actions
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let label = match a.get("actionLabelv2") {
                        Some(v @ Value::Object(_)) => localised(v),
                        _ => first(a, label_keys),
                    };
                    if label.trim().is_empty() {
                        return None;
                    }
                    let raw = ["actionData", "data", "url", "href"]
                        .iter()
                        .filter_map(|k| a.get(*k))
                        .find(|v| !v.is_null())
                        .unwrap_or(&Value::Null);
                    let kind = first(a, &["actionType", "action"]);
                    let (url, action) = match action::parse(&kind, raw) {
                        Some(CardAction::Open(url)) => (url, None),
                        Some(other) => (String::new(), Some(other)),
                        // An unnamed or unknown action whose data is a web link opens it.
                        None => {
                            let data = first(a, &["actionData", "data", "url", "href"]);
                            let url = if is_web(&data) {
                                data
                            } else {
                                let o = object(Some(&Value::String(data)));
                                web(first(&o, &["url", "link", "href"]))
                            };
                            (url, None)
                        }
                    };
                    Some(TemplateButton { label, url, action })
                })
                .take(4)
                .collect()
        })
        .unwrap_or_default()
}

/// Most bytes the names may add to a template line: the message picks how often each repeats.
const MAX_SUBSTITUTED: usize = 64 * 1024;

/// `%1$s`, `%2$s`, ... in `msg` replaced by `highLightsV2[N-1]`: a user's name (`dpn`, or
/// `name(uid)`), or for type 1 a time. Left as is when there is no such highlight.
pub fn substitute(msg: &str, highlights: Option<&Value>, name: &dyn Fn(&str) -> String) -> String {
    let list = highlights.and_then(Value::as_array);
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg;
    let mut added = 0usize;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        let after = &tail[digits.len()..];
        if !digits.is_empty()
            && let Some(after) = after.strip_prefix("$s")
            && let Ok(n) = digits.parse::<usize>()
            && let Some(h) = n.checked_sub(1).and_then(|i| list?.get(i))
            && added < MAX_SUBSTITUTED
        {
            let uid = s(h, "uid");
            let text = match s(h, "dpn") {
                d if !d.is_empty() => d,
                _ => name(&uid),
            };
            added = added.saturating_add(text.len());
            if added <= MAX_SUBSTITUTED {
                out.push_str(&text);
            }
            rest = after;
        } else {
            out.push('%');
            rest = tail;
        }
    }
    out.push_str(rest);
    out.replace(" .", ".").trim().to_owned()
}

/// `chat.webcontent` / `.v2` (zinstant): the template itself is downloaded by the official
/// client from `params.item.data_url`; zalor shows its fallback text `params.customMsg.msg`
/// (with highlights) and buttons, or the bundle's localised description. `None` when there is
/// nothing to show.
pub fn widget(content: &Value, params: &Value, name: &dyn Fn(&str) -> String) -> Option<Template> {
    let custom = object(params.get("customMsg"));
    let mut text = custom
        .get("msg")
        .map(|m| substitute(&localised(m), custom.get("highLightsV2"), name))
        .unwrap_or_default();
    if text.is_empty() {
        let bundle = object(object(params.get("item")).get("bundle_data"));
        let [first_language, other] = super::languages().map(|l| format!("description_{l}"));
        text = first(&bundle, &[&first_language, &other, "description"]);
    }
    if text.is_empty() {
        text = first(content, &["label", "title", "description"]);
    }
    let mut t = Template::new(TemplateKind::Widget);
    t.buttons = buttons(custom.get("actions"), &["actionLabel", "name"]);
    t.data_url = web(first(&object(params.get("item")), &["data_url"]));
    if text.is_empty() && t.buttons.is_empty() && t.data_url.is_empty() {
        return None;
    }
    t.header = Some(TemplateItem {
        title: String::new(),
        description: text.clone(),
        thumb: pic(web(first(&custom, &["iconUrl"]))),
        url: String::new(),
        action: None,
    });
    t.preview = text;
    Some(t)
}

/// Any other card-shaped content: `title`, `description`, `thumb`, a web `href`, and buttons
/// from `params.actions` / `params.buttons`. `None` when it has none of them.
pub fn generic(content: &Value, params: &Value) -> Option<Template> {
    let item = TemplateItem {
        title: first(content, &["title", "name"]),
        description: first(content, &["description", "desc", "label"]),
        thumb: pic(web(first(content, &["thumb", "thumbUrl", "image"]))),
        url: web(first(content, &["href", "url", "link"])),
        action: None,
    };
    let mut t = Template::new(TemplateKind::Generic);
    t.buttons = buttons(
        params.get("actions").or_else(|| params.get("buttons")),
        &["name", "label", "title", "actionLabel"],
    );
    if !(item.title.is_empty()
        && item.description.is_empty()
        && item.thumb.is_empty()
        && item.url.is_empty())
    {
        t.preview = or_text(&item.title, &item.description);
        t.header = Some(item);
    }
    (!t.is_empty()).then_some(t)
}

fn or_text(a: &str, b: &str) -> String {
    if a.trim().is_empty() { b } else { a }.to_owned()
}
