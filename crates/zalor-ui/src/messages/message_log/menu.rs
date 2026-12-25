//! The message's context menu.

use super::LogAction;
use crate::components::menu_body;
use crate::i18n::t;
use crate::icons;
use crate::log_extras as extras;
use crate::msg_select;
use crate::reactions;
use crate::time_fmt;
use egui::Ui;
use zalor_model::AttachmentKind;
use zalor_model::ConvId;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::State;

/// The menu's Star / Unstar item (`STR_TOOLTIP_STAR_MSG`, `STR_TOOLTIP_UNSTAR_MSG`), right after
/// Pin like the original; `couldStarMessage` decides whether Star is offered.
pub(super) fn star_item(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    actions: &mut Vec<LogAction>,
) {
    let starred = m
        .server_id
        .as_ref()
        .is_some_and(|id| state.is_starred(conv, id));
    if !(starred || zalor_model::starred::starrable(m)) {
        return;
    }
    let label = if starred {
        t("msg.unstar")
    } else {
        t("msg.star")
    };
    if ui.button(format!("{} {label}", icons::STAR)).clicked() {
        actions.push(LogAction::SetStarred {
            uid: m.uid,
            star: !starred,
        });
        ui.close();
    }
}

/// "Add to collection": what can be starred, except a disappearing message.
fn collect_item(ui: &mut Ui, state: &State, m: &Message, actions: &mut Vec<LogAction>) {
    if !zalor_model::starred::starrable(m) || state.message_ttl(m) != 0 {
        return;
    }
    let label = format!("{} {}", icons::FOLDER, t("collections.add"));
    if ui.button(label).clicked() {
        actions.push(LogAction::Collect(m.uid));
        ui.close();
    }
}

/// The bubble's menu ([`menu_body`]).
pub(super) fn menu_items(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    has_mine: bool,
    right_click: bool,
    actions: &mut Vec<LogAction>,
) {
    menu_body(ui, |ui| {
        menu_list(ui, state, conv, m, has_mine, right_click, actions);
    });
}

/// The menu's items: the reaction palette, Pin/Unpin, Reply, Copy text, and Save / Open / Copy link
/// for attachments.
#[allow(clippy::too_many_lines)]
fn menu_list(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    has_mine: bool,
    right_click: bool,
    actions: &mut Vec<LogAction>,
) {
    let reactable = m.server_id.is_some();
    // What was under the pointer at the right-click: a link, or the selected text.
    let found = if right_click {
        msg_select::menu_ctx(ui.ctx(), m.uid)
    } else {
        msg_select::MenuCtx::default()
    };
    let pinned = m
        .server_id
        .as_ref()
        .is_some_and(|id| state.is_pinned(conv, id));
    if reactable {
        if let Some(pick) = reactions::palette(ui, has_mine) {
            actions.push(LogAction::React {
                uid: m.uid,
                emoji: pick.icon().map(str::to_owned),
            });
            ui.close();
        }
        ui.separator();
        let label = if pinned {
            format!("{} {}", icons::PUSH_PIN, t("msg.unpin"))
        } else {
            format!("{} {}", icons::PUSH_PIN, t("msg.pin"))
        };
        // A group may reserve pinning to its owner and admins (`setTopicOnly`).
        if ui
            .add_enabled(
                state.may(conv, zalor_model::group_admin::Action::PinMessage),
                egui::Button::new(label),
            )
            .on_disabled_hover_text(t("gadmin.err_permission"))
            .clicked()
        {
            actions.push(LogAction::SetPinned {
                uid: m.uid,
                pin: !pinned,
            });
            ui.close();
        }
        star_item(ui, state, conv, m, actions);
        collect_item(ui, state, m, actions);
    }
    // With part of the text selected, "Quote" takes the place of "Reply".
    let part = found.selected.as_deref().filter(|selected| {
        crate::msg_menu::partial_quote_of(state, conv, m, selected, found.selected_at).is_some()
    });
    if let Some(selected) = part.filter(|_| reactable) {
        if ui.button(t("msg.quote_selected")).clicked() {
            actions.push(LogAction::ReplyToSelection {
                uid: m.uid,
                selected: selected.to_owned(),
                at: found.selected_at,
            });
            ui.close();
        }
    } else if reactable && ui.button(t("common.reply")).clicked() {
        actions.push(LogAction::Reply(m.uid));
        ui.close();
    }
    // Block sharing: forwarding shows disabled; nothing that copies or saves is offered.
    let blocked = state.sharing_blocked(conv);
    if reactable
        && zalor_model::forwardable(&m.body)
        && ui
            .add_enabled(
                !blocked,
                egui::Button::new(format!(
                    "{} {}",
                    extras::icons::ARROW_BEND_UP_RIGHT,
                    t("chat.forward")
                )),
            )
            .on_disabled_hover_text(t("sharing.on"))
            .clicked()
    {
        actions.push(LogAction::Forward(m.uid));
        ui.close();
    }
    if reactable
        && !blocked
        && zalor_model::forwardable(&m.body)
        && zalor_model::my_docs::cloud_conv(state).is_some_and(|c| c != *conv)
        && ui.button(t("msg.save_to_my_docs")).clicked()
    {
        actions.push(LogAction::SaveToMyDocs(m.uid));
        ui.close();
    }
    if let Some(url) = &found.link {
        if ui.button(t("msg.open_link")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            ui.close();
        }
        if !blocked && ui.button(t("common.copy_link")).clicked() {
            ui.ctx().copy_text(url.clone());
            ui.close();
        }
    }
    if let Some(text) = &found.selected
        && !blocked
        && ui.button(t("msg.copy_selected")).clicked()
    {
        ui.ctx().copy_text(text.clone());
        ui.close();
    }
    if let MessageBody::Attachment(a) = &m.body
        && !blocked
        && let Some(caption) = a.caption()
        && ui.button(t("msg.copy_caption")).clicked()
    {
        ui.ctx().copy_text(caption.to_owned());
        ui.close();
    }
    if let Some(text) = m.body.text()
        && ui
            .add_enabled(!blocked, egui::Button::new(t("parts.copy_text")))
            .on_disabled_hover_text(t("sharing.on"))
            .clicked()
    {
        ui.ctx().copy_text(text.to_owned());
        ui.close();
    }
    // With a finger: dragging selects in this bubble until the bar's Done.
    if right_click
        && !blocked
        && m.body.text().is_some()
        && msg_select::touch_input(ui.ctx())
        && ui.button(t("msg.select_text")).clicked()
    {
        msg_select::begin_text(ui.ctx(), conv.as_str(), m.uid);
        ui.close();
    }
    if reactable
        && !blocked
        && state.may_look_up(conv)
        && m.body
            .text()
            .is_some_and(|text| zalor_model::translate::detect(text).is_some())
        && ui.button(t("translate.menu")).clicked()
    {
        actions.push(LogAction::Translate(m.uid));
        ui.close();
    }
    sticker_items(ui, m, actions);
    if !matches!(m.body, MessageBody::Notice(_)) && ui.button(t("msg.select")).clicked() {
        msg_select::begin(ui.ctx(), conv.as_str(), m.uid);
        ui.close();
    }
    attachment_items(ui, m, blocked, actions);
    crate::msg_menu::items(ui, state, conv, m, found.selected.as_deref(), actions);
    if reactable {
        ui.separator();
        // `RecallMessage` (danger) comes before "Delete for me" in the original's menu order
        // (`menu.context.message.recallMessage`, 19357185) and shows while `canRecall` holds.
        if state.can_recall(conv, m.uid, time_fmt::now().millis())
            && ui.button(t("recall.menu")).clicked()
        {
            actions.push(LogAction::Recall(vec![m.uid]));
            ui.close();
        }
        if !m.outgoing
            && state
                .conversation(conv)
                .is_some_and(zalor_model::Conversation::is_group)
            && state.composer().members(conv).is_none()
        {
            actions.push(LogAction::LoadMembers);
        }
        if state.can_delete_for_all(conv, m.uid, time_fmt::now().millis())
            && ui.button(t("recall.delete_all")).clicked()
        {
            actions.push(LogAction::DeleteForAll(m.uid));
            ui.close();
        }
        if ui
            .button(format!(
                "{} {}",
                extras::icons::TRASH,
                t("chat.delete_for_me")
            ))
            .clicked()
        {
            actions.push(LogAction::DeleteForMe(m.uid));
            ui.close();
        }
    }
}

/// A sticker's menu item: "View sticker set".
pub(super) fn sticker_items(ui: &mut Ui, m: &Message, actions: &mut Vec<LogAction>) {
    if let MessageBody::Sticker(s) = &m.body
        && s.category != 0
        && ui.button(t("sticker.view_pack")).clicked()
    {
        actions.push(LogAction::ShowStickerPack(s.category));
        ui.close();
    }
}

/// An attachment's menu items: Play / Open, Save, Open in the browser and Copy link. With
/// block sharing a photo or video only plays, and no link is copied.
pub(super) fn attachment_items(
    ui: &mut Ui,
    m: &Message,
    blocked: bool,
    actions: &mut Vec<LogAction>,
) {
    let MessageBody::Attachment(a) = &m.body else {
        return;
    };
    let Some(url) = a.viewer_url() else {
        return;
    };
    let name = if a.name.is_empty() || a.kind.picture_size().is_some() {
        url.split(['?', '#'])
            .next()
            .and_then(|p| p.rsplit('/').next())
            .filter(|n| n.contains('.'))
            .unwrap_or("download")
            .to_owned()
    } else {
        a.name.clone()
    };
    let kept = blocked && zalor_model::sharing::protected(a.kind);
    if matches!(a.kind, AttachmentKind::Video { .. }) {
        video_menu(ui, url, &name, !kept, actions);
    }
    if kept {
        return;
    }
    if ui.button(t("common.save_downloads")).clicked() {
        actions.push(LogAction::SaveFile {
            url: url.to_owned(),
            name: name.clone(),
        });
        ui.close();
    }
    #[cfg(not(target_arch = "wasm32"))]
    file_items(ui, url, &name, a.kind, actions);
    if ui.button(t("common.open_browser")).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        ui.close();
    }
    if !blocked && ui.button(t("common.copy_link")).clicked() {
        ui.ctx().copy_text(url.to_owned());
        ui.close();
    }
}

/// Save as..., Copy image, Show in folder and Open with... (they work on the downloaded copy).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_items(
    ui: &mut Ui,
    url: &str,
    name: &str,
    kind: AttachmentKind,
    actions: &mut Vec<LogAction>,
) {
    use crate::files::FileAction;
    let copyable = matches!(
        kind,
        AttachmentKind::Image { .. } | AttachmentKind::Gif { .. }
    );
    let mut items = vec![(FileAction::SaveAs, "files.save_as")];
    if copyable {
        items.push((FileAction::CopyImage, "files.copy_image"));
        items.push((FileAction::ScanQr, "qr.scan"));
        items.push((FileAction::ScanDocument, "scan.title"));
    }
    // A phone has no folder to show; its menu has "Share" (`msg_menu`).
    if crate::platform::get().is_none() {
        items.push((FileAction::ShowInFolder, "files.show_in_folder"));
    }
    items.push((FileAction::OpenWith, "files.open_with"));
    for (action, key) in items {
        if ui.button(t(key)).clicked() {
            actions.push(LogAction::FileAction {
                url: url.to_owned(),
                name: name.to_owned(),
                action,
            });
            ui.close();
        }
    }
}

/// A video's "Play" and "Open in system player" menu items.
pub(super) fn video_menu(
    ui: &mut Ui,
    url: &str,
    name: &str,
    external: bool,
    actions: &mut Vec<LogAction>,
) {
    if ui.button(t("video.play")).clicked() {
        actions.push(LogAction::PlayVideo {
            url: url.to_owned(),
            name: name.to_owned(),
        });
        ui.close();
    }
    if external && ui.button(t("video.open_system")).clicked() {
        actions.push(LogAction::OpenFile {
            url: url.to_owned(),
            name: name.to_owned(),
        });
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, Attachment, AttachmentKind, ClientEvent, Conversation, ConversationKind,
        IncomingMessage, MsgId, Reactions, State, Timestamp, UserId,
    };

    use super::*;

    fn state() -> State {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        state.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("g:1"),
                ConversationKind::Group { member_count: 3 },
                "Group",
            ),
            Conversation::new(
                ConvId::new("u:2"),
                ConversationKind::Direct {
                    peer: UserId::new("2"),
                },
                "Two",
            ),
        ]));
        let attachment = |kind, name: &str| {
            MessageBody::Attachment(Attachment {
                kind,
                url: Some(format!("https://f.zadn.vn/{name}")),
                name: name.to_owned(),
                ..Attachment::default()
            })
        };
        let bodies = [
            MessageBody::Text("see https://example.com".into()),
            attachment(
                AttachmentKind::Image {
                    width: 8,
                    height: 8,
                },
                "a.jpg",
            ),
            attachment(
                AttachmentKind::Video {
                    width: 8,
                    height: 8,
                },
                "a.mp4",
            ),
            attachment(AttachmentKind::Voice, "a.m4a"),
            attachment(AttachmentKind::File, "a.pdf"),
            attachment(
                AttachmentKind::Gif {
                    width: 8,
                    height: 8,
                },
                "a.gif",
            ),
        ];
        for conv in ["g:1", "u:2"] {
            state.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new(conv),
                messages: bodies
                    .iter()
                    .zip(1..)
                    .map(|(body, n)| IncomingMessage {
                        server_id: MsgId::new(format!("{conv}-{n}")),
                        local_id: None,
                        sender: UserId::new(if n % 2 == 0 { "me" } else { "2" }),
                        ts: Timestamp(1_700_000_000_000 + n),
                        body: body.clone(),
                        reactions: Reactions::default(),
                    })
                    .collect(),
                has_older: false,
            });
        }
        state
    }

    /// The words of every button of the message's menu.
    fn entries(state: &State, conv: &ConvId, m: &Message) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 4000.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            menu_items(ui, state, conv, m, false, false, &mut Vec::new());
        });
        out.textures_delta.clear();
        out.platform_output
            .accesskit_update
            .expect("a tree")
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect()
    }

    #[test]
    fn no_entry_stands_twice_in_a_messages_menu() {
        let state = state();
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::with_lang(lang, || {
                for conv in ["g:1", "u:2"] {
                    let conv = ConvId::new(conv);
                    for m in state.messages(&conv).expect("loaded").iter() {
                        let mut seen = entries(&state, &conv, m);
                        assert!(seen.len() > 3, "{seen:?}");
                        seen.sort();
                        let twice = seen.windows(2).find(|w| w[0] == w[1]);
                        assert!(twice.is_none(), "{twice:?} in {seen:?}");
                    }
                }
            });
        }
    }
}
