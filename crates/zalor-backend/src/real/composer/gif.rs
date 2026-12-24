//! The GIF tab and GIF messages on the live account (docs/re/gif.md).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Feed` (trending) | `GET {sticker}/api/message/giphy/trending` (`GifTrending`) |
//! | `Feed` (search) | `GET {sticker}/api/message/giphy/search` (`GifSearch`) |
//! | `Send` (1-1) | `POST {file}/api/message/gif` (`SendGif`) |
//! | `Send` (group) | `POST {file}/api/group/gif` (`SendGroupGif`) |
//!
//! All unverified live (shapes from the PC bundle, no capture). A GIF sent in an end-to-end
//! encrypted 1-1 chat is refused: PC's encrypted GIF message (`sendGif` of the E2EE sender) is not
//! implemented.

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::gif::{GifList, GifSearch, GifTrending, GifWire, SendGif, SendGroupGif};
use zalo_client::api::vanish::WithTtl;
use zalo_realtime::ThreadKind;
use zalor_model::gif::SOURCE_CHATBAR;
use zalor_model::{ClientEvent, ConvId, GifCommand, GifEvent, GifItem, LocalId};

use super::composer::{ack, client_id};
use super::{Live, map};

/// The picker's item of a server item: the sizes are the original's (PC sends those).
pub fn item(w: GifWire) -> GifItem {
    let normal = if w.normal.url.is_empty() {
        w.original.url.clone()
    } else {
        w.normal.url
    };
    GifItem {
        id: w.id.as_str().to_owned(),
        preview_url: if w.preview.url.is_empty() {
            normal.clone()
        } else {
            w.preview.url
        },
        normal_url: normal,
        original_url: w.original.url,
        width: w.original.width,
        height: w.original.height,
    }
}

fn items(list: GifList) -> Vec<GifItem> {
    list.data_list.into_iter().map(item).collect()
}

pub fn command<T: Transport + 'static>(
    live: Option<Arc<Live<T>>>,
    emit: impl Fn(ClientEvent),
    command: GifCommand,
) {
    match (live, command) {
        (
            None,
            GifCommand::Feed {
                keyword, offset, ..
            },
        ) => emit(ClientEvent::Gif(GifEvent::Feed {
            keyword,
            offset,
            items: None,
        })),
        (None, GifCommand::Send { conv, local_id, .. }) => emit(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
        }),
        (
            Some(live),
            GifCommand::Feed {
                keyword,
                offset,
                limit,
            },
        ) => {
            tokio::spawn(async move {
                let answer = match &keyword {
                    None => {
                        live.api
                            .call_api(&GifTrending { offset, limit }, &live.codec)
                            .await
                    }
                    Some(k) => {
                        let call = GifSearch {
                            keyword: k.clone(),
                            offset,
                            limit,
                        };
                        live.api.call_api(&call, &live.codec).await
                    }
                };
                let items = match answer {
                    Ok(list) => Some(items(list)),
                    Err(e) => {
                        log::debug!("gif list failed: {e}");
                        None
                    }
                };
                live.emit(ClientEvent::Gif(GifEvent::Feed {
                    keyword,
                    offset,
                    items,
                }));
            });
        }
        (
            Some(live),
            GifCommand::Send {
                conv,
                local_id,
                gif,
            },
        ) => {
            tokio::spawn(send(live, conv, local_id, gif));
        }
    }
}

pub(in crate::real) async fn send<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    gif: GifItem,
) {
    let Some((kind, id)) = map::parse_conv(&conv).map(|(k, i)| (k, i.to_owned())) else {
        return;
    };
    let dest = zalo_client::api::upload::Dest {
        group: kind == ThreadKind::Group,
        id: id.clone(),
    };
    if super::e2ee::attach::encrypted(&live, &dest) {
        let fields = zalo_e2ee::outgoing::GifFields {
            href: gif.original_url,
            thumb: gif.normal_url,
            width: gif.width,
            height: gif.height,
            source: SOURCE_CHATBAR,
        };
        let sent = super::e2ee::attach::send_gif(&live, &dest, client_id(local_id), fields).await;
        if let Err(reason) = &sent {
            live.outbox.gave_up(local_id.0, reason);
        }
        return live.emit(match sent {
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
    if super::e2ee::trust::refused_plain(&live, &conv, local_id) {
        return;
    }
    let ttl = live.ttl_of(kind, &id);
    let call = SendGif {
        to: id,
        group: kind == ThreadKind::Group,
        client_id: client_id(local_id),
        thumb: gif.normal_url,
        width: gif.width,
        height: gif.height,
        href: gif.original_url,
        content_id: gif.id,
        source: SOURCE_CHATBAR,
    };
    let result = match kind {
        ThreadKind::Group => {
            let call = WithTtl(SendGroupGif(call), ttl);
            live.api.call_api(&call, &live.codec).await
        }
        ThreadKind::User => live.api.call_api(&WithTtl(call, ttl), &live.codec).await,
    };
    ack(&live, conv, local_id, result);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn items_map_the_servers_pictures() {
        let list: GifList = serde_json::from_value(json!({"data_list": [
            {"id": 5, "preview": {"url": "p"}, "normal": {"url": "n"},
             "original": {"url": "o", "width": 480, "height": 270}},
            {"id": "6", "original": {"url": "o2"}}
        ]}))
        .unwrap();
        let got = items(list);
        assert_eq!(
            got[0],
            GifItem {
                id: "5".into(),
                preview_url: "p".into(),
                normal_url: "n".into(),
                original_url: "o".into(),
                width: 480,
                height: 270,
            }
        );
        // Without a normal picture the original shows; without a still, the animated one.
        assert_eq!(got[1].normal_url, "o2");
        assert_eq!(got[1].preview_url, "o2");
    }
}
