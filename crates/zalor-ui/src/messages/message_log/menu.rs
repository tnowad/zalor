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
    if crate::components::menu::entry(ui, icons::STAR, label).clicked() {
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
    if crate::components::menu::entry(ui, icons::FOLDER, t("collections.add")).clicked() {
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
        let label = if pinned { t("msg.unpin") } else { t("msg.pin") };
        // A group may reserve pinning to its owner and admins (`setTopicOnly`).
        let may = state.may(conv, zalor_model::group_admin::Action::PinMessage);
        let why = t("gadmin.err_permission");
        if crate::components::menu::entry_if(ui, may, icons::PUSH_PIN, label, why).clicked() {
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
        if crate::components::menu::entry(
            ui,
            crate::icons::ARROW_BEND_UP_LEFT,
            t("msg.quote_selected"),
        )
        .clicked()
        {
            actions.push(LogAction::ReplyToSelection {
                uid: m.uid,
                selected: selected.to_owned(),
                at: found.selected_at,
            });
            ui.close();
        }
    } else if reactable
        && crate::components::menu::entry(ui, crate::icons::ARROW_BEND_UP_LEFT, t("common.reply"))
            .clicked()
    {
        actions.push(LogAction::Reply(m.uid));
        ui.close();
    }
    // Block sharing: forwarding shows disabled; nothing that copies or saves is offered.
    let blocked = state.sharing_blocked(conv);
    let forward = extras::icons::ARROW_BEND_UP_RIGHT;
    if reactable
        && zalor_model::forwardable(&m.body)
        && crate::components::menu::entry_if(
            ui,
            !blocked,
            forward,
            t("chat.forward"),
            t("sharing.on"),
        )
        .clicked()
    {
        actions.push(LogAction::Forward(m.uid));
        ui.close();
    }
    if reactable
        && !blocked
        && zalor_model::forwardable(&m.body)
        && zalor_model::my_docs::cloud_conv(state).is_some_and(|c| c != *conv)
        && crate::components::menu::entry(ui, crate::icons::CLOUD, t("msg.save_to_my_docs"))
            .clicked()
    {
        actions.push(LogAction::SaveToMyDocs(m.uid));
        ui.close();
    }
    if matches!(m.body, MessageBody::Location(_))
        && crate::components::menu::entry(ui, crate::icons::MAP_PIN, t("place.view")).clicked()
    {
        crate::place_ui::request(ui.ctx(), m.uid);
        ui.close();
    }
    if let Some(url) = &found.link {
        if crate::components::menu::entry(ui, crate::icons::ARROW_SQUARE_OUT, t("msg.open_link"))
            .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            ui.close();
        }
        if !blocked
            && crate::components::menu::entry(ui, crate::icons::LINK, t("common.copy_link"))
                .clicked()
        {
            ui.ctx().copy_text(url.clone());
            ui.close();
        }
    }
    if let Some(text) = &found.selected
        && !blocked
        && crate::components::menu::entry(ui, crate::icons::FILE, t("msg.copy_selected")).clicked()
    {
        ui.ctx().copy_text(text.clone());
        ui.close();
    }
    if let MessageBody::Attachment(a) = &m.body
        && !blocked
        && let Some(caption) = a.caption()
        && crate::components::menu::entry(ui, crate::icons::FILE, t("msg.copy_caption")).clicked()
    {
        ui.ctx().copy_text(caption.to_owned());
        ui.close();
    }
    if let Some(text) = m.body.text()
        && crate::components::menu::entry_if(
            ui,
            !blocked,
            icons::FILE,
            t("parts.copy_text"),
            t("sharing.on"),
        )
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
        && crate::components::menu::entry(ui, crate::icons::TEXT_AA, t("msg.select_text")).clicked()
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
        && crate::components::menu::entry(ui, crate::icons::TEXT_AA, t("translate.menu")).clicked()
    {
        actions.push(LogAction::Translate(m.uid));
        ui.close();
    }
    sticker_items(ui, m, actions);
    if !matches!(m.body, MessageBody::Notice(_))
        && crate::components::menu::entry(ui, crate::icons::CHECKS, t("msg.select")).clicked()
    {
        msg_select::begin(ui.ctx(), conv.as_str(), m.uid);
        ui.close();
    }
    attachment_items(ui, m, blocked, actions);
    #[cfg(not(target_arch = "wasm32"))]
    make_sticker_item(ui, state, conv, m, actions);
    crate::msg_menu::items(ui, state, conv, m, found.selected.as_deref(), actions);
    if reactable {
        ui.separator();
        // `RecallMessage` (danger) comes before "Delete for me" in the original's menu order
        // (`menu.context.message.recallMessage`, 19357185) and shows while `canRecall` holds.
        if state.can_recall(conv, m.uid, time_fmt::now().millis())
            && crate::components::menu::entry(ui, crate::icons::ARROW_CLOCKWISE, t("recall.menu"))
                .clicked()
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
            && crate::components::menu::danger(ui, crate::icons::X, t("recall.delete_all"))
                .clicked()
        {
            actions.push(LogAction::DeleteForAll(m.uid));
            ui.close();
        }
        let trash = extras::icons::TRASH;
        if crate::components::menu::danger(ui, trash, t("chat.delete_for_me")).clicked() {
            actions.push(LogAction::DeleteForMe(m.uid));
            ui.close();
        }
    }
}

/// A sticker's menu item: "View sticker set".
pub(super) fn sticker_items(ui: &mut Ui, m: &Message, actions: &mut Vec<LogAction>) {
    if let MessageBody::Sticker(s) = &m.body
        && s.category != 0
        && crate::components::menu::entry(ui, crate::icons::STICKER, t("sticker.view_pack"))
            .clicked()
    {
        actions.push(LogAction::ShowStickerPack(s.category));
        ui.close();
    }
}

/// The address of `m`'s picture, when a sticker may be made of it. A sticker is kept
/// unencrypted, sent wherever its owner likes and does not disappear, so not where the chat
/// blocks sharing, is or may be encrypted, or the message disappears.
#[cfg(not(target_arch = "wasm32"))]
fn sticker_source<'a>(state: &State, conv: &ConvId, m: &'a Message) -> Option<&'a str> {
    let MessageBody::Attachment(a) = &m.body else {
        return None;
    };
    let url = a.viewer_url()?;
    let refused = !matches!(a.kind, AttachmentKind::Image { .. })
        || state.sharing_blocked(conv)
        || !state.may_look_up(conv)
        || state.message_ttl(m) != 0
        // A picture sent while the chat was encrypted carries its key in its address.
        || url.contains("e2esession=");
    (!refused).then_some(url)
}

#[cfg(not(target_arch = "wasm32"))]
fn make_sticker_item(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    actions: &mut Vec<LogAction>,
) {
    if let Some(url) = sticker_source(state, conv, m)
        && crate::components::menu::entry(ui, crate::icons::STICKER, t("sticker.make_from"))
            .clicked()
    {
        actions.push(LogAction::FileAction {
            url: url.to_owned(),
            name: "picture".to_owned(),
            action: crate::files::FileAction::MakeSticker,
        });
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
    if crate::components::menu::entry(
        ui,
        crate::icons::DOWNLOAD_SIMPLE,
        t("common.save_downloads"),
    )
    .clicked()
    {
        actions.push(LogAction::SaveFile {
            url: url.to_owned(),
            name: name.clone(),
        });
        ui.close();
    }
    #[cfg(not(target_arch = "wasm32"))]
    file_items(ui, url, &name, a.kind, actions);
    if crate::components::menu::entry(ui, crate::icons::ARROW_SQUARE_OUT, t("common.open_browser"))
        .clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        ui.close();
    }
    if !blocked
        && crate::components::menu::entry(ui, crate::icons::LINK, t("common.copy_link")).clicked()
    {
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
        if crate::components::menu::entry(ui, file_icon(action), t(key)).clicked() {
            actions.push(LogAction::FileAction {
                url: url.to_owned(),
                name: name.to_owned(),
                action,
            });
            ui.close();
        }
    }
}

/// What stands in front of an action on a file.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_icon(action: crate::files::FileAction) -> &'static str {
    use crate::files::FileAction;
    match action {
        FileAction::SaveAs | FileAction::SaveToGallery => icons::DOWNLOAD_SIMPLE,
        FileAction::CopyImage => icons::IMAGE,
        FileAction::ScanQr => icons::MAGNIFYING_GLASS,
        FileAction::ScanDocument => icons::FILE,
        FileAction::ShowInFolder => icons::FOLDER,
        FileAction::Share => icons::ARROW_SQUARE_OUT,
        _ => icons::ARROW_SQUARE_OUT,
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
    if crate::components::menu::entry(ui, crate::icons::PLAY, t("video.play")).clicked() {
        actions.push(LogAction::PlayVideo {
            url: url.to_owned(),
            name: name.to_owned(),
        });
        ui.close();
    }
    if external
        && crate::components::menu::entry(
            ui,
            crate::icons::ARROW_SQUARE_OUT,
            t("video.open_system"),
        )
        .clicked()
    {
        actions.push(LogAction::OpenFile {
            url: url.to_owned(),
            name: name.to_owned(),
        });
        ui.close();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use zalor_model::{Attachment, ClientEvent};

    fn picture(url: &str) -> Message {
        let mut state = crate::responsive_tests::signed_in_state();
        let attachment = Attachment {
            kind: AttachmentKind::Image {
                width: 10,
                height: 10,
            },
            url: Some(url.into()),
            ..Attachment::default()
        };
        state.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("u:2"),
            message: zalor_model::IncomingMessage {
                server_id: zalor_model::MsgId::new("1"),
                local_id: None,
                sender: zalor_model::UserId::new("2"),
                ts: zalor_model::Timestamp::from_millis(1),
                body: MessageBody::Attachment(attachment),
                reactions: zalor_model::Reactions::default(),
            },
        });
        let window = state.messages(&ConvId::new("u:2")).expect("the chat");
        window.last().expect("the message").clone()
    }

    #[test]
    fn a_sticker_is_made_only_of_a_picture_that_may_leave_its_chat() {
        let conv = ConvId::new("u:2");
        let plain = picture("https://f.zdn.vn/a.jpg");
        let mut state = crate::responsive_tests::signed_in_state();
        assert_eq!(sticker_source(&state, &conv, &plain), None, "not yet known");
        state.apply(ClientEvent::E2eeListed {
            peers: true,
            groups: true,
        });
        assert!(sticker_source(&state, &conv, &plain).is_some());
        let keyed = picture("https://f.zdn.vn/a.jpg?e2esession=k");
        assert_eq!(sticker_source(&state, &conv, &keyed), None);
        state.apply(ClientEvent::E2eeStatus {
            conv: conv.clone(),
            status: Some(zalor_model::E2eeStatus::Ready),
        });
        assert_eq!(sticker_source(&state, &conv, &plain), None, "encrypted");
    }
}
