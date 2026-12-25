//! Scripted composer and group-tool replies.

use super::{Shared, send_flow};
use crate::rt;
use std::sync::Arc;
use zalor_model::{ClientEvent, Command};

/// The composer's commands: sends go through [`send_flow`]; the demo has no stickers or
/// members, and one quick message.
/// Stickers in each demo pack.
pub(super) const DEMO_PACK_STICKERS: usize = 12;

/// A demo sticker: no pictures (the demo has none), so the panel shows its placeholders, but an
/// animated one (8 frames) so the sprite code runs.
pub(super) fn demo_sticker(cate_id: u64, id: u64) -> zalor_model::StickerInfo {
    zalor_model::StickerInfo {
        id,
        cate_id,
        kind: 7,
        url: Some(format!("https://demo.invalid/sticker/{id}.png")),
        sprite_url: Some(format!("https://demo.invalid/sprite/{id}.png")),
        text: format!("sticker {id}"),
        total_frames: 8,
        interval_ms: 100,
        fkey: 0,
    }
}

#[allow(clippy::too_many_lines)] // one arm per command
pub(super) fn fake_composer_command(shared: &Arc<Shared>, command: Command) {
    match command {
        Command::SendRich {
            conv,
            local_id,
            text,
            ..
        }
        | Command::SendUrgent {
            conv,
            local_id,
            text,
            ..
        } => {
            rt::spawn(send_flow(shared.clone(), conv, local_id, text.text));
        }
        Command::SendSticker { conv, local_id, .. } => {
            rt::spawn(send_flow(
                shared.clone(),
                conv,
                local_id,
                "[Sticker]".into(),
            ));
        }
        Command::LoadGroupMembers { conv } => {
            shared.emit(ClientEvent::GroupMembersLoaded {
                conv,
                members: zalor_model::GroupMembers::default(),
                profiles: Vec::new(),
            });
        }
        Command::LoadStickerPacks => shared.emit(ClientEvent::StickerPacksLoaded(
            (1..=2)
                .map(|id| zalor_model::StickerPack {
                    id,
                    name: format!("Demo pack {id}"),
                    icon_url: None,
                    total: DEMO_PACK_STICKERS,
                })
                .collect(),
        )),
        Command::LoadStickerStore => shared.emit(ClientEvent::StickerStoreLoaded(
            (1..=6)
                .map(|id| zalor_model::StickerPack {
                    id,
                    name: format!("Demo pack {id}"),
                    icon_url: None,
                    total: DEMO_PACK_STICKERS,
                })
                .collect(),
        )),
        Command::EditStickerPacks(edit) => {
            let mut ids = vec![1, 2];
            edit.apply(&mut ids);
            shared.emit(ClientEvent::StickerPacksLoaded(
                ids.into_iter()
                    .map(|id| zalor_model::StickerPack {
                        id,
                        name: format!("Demo pack {id}"),
                        icon_url: None,
                        total: DEMO_PACK_STICKERS,
                    })
                    .collect(),
            ));
        }
        Command::LoadStickers { pack } => shared.emit(ClientEvent::StickersLoaded {
            pack,
            stickers: (0..DEMO_PACK_STICKERS)
                .map(|i| demo_sticker(pack, pack * 100 + i as u64))
                .collect(),
        }),
        Command::LoadStickerPackInfo { id } => {
            shared.emit(ClientEvent::StickerPackLoaded(zalor_model::StickerPack {
                id,
                name: format!("Demo pack {id}"),
                icon_url: None,
                total: DEMO_PACK_STICKERS,
            }));
        }
        Command::LoadSticker { cate_id, id } => {
            shared.emit(ClientEvent::StickerLoaded(demo_sticker(cate_id, id)));
        }
        Command::LoadSuggestKeywords => shared.emit(ClientEvent::SuggestKeywordsLoaded {
            keywords: vec!["hello".into(), "xin chào".into()],
            max_words: 2,
        }),
        Command::SuggestStickers { keyword } => {
            shared.emit(ClientEvent::StickerSuggestionsLoaded {
                keyword,
                stickers: (0..4).map(|i| demo_sticker(1, 100 + i)).collect(),
            });
        }
        Command::SearchStickers { keyword } => {
            shared.emit(ClientEvent::StickerSearchLoaded {
                keyword,
                stickers: vec![],
            });
        }
        Command::MyStickers(c) => {
            let mut my = shared
                .my
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let zalor_model::my_stickers::MyStickersCommand::Edit(change) = c {
                my.apply(*change);
            }
            shared.emit(ClientEvent::MyStickersLoaded(Box::new(my.clone())));
        }
        Command::LoadQuickMessages => {
            shared.emit(ClientEvent::QuickMessagesLoaded(vec![
                zalor_model::QuickMessage {
                    id: 1,
                    keyword: "chao".into(),
                    text: "Xin chào! Mình sẽ trả lời sớm nhé.".into(),
                    media: false,
                },
            ]));
        }
        Command::SaveQuickMessage { id, .. } => {
            shared.emit(ClientEvent::QuickMessageChanged {
                op: if id.is_some() {
                    zalor_model::QuickOp::Update
                } else {
                    zalor_model::QuickOp::Create
                },
                error: None,
            });
        }
        Command::DeleteQuickMessage { .. } => {
            shared.emit(ClientEvent::QuickMessageChanged {
                op: zalor_model::QuickOp::Delete,
                error: None,
            });
        }
        _ => {}
    }
}

/// The demo has no boards: empty lists, and changes are refused.
pub(super) fn group_tools_reply(command: zalor_model::ToolCommand) -> ClientEvent {
    match command {
        zalor_model::ToolCommand::Load { conv } => {
            ClientEvent::GroupTools(zalor_model::ToolEvent::Loaded {
                conv,
                polls: Some(Vec::new()),
                reminders: Some(Vec::new()),
                notes: Some(Vec::new()),
            })
        }
        _ => ClientEvent::Error {
            message: "Polls, reminders and notes need a Zalo account (not the demo).".into(),
        },
    }
}
