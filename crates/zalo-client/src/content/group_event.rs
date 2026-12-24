//! The line a group event reads as.

use super::{Parsed, action, first, localised, object, or, parse_content, quote, s, template};
use crate::api::GroupMsg;
use serde_json::Value;

/// The text of a system or custom line: the localised `msg` (`params.msg`,
/// `params.customMsg.msg`, `params.custom_message.msg`), which has a language, else the phone's
/// rendered label, which has whatever language it was rendered in.
pub(super) fn notice_text(m: &GroupMsg, c: &Value, p: &Value, names: Names<'_>) -> String {
    let label = s(c, "label");
    let custom = p.get("customMsg").cloned().unwrap_or(Value::Null);
    let admin = object(p.get("custom_message"));
    for (found, highlights) in [
        (p.get("msg"), p.get("highLightsV2")),
        (custom.get("msg"), custom.get("highLightsV2")),
        (admin.get("msg"), admin.get("highLightsV2")),
    ] {
        let Some(msg) = found else { continue };
        // A bare string is no better than the label.
        if !msg.is_object() && !label.is_empty() {
            continue;
        }
        // `%1$s` placeholders name users and times (`highLightsV2`).
        let line = template::substitute(&localised(msg), highlights, &|uid| known_name(names, uid));
        if !line.is_empty() {
            return line;
        }
    }
    if !label.is_empty() {
        return label;
    }
    let title = first(c, &["title", "description"]);
    if !title.is_empty() {
        return title;
    }
    m.text().unwrap_or_default().to_owned()
}

/// Whether `p` carries a system line (`msg` or `customMsg.msg` objects).
pub(super) fn is_custom_notice(p: &Value) -> bool {
    p.get("msg").is_some_and(Value::is_object)
        || p.get("customMsg")
            .and_then(|x| x.get("msg"))
            .is_some_and(Value::is_object)
}

/// The group a group control event (`act_type` `group`, cmd 601) is about.
pub fn group_event_group(data: &Value) -> Option<String> {
    let id = first(data, &["groupId", "group_id", "grid"]);
    (!id.is_empty()).then_some(id)
}

/// Who did a group control event (`sourceId`, else the group's `creatorId`), empty when
/// unknown.
pub fn group_event_actor(data: &Value) -> String {
    or(s(data, "sourceId"), s(data, "creatorId"))
}

/// The users a group control event mentions that `name` and the event itself cannot name:
/// the actor and the `updateMembers` without a `dName`. The caller looks them up.
pub fn group_event_unknown_users(
    data: &Value,
    self_uid: &str,
    name: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    let known = |uid: &str| uid == self_uid || name(uid).is_some_and(|n| !n.is_empty());
    let actor = group_event_actor(data);
    if !actor.is_empty() && !known(&actor) {
        out.push(actor);
    }
    for m in data
        .get("updateMembers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = s(m, "id");
        if !id.is_empty() && s(m, "dName").is_empty() && !known(&id) && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Turns a phrase key and its `{slots}` into text (see [`group_event_text_with`]).
pub type Phrase<'a> = &'a dyn Fn(&'static str, &[(&str, &str)]) -> String;

/// The English text of a group-event phrase: `key` names it, `{name}` slots are filled from
/// `args`. The app passes its own translator to [`group_event_text_with`]; this is what
/// [`group_event_text`] (the command line tools and the tests) uses.
pub fn english_phrase(key: &str, args: &[(&str, &str)]) -> String {
    let template = match key {
        "event.you" => "You",
        "event.you_lower" => "you",
        "event.someone" => "Someone",
        "event.created" => "{actor} created the group",
        "event.joined" => "{members} joined the group",
        "event.added_one" => "{members} was added to the group by {by}",
        "event.added_many" => "{members} were added to the group by {by}",
        "event.left" => "{members} left the group",
        "event.removed" => "{actor} removed {members} from the group",
        "event.blocked" => "{actor} blocked {members} from the group",
        "event.updated" => "{actor} updated the group",
        "event.renamed" => "{actor} renamed the group to \u{201c}{group}\u{201d}",
        "event.photo" => "{actor} changed the group photo",
        "event.admin_added" => "{actor} made {members} an admin",
        "event.admin_removed" => "{actor} removed {members} as admin",
        "event.link" => "Join group link: {link}",
        "event.link_new" => "{actor} created a new group link",
        "event.settings" => "{actor} changed the group settings",
        "event.pinned" => "{actor} pinned a message",
        "event.unpinned" => "{actor} unpinned a message",
        "event.pin_updated" => "{actor} updated a pinned message",
        "event.board" => "{actor} updated the group board",
        "event.community" => "Group has been upgraded to community",
        other => other,
    };
    args.iter()
        .fold(template.to_owned(), |text, (name, value)| {
            text.replace(&format!("{{{name}}}"), value)
        })
}

/// Every phrase key [`group_event_text_with`] may ask its translator for.
pub const GROUP_EVENT_KEYS: [&str; 23] = [
    "event.you",
    "event.you_lower",
    "event.someone",
    "event.created",
    "event.joined",
    "event.added_one",
    "event.added_many",
    "event.left",
    "event.removed",
    "event.blocked",
    "event.updated",
    "event.renamed",
    "event.photo",
    "event.admin_added",
    "event.admin_removed",
    "event.link",
    "event.link_new",
    "event.settings",
    "event.pinned",
    "event.unpinned",
    "event.pin_updated",
    "event.board",
    "event.community",
];

/// A group control event as a system line ("Lan joined the group"), in English. See
/// [`group_event_text_with`].
pub fn group_event_text(
    act: &str,
    data: &Value,
    self_uid: &str,
    name: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    group_event_text_with(act, data, self_uid, name, &english_phrase)
}

/// A group control event as a system line, from the PC client's `act` names and `data`
/// (`sourceId` the actor, `updateMembers[].dName` the members, `groupName`). `name` looks up a
/// display name by uid; `phrase` turns a phrase key ([`GROUP_EVENT_KEYS`]) and its `{slots}` into
/// text in the user's language. `None` for events the chat does not show (join requests,
/// settings sync, ...).
///
/// `self_uid` is the account: it is named "You" and listed first, as the official client does
/// (`addGroupEventMessages`, docs/re/group-create.md §3).
pub fn group_event_text_with(
    act: &str,
    data: &Value,
    self_uid: &str,
    name: impl Fn(&str) -> Option<String>,
    phrase: Phrase<'_>,
) -> Option<String> {
    let actor_id = group_event_actor(data);
    let is_me = |uid: &str| !uid.is_empty() && uid == self_uid;
    let you = || phrase("event.you", &[]);
    let someone = || phrase("event.someone", &[]);
    let actor = if is_me(&actor_id) {
        you()
    } else {
        name(&actor_id)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(someone)
    };
    let list: Vec<(String, String)> = data
        .get("updateMembers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|m| {
                    let id = s(m, "id");
                    let n = if is_me(&id) {
                        you()
                    } else {
                        or(s(m, "dName"), name(&id).unwrap_or_default())
                    };
                    // Someone the event names by uid only and nobody knows yet.
                    let n = if n.is_empty() && !id.is_empty() {
                        someone()
                    } else {
                        n
                    };
                    (!n.is_empty()).then_some((id, n))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut ordered = list.clone();
    ordered.sort_by_key(|(id, _)| !is_me(id));
    let count = ordered.len();
    let members = if ordered.is_empty() {
        actor.clone()
    } else {
        ordered
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let creator = s(data, "creatorId");
    let by_actor = [("actor", actor.as_str())];
    let by_members = [("members", members.as_str())];
    let both = [("actor", actor.as_str()), ("members", members.as_str())];
    Some(match act {
        // One member joining by themselves; the creator alone is the creation; anything else
        // is members added by the actor.
        "join" if count == 1 && list[0].0 == creator && !creator.is_empty() => {
            phrase("event.created", &by_actor)
        }
        "join" if count <= 1 && (list.is_empty() || list[0].0 == actor_id) => {
            phrase("event.joined", &by_members)
        }
        "join" => {
            let key = if count > 1 || members == you() {
                "event.added_many"
            } else {
                "event.added_one"
            };
            let by = if is_me(&actor_id) {
                phrase("event.you_lower", &[])
            } else {
                actor.clone()
            };
            phrase(key, &[("members", members.as_str()), ("by", by.as_str())])
        }
        "leave" => phrase("event.left", &by_members),
        "remove_member" => phrase("event.removed", &both),
        "block_member" => phrase("event.blocked", &both),
        "update" => {
            let group = s(data, "groupName");
            if group.is_empty() {
                phrase("event.updated", &by_actor)
            } else {
                phrase(
                    "event.renamed",
                    &[("actor", actor.as_str()), ("group", group.as_str())],
                )
            }
        }
        "update_avatar" => phrase("event.photo", &by_actor),
        "add_admin" => phrase("event.admin_added", &both),
        "remove_admin" => phrase("event.admin_removed", &both),
        "new_link" => match data.get("info").map(|i| s(i, "group_link")) {
            Some(link) if !link.is_empty() => phrase("event.link", &[("link", link.as_str())]),
            _ => phrase("event.link_new", &by_actor),
        },
        "update_setting" => phrase("event.settings", &by_actor),
        "new_pin_topic" | "pin_message" => phrase("event.pinned", &by_actor),
        "unpin_topic" => phrase("event.unpinned", &by_actor),
        "update_pin_topic" => phrase("event.pin_updated", &by_actor),
        "update_board" | "update_topic" => phrase("event.board", &by_actor),
        "group_type" => phrase("event.community", &[]),
        _ => return None,
    })
}

/// The content of `m`. See the module docs.
pub fn parse(m: &GroupMsg) -> Parsed {
    parse_named(m, &|_| None)
}

/// A display name by uid, from whatever the caller knows.
pub type Names<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The name a system line shows for `uid`: the known one, else a generic word.
pub(super) fn known_name(names: Names<'_>, uid: &str) -> String {
    names(uid)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| super::word("Someone", "Ai đó").to_owned())
}

/// [`parse`], with `names` to fill in the users a system line mentions without naming them.
pub fn parse_named(m: &GroupMsg, names: Names<'_>) -> Parsed {
    let quote = quote(m);
    let content = parse_content(m, names);
    let quick_replies = action::quick_replies(m.extra.get("quickReply").or_else(|| {
        // Some shapes keep it with the content's params.
        m.content.get("quickReply")
    }));
    Parsed {
        content,
        quote,
        quick_replies,
    }
}

/// The uids a system line of `m` mentions without a name in the message itself
/// (`highLightsV2` entries with a `uid` and no `dpn`), for the caller to look up.
pub fn notice_unnamed_users(m: &GroupMsg) -> Vec<String> {
    let mut out = Vec::new();
    let mut scan = |v: &Value| {
        if let Some(list) = v.get("highLightsV2").and_then(Value::as_array) {
            for h in list {
                let uid = s(h, "uid");
                if !uid.is_empty() && s(h, "dpn").is_empty() && !out.contains(&uid) {
                    out.push(uid);
                }
            }
        }
    };
    let content = object(Some(&m.content));
    let params = object(content.get("params"));
    scan(&params);
    scan(&object(params.get("customMsg")));
    scan(&object(params.get("custom_message")));
    out
}
