//! Sending styled messages and stickers.

use super::{
    Arc, ConvId, Live, LocalId, MsgId, Quote, RichExtras, RichText, SendGroupMention,
    SendGroupQuote, SendGroupSticker, SendGroupStyled, SendSticker, SendUserQuote, SendUserStyled,
    StickerInfo, StickerRef, StickerSource, StyleWire, ThreadKind, Transport, Urgency, WireSource,
    WithTtl, WithUrgency, ack, client_id, e2ee_ack, map, quote_fields, quote_wire, remember_recent,
    wire_mentions, wire_styles,
};

/// [`send_rich`] in an E2EE chat: the same text, styles and quote, encrypted per device.
pub(super) async fn send_rich_e2ee<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    message: &str,
    styles: Vec<StyleWire>,
    quote: Option<Quote>,
) -> Result<MsgId, String> {
    let props = (!styles.is_empty())
        .then(|| zalo_client::api::composer::TextProperties { styles, ver: 0 }.to_json());
    let Some(q) = quote else {
        return super::super::e2ee::send_styled(live, peer, client_id, message, props.as_deref())
            .await;
    };
    let w = quote_wire(live, None, &q);
    let fields = quote_fields(&w);
    super::super::e2ee::attach::send_quote(
        live,
        peer,
        client_id,
        message,
        props.as_deref(),
        &w.owner,
        fields,
    )
    .await
}

/// A plain text to an end-to-end encrypted peer (the message a new task is made from).
pub(in crate::real) async fn send_text_e2ee<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    message: &str,
) -> Result<MsgId, String> {
    send_rich_e2ee(live, peer, client_id, message, Vec::new(), None).await
}

/// A rich text to an encrypted group.
async fn send_group_e2ee<T: Transport + 'static>(
    live: &Live<T>,
    id: &str,
    client_id: i64,
    message: &str,
    text: &RichText,
    styles: Vec<StyleWire>,
    quote: Option<Quote>,
) -> Result<MsgId, String> {
    let props = (!styles.is_empty())
        .then(|| zalo_client::api::composer::TextProperties { styles, ver: 0 }.to_json());
    let quote = quote.map(|q| {
        let w = quote_wire(live, Some(id), &q);
        (w.owner.clone(), quote_fields(&w))
    });
    super::super::e2ee::group::send_rich(
        live,
        id,
        client_id,
        message,
        props.as_deref(),
        &wire_mentions(&text.mentions),
        quote,
    )
    .await
}

pub(in crate::real) async fn send_rich<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    text: RichText,
    quote: Option<Quote>,
    urgency: Option<Urgency>,
) {
    let Some((kind, id)) = map::parse_conv(&conv).map(|(k, i)| (k, i.to_owned())) else {
        return;
    };
    let api = &live.api;
    let codec = &live.codec;
    let client_id = client_id(local_id);
    let styles = wire_styles(&text.styles);
    let message = text.text.clone();
    if kind == ThreadKind::User && super::super::e2ee::attach::is_peer(&live, &id) {
        let result = send_rich_e2ee(&live, &id, client_id, &message, styles, quote).await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    if kind == ThreadKind::Group && super::super::e2ee::attach::encrypted_group(&live, &id) {
        let result = send_group_e2ee(&live, &id, client_id, &message, &text, styles, quote).await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    if super::super::e2ee::trust::refused_plain(&live, &conv, local_id) {
        return;
    }
    let ttl = live.ttl_of(kind, &id);
    let mark = urgency.map(Urgency::code);
    let result = match (kind, quote) {
        (ThreadKind::Group, Some(q)) => {
            let call = SendGroupQuote {
                quote: quote_wire(&live, Some(&id), &q),
                grid: id,
                message,
                client_id,
                extras: RichExtras {
                    styles,
                    mentions: wire_mentions(&text.mentions),
                },
            };
            api.call_api(&WithTtl(WithUrgency(call, mark), ttl), codec)
                .await
        }
        (ThreadKind::User, Some(q)) => {
            let call = SendUserQuote {
                quote: quote_wire(&live, None, &q),
                toid: id,
                message,
                client_id,
                extras: RichExtras {
                    styles,
                    mentions: Vec::new(),
                },
            };
            api.call_api(&WithTtl(WithUrgency(call, mark), ttl), codec)
                .await
        }
        (ThreadKind::Group, None) if !text.mentions.is_empty() => {
            let call = SendGroupMention {
                grid: id,
                message,
                client_id,
                extras: RichExtras {
                    styles,
                    mentions: wire_mentions(&text.mentions),
                },
            };
            api.call_api(&WithTtl(WithUrgency(call, mark), ttl), codec)
                .await
        }
        (ThreadKind::Group, None) => {
            let call = SendGroupStyled {
                grid: id,
                message,
                client_id,
                styles,
            };
            api.call_api(&WithTtl(WithUrgency(call, mark), ttl), codec)
                .await
        }
        (ThreadKind::User, None) => {
            let call = SendUserStyled {
                toid: id,
                message,
                client_id,
                styles,
            };
            api.call_api(&WithTtl(WithUrgency(call, mark), ttl), codec)
                .await
        }
    };
    ack(&live, conv, local_id, result);
}

pub(in crate::real) async fn send_sticker<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    sticker: StickerInfo,
    source: StickerSource,
) {
    let Some((kind, id)) = map::parse_conv(&conv).map(|(k, i)| (k, i.to_owned())) else {
        return;
    };
    remember_recent(&live, &sticker);
    let wire_source = WireSource {
        zsource: source.zsource(),
        suggest_keyword: source.keyword().map(str::to_owned),
    };
    let sticker_ref = StickerRef {
        id: i64::try_from(sticker.id).unwrap_or_default(),
        cate_id: i64::try_from(sticker.cate_id).unwrap_or_default(),
        kind: sticker.kind,
    };
    let client_id = client_id(local_id);
    if kind == ThreadKind::User && super::super::e2ee::attach::is_peer(&live, &id) {
        let result = super::super::e2ee::attach::send_sticker(
            &live,
            &id,
            client_id,
            sticker_ref.id,
            sticker_ref.cate_id,
            sticker_ref.kind,
        )
        .await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    if kind == ThreadKind::Group && super::super::e2ee::attach::encrypted_group(&live, &id) {
        let numbers = (sticker_ref.id, sticker_ref.cate_id, sticker_ref.kind);
        let result = super::super::e2ee::group::send_sticker(&live, &id, client_id, numbers).await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    if super::super::e2ee::trust::refused_plain(&live, &conv, local_id) {
        return;
    }
    let ttl = live.ttl_of(kind, &id);
    let result = match kind {
        ThreadKind::Group => {
            let call = SendGroupSticker {
                sticker: sticker_ref,
                source: wire_source,
                client_id,
                grid: id,
            };
            live.api.call_api(&WithTtl(call, ttl), &live.codec).await
        }
        ThreadKind::User => {
            let call = SendSticker {
                sticker: sticker_ref,
                source: wire_source,
                client_id,
                toid: id,
            };
            live.api.call_api(&WithTtl(call, ttl), &live.codec).await
        }
    };
    ack(&live, conv, local_id, result);
}
