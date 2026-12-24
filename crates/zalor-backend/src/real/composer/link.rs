//! Link previews on the live account (docs/re/link-preview.md).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` | `GET {file}/api/message/parselink` (`ParseLink`) |
//! | `Send` (group) | `POST {group}/api/group/sendlink` (`SendGroupLink`) |
//! | `Send` (1-1) | `POST {chat}/api/message/link` (`SendUserLink`) |
//!
//! All three are unverified live (shapes from the PC bundle, no capture). An end-to-end encrypted
//! 1-1 chat gets the text alone: PC's encrypted link message is not implemented.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::composer::mention_info_json;
use zalo_client::api::link::{LinkData, LinkWire, ParseLink, SendGroupLink, SendUserLink};
use zalo_client::api::vanish::WithTtl;
use zalo_realtime::ThreadKind;
use zalor_model::link_preview::url_with_protocol;
use zalor_model::{ClientEvent, ConvId, LinkCommand, LinkEvent, LocalId, OutLink, RichText};

use super::composer::{ack, client_id, e2ee_ack, wire_mentions};
use super::e2ee::trust::plain_refusal;
use super::{Live, map};

/// The card PC builds from a `parselink` answer (`LinkParser.parse` of the server parser plus
/// `getUrlWithHttpProtocol` for the href).
pub fn out_link(url: &str, data: &LinkData) -> OutLink {
    let media = match &data.media {
        Value::Object(_) => data.media.to_string(),
        _ => "{}".to_owned(),
    };
    OutLink {
        href: url_with_protocol(url),
        title: data.title.clone(),
        desc: data.desc.clone(),
        thumb: data.thumb.clone(),
        src: data.src.clone(),
        media,
        kind: data.media.get("type").and_then(Value::as_i64).unwrap_or(0),
    }
}

/// How long the size of a document is waited for.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// The URL of a `.pdf` link and the file's name, which PC shows as the card's title.
fn pdf_target(url: &str) -> Option<(url::Url, String)> {
    let parsed = url::Url::parse(&url_with_protocol(url)).ok()?;
    let last = parsed.path_segments()?.next_back()?;
    // Percent escapes decoded as a form value would be, a `+` kept.
    let escaped = format!("n={}", last.replace('+', "%2B").replace('&', "%26"));
    let name: String = url::form_urlencoded::parse(escaped.as_bytes())
        .next()?
        .1
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    name.to_ascii_lowercase()
        .ends_with(".pdf")
        .then_some((parsed, name))
}

/// The card of a `.pdf` link: PC asks its size with a `HEAD` request and shows the file name and
/// that size (docs/re/link-preview.md). `None` (no answer, no size) leaves it to `parselink`.
async fn pdf_card<T: Transport + 'static>(live: &Live<T>, url: &str) -> Option<OutLink> {
    let (parsed, name) = pdf_target(url)?;
    let host = parsed.host_str().unwrap_or_default().to_owned();
    let (status, length) = live.api.transport().head(parsed, HEAD_TIMEOUT).await.ok()?;
    let size = length.filter(|n| *n > 0 && (200..300).contains(&status))?;
    Some(OutLink {
        href: url_with_protocol(url),
        title: name,
        desc: zalor_model::human_size(size),
        thumb: String::new(),
        src: host,
        media: "{}".to_owned(),
        kind: 0,
    })
}

fn wire(link: &OutLink) -> LinkWire {
    LinkWire {
        href: link.href.clone(),
        src: link.src.clone(),
        title: link.title.clone(),
        desc: link.desc.clone(),
        thumb: link.thumb.clone(),
        kind: link.kind,
        media: link.media.clone(),
    }
}

pub fn command<T: Transport + 'static>(
    live: Option<Arc<Live<T>>>,
    emit: impl Fn(ClientEvent),
    command: LinkCommand,
) {
    match (live, command) {
        (None, LinkCommand::Load { conv, url }) => emit(ClientEvent::Link(LinkEvent::Loaded {
            conv,
            url,
            link: None,
        })),
        (None, LinkCommand::Send { conv, local_id, .. }) => emit(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
        }),
        (Some(live), LinkCommand::Load { conv, url }) => {
            tokio::spawn(async move {
                // `HEAD` goes to the site itself. An encrypted chat was only told that Zalo
                // gets the link, so there the site is not asked.
                if plain_refusal(&live, &conv).is_none()
                    && let Some(link) = pdf_card(&live, &url).await
                {
                    let link = Some(link);
                    return live.emit(ClientEvent::Link(LinkEvent::Loaded { conv, url, link }));
                }
                let answer = live
                    .api
                    .call_api(&ParseLink::new(url.as_str()), &live.codec)
                    .await;
                // A failed or empty answer closes the card: the text goes out as it is.
                let link = match answer {
                    Ok(info) => info.card().map(|d| out_link(&url, &d)),
                    Err(e) => {
                        log::debug!("parselink failed: {e}");
                        None
                    }
                };
                live.emit(ClientEvent::Link(LinkEvent::Loaded { conv, url, link }));
            });
        }
        (
            Some(live),
            LinkCommand::Send {
                conv,
                local_id,
                text,
                link,
            },
        ) => {
            tokio::spawn(send(live, conv, local_id, *text, *link));
        }
    }
}

async fn send<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    text: RichText,
    link: OutLink,
) {
    let Some((kind, id)) = map::parse_conv(&conv).map(|(k, i)| (k, i.to_owned())) else {
        return;
    };
    let client_id = client_id(local_id);
    if kind == ThreadKind::User && super::e2ee::attach::is_peer(&live, &id) {
        let result = super::e2ee::send_styled(&live, &id, client_id, &text.text, None).await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    if kind == ThreadKind::Group && super::e2ee::attach::encrypted_group(&live, &id) {
        let result = super::e2ee::group::send_encrypted(&live, &id, client_id, &text.text).await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    if super::e2ee::trust::refused_plain(&live, &conv, local_id) {
        return;
    }
    let ttl = live.ttl_of(kind, &id);
    let result = match kind {
        ThreadKind::Group => {
            let call = SendGroupLink {
                grid: id,
                msg: text.text,
                client_id,
                link: wire(&link),
                mention_info: mention_info_json(&wire_mentions(&text.mentions)),
            };
            live.api.call_api(&WithTtl(call, ttl), &live.codec).await
        }
        ThreadKind::User => {
            let call = SendUserLink {
                to_id: id,
                msg: text.text,
                client_id,
                link: wire(&link),
            };
            live.api.call_api(&WithTtl(call, ttl), &live.codec).await
        }
    };
    ack(&live, conv, local_id, result);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_pdf_link_is_named_after_its_file() {
        let name = |url| pdf_target(url).map(|(_, name)| name);
        assert_eq!(
            name("a.vn/docs/B%C3%A1o%20c%C3%A1o+1.PDF?x=1#p2").as_deref(),
            Some("Báo cáo+1.PDF")
        );
        assert_eq!(name("https://a.vn/a&b.pdf").as_deref(), Some("a&b.pdf"));
        assert_eq!(name("https://a.vn/page"), None);
        assert_eq!(name("https://a.vn/?f=x.pdf"), None);
        assert_eq!(name("https://a.pdf"), None);
    }

    #[test]
    fn out_link_follows_the_server_parser() {
        let data: LinkData = serde_json::from_value(json!({
            "title": "T", "desc": "D", "thumb": "https://t/x.jpg", "src": "a.vn",
            "media": {"type": 2, "mediaTitle": "T"}
        }))
        .unwrap();
        let l = out_link("a.vn/x", &data);
        assert_eq!(l.href, "https://a.vn/x");
        assert_eq!(l.kind, 2);
        assert_eq!(
            serde_json::from_str::<Value>(&l.media).unwrap(),
            json!({"type": 2, "mediaTitle": "T"})
        );
        // No media object: PC would still send an object; zalor sends an empty one.
        let bare = out_link("https://a.vn/", &LinkData::default());
        assert_eq!((bare.media.as_str(), bare.kind), ("{}", 0));
        assert_eq!(bare.href, "https://a.vn/");
    }
}
