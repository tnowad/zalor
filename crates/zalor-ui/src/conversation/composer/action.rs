//! What the composer toolbar asks for that the composer itself does not do.
//!
//! This file is the contract with the features built next to the composer:
//! - attachments: photos, files, screenshots, name cards, bank account, pasted images;
//! - group tools: poll, reminder, note.
//!
//! The composer emits a [`ComposerAction`]. The app hands it to [`handle`] together with the
//! model and the [`Features`] (attachments, group tools). Keep the variants stable, and add new
//! ones at the end.

use crate::i18n::{t, tf};
use std::sync::Arc;

use zalor_model::ConvId;

use crate::attach::pick::{self, MAX_PER_SEND};
use crate::attach::{AttachRequest, AttachUi};
use crate::group_tools::{GroupToolsUi, ToolKind};
use crate::model::ModelCore;

/// An image pasted into the input and queued as an attachment chip.
#[derive(Clone, Debug, PartialEq)]
pub struct PastedImage {
    /// Unique within the composer.
    pub id: u64,
    pub image: Arc<egui::ColorImage>,
}

/// A toolbar button or editor event that another feature handles.
#[derive(Clone, Debug, PartialEq)]
pub enum ComposerAction {
    /// "Send photos" (toolbar 2): pick images and send them.
    PickPhotos,
    /// "Attach file" (toolbar 3).
    AttachFile,
    /// "Share a name card" (toolbar 4).
    ShareContact,
    /// "Screenshot" (toolbar 5). `hide_window` is the official option to capture with the
    /// Zalo window hidden.
    Screenshot { hide_window: bool },
    /// "Screenshot" after a delay, from the button's menu.
    ScreenshotDelayed { secs: u8 },
    /// "Send bank account" (toolbar 8).
    BankAccount,
    /// More menu: "Create poll" (groups).
    CreatePoll,
    /// More menu: "Create reminder".
    CreateReminder,
    /// More menu: "Create note" (groups).
    CreateNote,
    /// The draft was sent with these pasted images queued: send them after the text.
    SendImages(Vec<PastedImage>),
    /// More menu: "Send folder".
    SendFolder,
    /// "Send from My Documents".
    MyDocuments,
    /// The "HD" button: switch between HD and standard photos (remembered).
    ToggleHdPhotos,
    /// More menu: "Edit and send photos".
    EditPhotos,
    /// More menu: "Draw a doodle".
    Doodle,
    /// More menu: "Scan document".
    ScanDocument,
    /// A pasted image chip was clicked: edit it in place.
    EditPasted(PastedImage),
}

impl ComposerAction {
    /// The feature's name, for a "not available yet" notice.
    pub fn label(&self) -> &'static str {
        match self {
            Self::PickPhotos
            | Self::ToggleHdPhotos
            | Self::EditPhotos
            | Self::Doodle
            | Self::ScanDocument
            | Self::EditPasted(_) => t("composer.sending_photos"),
            Self::AttachFile | Self::SendFolder => t("composer.sending_files"),
            Self::MyDocuments => t("composer.sending_my_docs"),
            Self::ShareContact => t("composer.sharing_card"),
            Self::Screenshot { .. } | Self::ScreenshotDelayed { .. } => t("composer.screenshots"),
            Self::BankAccount => t("composer.sending_bank"),
            Self::CreatePoll => t("composer.polls"),
            Self::CreateReminder => t("composer.reminders"),
            Self::CreateNote => t("composer.notes"),
            Self::SendImages(_) => t("composer.sending_pasted"),
        }
    }
}

/// The features the toolbar drives: attachments and group tools.
pub struct Features<'a> {
    pub ctx: &'a egui::Context,
    pub attach: &'a mut AttachUi,
    pub tools: &'a mut GroupToolsUi,
}

/// Handles `action` for `conv`: the attachment buttons go to [`AttachUi::request`], pasted
/// images through the attachment upload, and the "more" menu to [`GroupToolsUi::open`].
/// Returns a notice to show under the composer.
pub fn handle(
    core: &mut ModelCore,
    conv: &ConvId,
    action: ComposerAction,
    features: &mut Features<'_>,
) -> Option<String> {
    let request = match action {
        ComposerAction::PickPhotos => AttachRequest::PickPhotos,
        ComposerAction::AttachFile => AttachRequest::AttachFile,
        ComposerAction::SendFolder => AttachRequest::SendFolder,
        ComposerAction::MyDocuments => AttachRequest::MyDocuments,
        ComposerAction::EditPhotos => AttachRequest::EditPhotos,
        ComposerAction::Doodle => AttachRequest::Doodle,
        ComposerAction::ScanDocument => AttachRequest::Scan,
        ComposerAction::EditPasted(pasted) => {
            features.attach.edit_pasted(conv, &pasted);
            return None;
        }
        ComposerAction::ShareContact => AttachRequest::ShareContact,
        ComposerAction::Screenshot { hide_window: false } => AttachRequest::Screenshot,
        ComposerAction::Screenshot { hide_window: true } => AttachRequest::ScreenshotHidden,
        ComposerAction::ScreenshotDelayed { secs } => AttachRequest::ScreenshotDelayed(secs),
        ComposerAction::BankAccount => AttachRequest::BankAccount,
        ComposerAction::SendImages(images) => {
            return send_images(core, conv, &images, features.attach.hd_photos());
        }
        ComposerAction::ToggleHdPhotos => {
            features.attach.toggle_hd_photos(features.ctx);
            return None;
        }
        ComposerAction::CreatePoll
        | ComposerAction::CreateReminder
        | ComposerAction::CreateNote => {
            let kind = match action {
                ComposerAction::CreatePoll => ToolKind::Poll,
                ComposerAction::CreateNote => ToolKind::Note,
                _ => ToolKind::Reminder,
            };
            if !crate::group_tools::may_create(core.state(), kind, conv) {
                return Some(t("gadmin.err_permission").to_owned());
            }
            return (!features.tools.open(core, kind, conv))
                .then(|| tf("composer.group_only", &[("what", action.label())]));
        }
    };
    let command = features
        .attach
        .request(features.ctx, core.state(), conv, request);
    core.dispatch_all(command);
    None
}

/// Sends the pasted images as photos (albums of at most [`MAX_PER_SEND`]), through the same
/// upload as picked photos.
fn send_images(
    core: &mut ModelCore,
    conv: &ConvId,
    images: &[PastedImage],
    hd: bool,
) -> Option<String> {
    let mut photos = Vec::with_capacity(images.len());
    let mut failed = None;
    for (i, pasted) in images.iter().enumerate() {
        match pick::color_image_png(&pasted.image) {
            Ok((png, dims)) => {
                let name = if images.len() == 1 {
                    "clipboard.png".to_owned()
                } else {
                    format!("clipboard-{}.png", i + 1)
                };
                photos.push(pick::photo_from_png(&name, png, dims));
            }
            Err(e) => failed = Some(tf("composer.err_paste", &[("e", e.as_str())])),
        }
    }
    let now = crate::time_fmt::now();
    for batch in photos.chunks(MAX_PER_SEND) {
        let command = core.state_mut().send_photos(conv, batch.to_vec(), hd, now);
        core.dispatch_all(command);
    }
    failed
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use zalor_model::{
        Account, AttachCommand, ClientEvent, Command, Conversation, ConversationKind, UserId,
    };

    use super::*;
    use crate::attach::capture::NoCapture;
    use crate::attach::store::PrefsStore;
    use crate::model::{ModelOptions, SharedModel};

    fn rig() -> (SharedModel, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel();
        let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
        {
            let mut core = model.lock();
            core.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Tôi".into(),
                phone: None,
                avatar_url: None,
            }));
            core.apply(ClientEvent::ConversationsLoaded(vec![
                Conversation::new(
                    ConvId::new("g:1"),
                    ConversationKind::Group { member_count: 3 },
                    "Nhóm",
                ),
                Conversation::new(
                    ConvId::new("u:7"),
                    ConversationKind::Direct {
                        peer: UserId::new("7"),
                    },
                    "Lan",
                ),
            ]));
        }
        rx.try_iter().for_each(drop);
        (model, rx)
    }

    /// The toolbar's attachment buttons reach the attachments (the bank dialog asks for the
    /// bank list), pasted images go out through the photo upload, and the "more" menu opens
    /// the group tools (a poll only in a group).
    #[test]
    fn toolbar_actions_reach_attachments_and_group_tools() {
        let (model, rx) = rig();
        let ctx = egui::Context::default();
        let mut attach = AttachUi::new(PrefsStore::memory(), Box::new(NoCapture));
        attach.show_toolbar = false;
        let mut tools = GroupToolsUi::default();
        let direct = ConvId::new("u:7");
        let group = ConvId::new("g:1");
        let mut core = model.lock();
        let mut features = Features {
            ctx: &ctx,
            attach: &mut attach,
            tools: &mut tools,
        };

        assert_eq!(
            handle(
                &mut core,
                &direct,
                ComposerAction::BankAccount,
                &mut features
            ),
            None
        );
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [Command::Attach(AttachCommand::LoadBanks)]
        );

        // The HD button is remembered and reaches the upload.
        assert_eq!(
            handle(
                &mut core,
                &direct,
                ComposerAction::ToggleHdPhotos,
                &mut features
            ),
            None
        );
        assert!(features.attach.hd_photos());
        assert!(crate::attach::hd_shown(&ctx));

        let image = Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::RED));
        let pasted = ComposerAction::SendImages(vec![PastedImage { id: 1, image }]);
        assert_eq!(handle(&mut core, &direct, pasted, &mut features), None);
        let sent = rx.try_iter().collect::<Vec<_>>();
        assert!(
            matches!(
                sent.as_slice(),
                [Command::Attach(AttachCommand::SendPhotos { items, hd: true, .. })]
                    if items.len() == 1
            ),
            "{sent:?}"
        );
        assert_eq!(core.state().uploads(&direct).count(), 1);

        let notice = handle(
            &mut core,
            &direct,
            ComposerAction::CreatePoll,
            &mut features,
        );
        assert_eq!(notice.as_deref(), Some("Polls are for group chats."));
        assert!(features.tools.dialog().is_none());
        assert_eq!(
            handle(&mut core, &group, ComposerAction::CreatePoll, &mut features),
            None
        );
        assert!(features.tools.dialog().is_some());
        assert_eq!(
            handle(
                &mut core,
                &direct,
                ComposerAction::CreateReminder,
                &mut features
            ),
            None
        );
    }
}
