//! Feeds the model's cloud segment log ([`zalor_model::SegmentLog`]) from the group history pages
//! and the `reset_cloud_old` control, like the original's `SegmentManager`
//! (`docs/re/cache-system.md` section 3.2).

use serde_json::Value;
use zalo_client::api::GroupMsg;
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{ClientEvent, ConvId, MsgId, Timestamp};

use super::map;

/// The control that tells the client the server has older messages for some groups again
/// (`processCtrlEvents`, `act` `reset_cloud_old`; `data.ids` are group ids).
pub(in crate::real) const RESET_CLOUD_OLD: &str = "reset_cloud_old";

/// The event for a page `getrecentv2` answered for `conv` (`before` = the cursor it was
/// requested with, `None` for the newest page). Sent before the page's `HistoryLoaded`.
pub(in crate::real) fn page_event(
    conv: &ConvId,
    before: Option<&MsgId>,
    msgs: &[GroupMsg],
    has_more: bool,
    at: Timestamp,
) -> ClientEvent {
    ClientEvent::CloudPageLoaded {
        conv: conv.clone(),
        before: before.cloned(),
        ids: msgs
            .iter()
            .filter(|m| !m.msg_id.is_empty())
            .map(|m| MsgId::new(m.msg_id.as_str()))
            .collect(),
        has_more,
        at,
    }
}

pub(in crate::real) fn handles(c: &ControlEvent) -> bool {
    c.act == RESET_CLOUD_OLD
}

/// The groups named by a `reset_cloud_old` control's `data.ids` (numbers or strings).
pub(in crate::real) fn reset_conversations(data: &Value) -> Vec<ConvId> {
    data.get("ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|id| match id {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .map(|id| map::conv_id(ThreadKind::Group, &id))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reset_ids_may_be_numbers_or_strings() {
        let convs = reset_conversations(&json!({"ids": ["11", 22, "", null]}));
        let names: Vec<&str> = convs.iter().map(ConvId::as_str).collect();
        assert_eq!(names, ["g:11", "g:22"]);
        assert!(reset_conversations(&json!({})).is_empty());
    }

    #[test]
    fn a_page_event_carries_its_cursor_and_ids() {
        let msg = |id: &str| GroupMsg {
            msg_id: id.into(),
            ..GroupMsg::default()
        };
        let before = MsgId::new("50");
        let event = page_event(
            &ConvId::new("g:1"),
            Some(&before),
            &[msg("49"), msg("")],
            true,
            Timestamp(7),
        );
        let ClientEvent::CloudPageLoaded {
            before, ids, at, ..
        } = event
        else {
            panic!("wrong event");
        };
        assert_eq!(before, Some(MsgId::new("50")));
        assert_eq!(ids, [MsgId::new("49")]);
        assert_eq!(at, Timestamp(7));
    }
}
