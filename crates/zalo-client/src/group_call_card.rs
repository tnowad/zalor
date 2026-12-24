//! The chat line of a group call (`chat.recommended`, action `recommened.groupcall`): what
//! Zalo Android reads from it to offer "Join" (`docs/re/calls.md` §10.8).

use serde_json::Value;

/// What a group call's chat line says about the call.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupCallCard {
    pub call_id: u32,
    /// `hostId`.
    pub host_call: u32,
    pub video: bool,
    /// `params.type` 0: the call is going on. Any other type: it is over.
    pub ongoing: bool,
    /// `params.data` (Android's `extraData`) as JSON text, echoed back when joining.
    pub data: String,
}

zalo_redact::redacted_debug!(struct GroupCallCard { call_id, host_call, video, ongoing });

fn object(v: Option<&Value>) -> Value {
    match v {
        Some(o @ Value::Object(_)) => o.clone(),
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The card of a message's `content`, if it is a group call line that names its call and state.
pub fn parse(content: &Value) -> Option<GroupCallCard> {
    let content = object(Some(content));
    if content.get("action").and_then(Value::as_str) != Some("recommened.groupcall") {
        return None;
    }
    let params = object(content.get("params"));
    let id = |key| {
        int(params.get(key))
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n != 0)
    };
    let data = match params.get("data") {
        Some(Value::String(s)) => s.clone(),
        Some(o @ Value::Object(_)) => o.to_string(),
        _ => String::new(),
    };
    Some(GroupCallCard {
        call_id: id("callId")?,
        host_call: id("hostId").unwrap_or(0),
        video: int(params.get("calltype")) == Some(1),
        ongoing: int(params.get("type"))? == 0,
        data,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_running_call_and_an_ended_one() {
        let content = |kind: i64| {
            json!({
                "action": "recommened.groupcall",
                "params": json!({
                    "type": kind, "calltype": 1, "callId": 1_700_000_001, "hostId": "123456789",
                    "data": {"groupId": 7}, "members": [{"userId": 1}],
                })
                .to_string(),
            })
        };
        let card = parse(&content(0)).unwrap();
        assert_eq!(card.call_id, 1_700_000_001);
        assert_eq!(card.host_call, 123_456_789);
        assert!(card.video && card.ongoing);
        assert_eq!(card.data, r#"{"groupId":7}"#);
        assert!(!parse(&content(1)).unwrap().ongoing);
    }

    #[test]
    fn other_lines_are_not_cards() {
        let misscall = json!({"action": "recommened.misscall", "params": "{\"callId\":1}"});
        assert_eq!(parse(&misscall), None);
        // Without a state there is nothing to offer.
        let bare = json!({"action": "recommened.groupcall", "params": "{\"callId\":1}"});
        assert_eq!(parse(&bare), None);
        assert_eq!(parse(&json!("text")), None);
    }
}
