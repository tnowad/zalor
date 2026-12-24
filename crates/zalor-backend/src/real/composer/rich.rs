//! Rich text, quotes and urgency: between the model and the wire.

use super::{
    BTreeMap, ClientEvent, ConvId, GroupMsg, Live, LocalId, Mention, MentionKind, MentionWire,
    MsgId, Quote, QuoteWire, RichText, SendResult, StyleKind, StyleWire, TextStyle, Transport,
    UrgencyConfig, Value, map, parse_mentions, parse_rtf_content,
};

/// The still picture of sticker `id` when no detail is known (PC's fallback URL).
pub fn sticker_url_by_id(id: u64) -> String {
    format!("https://api.zalo.me/api/emoticon/sticker/webpc?size=130&eid={id}")
}

// ---- receive -----------------------------------------------------------------------------------

/// The styles and mentions of a formatted text (`content` `{action:"rtf"}`) or a text with
/// mentions. `None` for anything else; a plain text comes back without styles.
pub fn rich_text(m: &GroupMsg) -> Option<RichText> {
    let mentions: Vec<Mention> = parse_mentions(&m.extra)
        .into_iter()
        .map(|w| Mention {
            kind: if w.kind == 1 || w.uid == Mention::ALL_UID {
                MentionKind::All
            } else {
                MentionKind::User
            },
            uid: w.uid,
            pos: w.pos,
            len: w.len,
        })
        .collect();
    let (text, styles) = match parse_rtf_content(&m.content) {
        Some((title, props)) => (title, model_styles(&props.styles)),
        None => (m.text()?.to_owned(), Vec::new()),
    };
    Some(
        RichText {
            quick_replies: Vec::new(),
            text,
            styles,
            mentions,
            quote: None,
            urgency: None,
        }
        .sanitized(),
    )
}

#[cfg(test)]
/// [`rich_text`] as a body: [`MessageBody::RichText`] when it has styles or mentions, else
/// [`MessageBody::Text`].
pub fn rich_body(m: &GroupMsg) -> Option<zalor_model::MessageBody> {
    let rich = rich_text(m)?;
    Some(if rich.is_plain() {
        zalor_model::MessageBody::Text(rich.text)
    } else {
        zalor_model::MessageBody::RichText(rich)
    })
}

/// Wire styles (codes joined by `,`) as one model style per known code.
pub fn model_styles(wire: &[StyleWire]) -> Vec<TextStyle> {
    wire.iter()
        .flat_map(|w| {
            w.codes().filter_map(|c| {
                StyleKind::parse(c).map(|kind| TextStyle {
                    start: w.start,
                    len: w.len,
                    kind,
                })
            })
        })
        .collect()
}

// ---- send --------------------------------------------------------------------------------------

/// Model styles as wire entries: one per range, its codes joined by `,` (as PC sends them),
/// ordered by start.
pub fn wire_styles(styles: &[TextStyle]) -> Vec<StyleWire> {
    let mut by_range: BTreeMap<(u32, u32), Vec<String>> = BTreeMap::new();
    for s in styles {
        by_range
            .entry((s.start, s.len))
            .or_default()
            .push(s.kind.code());
    }
    by_range
        .into_iter()
        .map(|((start, len), codes)| StyleWire {
            start,
            len,
            st: codes.join(","),
        })
        .collect()
}

pub fn wire_mentions(mentions: &[Mention]) -> Vec<MentionWire> {
    mentions
        .iter()
        .map(|m| MentionWire {
            pos: m.pos,
            len: m.len,
            uid: m.uid.clone(),
            kind: m.wire_type(),
        })
        .collect()
}

/// `qmsgAttach` for a quoted non-text message, from its item as received: the content object
/// with the URL keys PC/zca-js add (`thumbUrl`, `oriUrl`, `normalUrl`).
pub(super) fn quote_attach(m: &GroupMsg) -> Option<String> {
    let mut obj = m.content.as_object()?.clone();
    let get = |obj: &serde_json::Map<String, Value>, k: &str| {
        obj.get(k).and_then(Value::as_str).map(str::to_owned)
    };
    if let Some(thumb) = get(&obj, "thumb") {
        obj.insert("thumbUrl".into(), thumb.into());
    }
    if let Some(href) = get(&obj, "href") {
        obj.insert("oriUrl".into(), href.clone().into());
        obj.insert("normalUrl".into(), href.into());
    }
    serde_json::to_string(&obj).ok()
}

pub(super) fn quote_wire<T: Transport + 'static>(
    live: &Live<T>,
    group: Option<&str>,
    q: &Quote,
) -> QuoteWire {
    let recent = group.and_then(|g| live.find_recent(g, q.msg.as_str()));
    let owner = q.owner.as_str();
    QuoteWire {
        owner: if owner == live.uid {
            live.uid.clone()
        } else {
            owner.to_owned()
        },
        msg_id: q.msg.as_str().to_owned(),
        cli_msg_id: recent
            .as_ref()
            .map(|m| m.cli_msg_id.as_str().to_owned())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| q.cli_msg_id.to_string()),
        msg_type: q.msg_type,
        ts: q.ts.millis(),
        text: q.text.clone(),
        partial: q.partial.map(|p| (p.pos, p.len)),
        attach: recent
            .as_ref()
            .filter(|_| q.msg_type != zalo_client::api::composer::CLIENT_MSG_TEXT)
            .and_then(quote_attach),
    }
}

pub(in crate::real) fn ack<T: Transport + 'static>(
    live: &Live<T>,
    conv: ConvId,
    local_id: LocalId,
    result: zalo_client::Result<SendResult>,
) {
    live.emit(match result {
        Ok(sent) if !sent.msg_id.is_empty() => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(sent.msg_id.as_str()),
            ts: map::now(),
        },
        Ok(_) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason: zalor_ui::i18n::t("err.no_message_id").to_owned(),
        },
        Err(e) => {
            live.outbox.note(local_id.0, &e);
            ClientEvent::SendFailed {
                conv,
                local_id,
                reason: e.to_string(),
            }
        }
    });
}

pub(in crate::real) fn e2ee_ack<T: Transport + 'static>(
    live: &Live<T>,
    conv: ConvId,
    local_id: LocalId,
    result: Result<MsgId, String>,
) {
    live.emit(match result {
        Ok(server_id) => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id,
            ts: map::now(),
        },
        Err(reason) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason,
        },
    });
}

/// `important_msg_config` of the sign-in over the PC client's defaults (marking off).
pub(in crate::real) fn urgency_config(setting: Option<&serde_json::Value>) -> UrgencyConfig {
    let default = UrgencyConfig::default();
    let number = |key: &str| {
        let value = setting?.get(key)?;
        value.as_i64().or_else(|| value.as_str()?.parse().ok())
    };
    UrgencyConfig {
        enabled: number("enable_mark_urgency") == Some(1),
        per_day: number("limit_send_11").unwrap_or(default.per_day),
        gap_ms: number("gap_send_11").unwrap_or(default.gap_ms),
    }
}

pub(in crate::real) fn client_id(local_id: LocalId) -> i64 {
    // The model's local ids are millisecond timestamps, the shape of Zalo's clientId.
    i64::try_from(local_id.0).unwrap_or(i64::MAX)
}

/// The plaintext quote fields of an encrypted reply; the owner's global id is filled by the
/// sender.
pub(super) fn quote_fields(w: &QuoteWire) -> zalo_e2ee::outgoing::QuoteFields {
    zalo_e2ee::outgoing::QuoteFields {
        msg: w.text.clone(),
        attach: w.attach.clone().unwrap_or_default(),
        owner_name: String::new(),
        owner_global_id: String::new(),
        msg_id: w.msg_id.clone(),
        cli_msg_id: w.cli_msg_id.clone(),
        msg_type: w.msg_type,
        ts: w.ts,
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use serde_json::json;
    use zalor_model::MessageBody;

    fn msg(v: Value) -> GroupMsg {
        zalo_client::api::from_value_lenient(v).unwrap()
    }

    #[test]
    fn rtf_and_mentions_map_to_rich_text() {
        let m = msg(json!({
            "msgId": "1", "cliMsgId": "2", "msgType": "webchat", "uidFrom": "7", "ts": "1",
            "content": {"action": "rtf", "title": "Chào @An nhé",
                        "params": "{\"styles\":[{\"start\":0,\"len\":4,\"st\":\"b,c_db342e\"},{\"start\":9,\"len\":3,\"st\":\"zz\"}],\"ver\":1}"},
            "mentions": [{"uid": "42", "pos": 5, "len": 3, "type": 0}]
        }));
        let Some(MessageBody::RichText(r)) = rich_body(&m) else {
            panic!("{:?}", rich_body(&m));
        };
        assert_eq!(r.text, "Chào @An nhé");
        let codes: Vec<String> = r.styles.iter().map(|s| s.kind.code()).collect();
        assert_eq!(codes, ["b", "c_db342e"], "unknown codes are dropped");
        assert_eq!(r.mentions[0].uid, "42");
        assert_eq!(r.mentions[0].kind, MentionKind::User);

        let plain = msg(json!({"msgId": "1", "content": "xin chào", "msgType": "webchat"}));
        assert_eq!(
            rich_body(&plain),
            Some(MessageBody::Text("xin chào".into()))
        );
        let sticker = msg(json!({"msgId": "1", "content": {"id": 1}, "msgType": "chat.sticker"}));
        assert_eq!(rich_body(&sticker), None);
    }

    #[test]
    fn styles_on_one_range_are_joined_like_pc() {
        let styles = [
            TextStyle {
                start: 4,
                len: 2,
                kind: StyleKind::Italic,
            },
            TextStyle {
                start: 0,
                len: 4,
                kind: StyleKind::Bold,
            },
            TextStyle {
                start: 0,
                len: 4,
                kind: StyleKind::Color(0x0015_a85f),
            },
        ];
        let wire = wire_styles(&styles);
        assert_eq!(
            wire,
            vec![
                StyleWire {
                    start: 0,
                    len: 4,
                    st: "b,c_15a85f".into()
                },
                StyleWire {
                    start: 4,
                    len: 2,
                    st: "i".into()
                },
            ]
        );
        assert_eq!(model_styles(&wire).len(), 3);
    }

    #[test]
    fn mentions_go_out_with_all_as_type_1() {
        let w = wire_mentions(&[Mention {
            uid: Mention::ALL_UID.into(),
            pos: 0,
            len: 4,
            kind: MentionKind::All,
        }]);
        assert_eq!(w[0].kind, 1);
        assert_eq!(w[0].uid, "-1");
    }
}

#[cfg(test)]
mod urgency_tests {
    use zalo_client::api::ApiCall;
    use zalo_client::api::composer::{SendUserStyled, WithUrgency};

    use super::*;

    #[test]
    fn the_server_setting_turns_marking_on() {
        assert_eq!(urgency_config(None), UrgencyConfig::default());
        let on = serde_json::json!({"enable_mark_urgency": 1, "limit_send_11": "5", "gap_send_11": 60000});
        assert_eq!(
            urgency_config(Some(&on)),
            UrgencyConfig {
                enabled: true,
                per_day: 5,
                gap_ms: 60_000
            }
        );
    }

    #[test]
    fn a_mark_goes_as_meta_data() {
        let info = zalo_client::ClientInfo::new("imei-1", "box");
        let call = |mark| {
            WithUrgency(
                SendUserStyled {
                    toid: "1".into(),
                    message: "x".into(),
                    client_id: 2,
                    styles: Vec::new(),
                },
                mark,
            )
            .params(&info)
            .unwrap()
        };
        assert_eq!(
            call(Some(2)).get("metaData"),
            Some(&serde_json::json!({"urgency": 2}))
        );
        assert_eq!(call(None).get("metaData"), None);
    }
}
