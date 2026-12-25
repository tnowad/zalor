//! The end-to-end encryption marks of a conversation (`docs/re/e2ee.md`): a lock after the
//! name in the header, and a notice under it when this computer cannot read or send yet.

use crate::tokens::size;
use egui::{Pos2, Rect, Sense, Ui, vec2};
use zalor_model::e2ee::SecurityNotice;
use zalor_model::{AttachmentKind, ConvId, E2eeStatus, MessageBody, State, UserId};

use crate::components::button::Button;
use crate::components::dialog::{self, Choice, ConfirmDialog};
use crate::conversation::ConversationAction;
use crate::i18n::{t, t_dyn, tf};
use crate::message_log::LogAction;
use crate::tokens::{space, text};
use crate::{icons, theme};

/// Paints the lock at `left` (the end of the name), vertically centred on `center_y`, with its
/// hover text. Returns the width used (0 when the chat is not encrypted).
pub(crate) fn header_lock(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    left: f32,
    center_y: f32,
) -> f32 {
    let Some(status) = state.e2ee(conv) else {
        return 0.0;
    };
    let p = theme::palette(ui);
    let color = if status.is_ready() {
        p.text_secondary
    } else {
        p.warn
    };
    let galley = ui.painter().layout_no_wrap(
        icons::LOCK.to_owned(),
        theme::regular(size::ICON_SMALL),
        color,
    );
    let pos = Pos2::new(left + 6.0, center_y - galley.size().y / 2.0);
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, color);
    let hint = match status {
        E2eeStatus::Ready => t("e2ee.ready_hint"),
        E2eeStatus::NotReady(text) => t_dyn(text),
    };
    let lock = ui
        .interact(rect, ui.scope_id().with("e2ee-lock"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    crate::components::named(&lock, || hint.to_string());
    if lock.clicked() {
        ui.data_mut(|d| d.insert_temp(intro_id(), conv.clone()));
    }
    rect.width() + 6.0
}

fn intro_id() -> egui::Id {
    egui::Id::unique("zalor-e2ee-intro")
}

/// The encryption dialogs of the open chat: what end-to-end encryption means (from the lock),
/// "turn it off?" when the contact cannot take encrypted messages, and the refusal to add
/// people to a full encrypted group (which replaces the add-members dialog).
pub(crate) fn dialogs(
    ctx: &egui::Context,
    state: &State,
    conv: &ConvId,
    add_members: &mut Option<crate::member_dialog::AddMemberDialog>,
    actions: &mut Vec<ConversationAction>,
) {
    if ctx.data(|d| d.get_temp::<ConvId>(intro_id())).as_ref() == Some(conv) && intro(ctx) {
        ctx.data_mut(|d| d.remove::<ConvId>(intro_id()));
    }
    if state.e2ee_offer() == Some(conv)
        && let Some(accept) = offer(ctx)
    {
        actions.push(ConversationAction::E2eeOffer(accept));
    }
    if let Some((closed, off)) = ctx.data(|d| d.get_temp::<(ConvId, bool)>(closed_id()))
        && closed == *conv
    {
        ctx.data_mut(|d| d.remove::<(ConvId, bool)>(closed_id()));
        actions.push(ConversationAction::CloseSecurityNotice(off));
    }
    if add_members.is_some() && state.e2ee_group_full(conv) {
        let (create, closed) = group_full(ctx);
        if create {
            actions.push(ConversationAction::NewGroup);
        }
        if create || closed {
            *add_members = None;
        }
    }
}

/// Zalo's "End to end encryption" introduction. Returns whether it was closed.
fn intro(ctx: &egui::Context) -> bool {
    let (done, closed) = crate::modal::show_form(
        ctx,
        "zalor-e2ee-intro",
        t("e2ee.intro_title"),
        400.0,
        true,
        &mut (),
        |ui, ()| {
            dialog::body(ui, |ui| {
                for (title, text) in [
                    ("e2ee.intro_encrypt", "e2ee.intro_encrypt_desc"),
                    ("e2ee.intro_secure", "e2ee.intro_secure_desc"),
                    ("e2ee.intro_always", "e2ee.intro_always_desc"),
                ] {
                    ui.strong(t(title));
                    ui.label(t(text));
                    ui.add_space(space::L);
                }
            });
        },
        |ui, ()| {
            let footer = dialog::Footer::new(t("e2ee.got_it")).without_cancel();
            footer.show(ui) == Some(Choice::Confirm)
        },
    );
    done || closed
}

/// "Turn encryption off to keep sending?": `Some` when answered.
fn offer(ctx: &egui::Context) -> Option<bool> {
    let (choice, ()) = ConfirmDialog::new(
        "zalor-e2ee-offer",
        t("e2ee.failed_title"),
        t("e2ee.turn_off"),
    )
    .show(ctx, |ui| {
        ui.label(t("e2ee.failed_desc"));
    });
    choice.map(|c| c == Choice::Confirm)
}

/// The full encrypted group. Returns (create a new group, closed).
fn group_full(ctx: &egui::Context) -> (bool, bool) {
    let (choice, ()) = ConfirmDialog::new(
        "zalor-e2ee-group-full",
        t("e2ee.group_full_title"),
        t("e2ee.create_group"),
    )
    .width(480.0)
    .cancel_label(t("common.close"))
    .show(ctx, |ui| {
        ui.label(tf(
            "e2ee.group_full_desc",
            &[("max", &zalor_model::e2ee::GROUP_MAX_MEMBERS.to_string())],
        ));
    });
    (choice == Some(Choice::Confirm), choice.is_some())
}

/// One line where text of an encrypted chat `conv` is about to go somewhere Zalo keeps it
/// unencrypted (`docs/re/e2ee.md` §13.4). Also while it is not known whether the chat is
/// encrypted; nothing for a chat known not to be.
pub(crate) fn copy_line(ui: &mut Ui, state: &State, conv: &ConvId, key: &'static str) {
    if !state.may_look_up(conv) {
        let line = egui::RichText::new(t(key))
            .weak()
            .size(crate::theme::scaled(text::CAPTION));
        ui.add(egui::Label::new(line).wrap());
    }
}

const SEARCH_LEAVES: &str = "zalor-search-leaves-the-chat";

/// Set as the composer of a chat is drawn: whether its sticker and GIF searches have to say
/// that they go to Zalo.
pub(crate) fn set_search_line(ctx: &egui::Context, say: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(SEARCH_LEAVES), say));
}

/// Whether a search here waits to be asked for: where the chat may be encrypted, nothing
/// typed leaves the device before the person searches.
pub(crate) fn search_asks(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::unique(SEARCH_LEAVES))) == Some(true)
}

/// That a search goes to Zalo, where the chat may be encrypted: the search is the user's own,
/// but the chat around it is not where it goes.
pub(crate) fn search_line(ui: &mut Ui) {
    let id = egui::Id::unique(SEARCH_LEAVES);
    if ui.data(|d| d.get_temp::<bool>(id)) == Some(true) {
        let line = egui::RichText::new(t("e2ee.search_goes"))
            .weak()
            .size(crate::theme::scaled(text::CAPTION));
        ui.add(egui::Label::new(line).wrap());
    }
}

/// An action that takes content of an encrypted chat to where Zalo keeps it unencrypted
/// (`docs/re/e2ee.md` §13.4), held until the person says yes.
pub(crate) struct Leaving {
    conv: ConvId,
    action: ConversationAction,
    line: &'static str,
    confirm: &'static str,
}

impl Leaving {
    /// `Err` holds `action` of the open chat `conv` for [`Leaving::ask`]; `Ok` hands it back
    /// when nothing leaves encryption.
    pub(crate) fn hold(
        state: &State,
        conv: &ConvId,
        action: ConversationAction,
    ) -> Result<ConversationAction, Box<Self>> {
        if state.e2ee(conv).is_none() {
            return Ok(action);
        }
        let body = |uid: u64| {
            state
                .messages(conv)
                .and_then(|w| w.by_uid(uid))
                .map(|m| &m.body)
        };
        let copied = |uid| body(uid).is_some_and(copied_in_clear);
        let asked = match &action {
            ConversationAction::Forward(r) => {
                let leaves = r.targets.iter().any(|t| state.e2ee(t).is_none())
                    && r.uids.iter().any(|&u| copied(u));
                leaves.then_some(("e2ee.copy_forward", "chat.forward"))
            }
            ConversationAction::Log(LogAction::SaveToMyDocs(uid)) => {
                copied(*uid).then_some(("e2ee.copy_cloud", "common.save"))
            }
            ConversationAction::Log(LogAction::SetPinned { uid, pin: true }) => body(*uid)
                .is_some_and(titled_in_clear)
                .then_some(("e2ee.copy_pin", "msg.pin")),
            _ => None,
        };
        match asked {
            Some((line, confirm)) => Err(Box::new(Self {
                conv: conv.clone(),
                action,
                line,
                confirm,
            })),
            None => Ok(action),
        }
    }

    /// The confirmation, while `conv` is still the open chat. Returns what is still waiting
    /// and the action the person agreed to.
    pub(crate) fn ask(
        self,
        ctx: &egui::Context,
        conv: &ConvId,
    ) -> (Option<Self>, Option<ConversationAction>) {
        if self.conv != *conv {
            return (None, None);
        }
        let (choice, ()) =
            ConfirmDialog::new("zalor-e2ee-leave", t("e2ee.leave_title"), t(self.confirm)).show(
                ctx,
                |ui| {
                    ui.label(t(self.line));
                },
            );
        match choice {
            Some(Choice::Confirm) => (None, Some(self.action)),
            Some(Choice::Cancel) => (None, None),
            None => (Some(self), None),
        }
    }
}

/// What a forward can take to a chat without encryption: text and cards. An attachment with a
/// file key is refused there; a GIF has none.
fn copied_in_clear(body: &MessageBody) -> bool {
    match body {
        MessageBody::Text(_)
        | MessageBody::RichText(_)
        | MessageBody::Link(_)
        | MessageBody::Contact(_)
        | MessageBody::Location(_)
        | MessageBody::Template(_) => true,
        MessageBody::Attachment(a) => matches!(a.kind, AttachmentKind::Gif { .. }),
        _ => false,
    }
}

/// Whether a pin of the message sends words of it as the pin's title.
fn titled_in_clear(body: &MessageBody) -> bool {
    match body {
        MessageBody::Attachment(a) => a.kind == AttachmentKind::File || a.caption().is_some(),
        MessageBody::Sticker(_) => false,
        body => copied_in_clear(body) || body.text().is_some(),
    }
}

/// The notice strips under the header: a chat this computer cannot take part in yet, and
/// what changed about its encryption.
pub(crate) fn notice(ui: &mut Ui, state: &State, conv: &ConvId) {
    if let Some(key) = state.e2ee(conv).and_then(E2eeStatus::notice) {
        // Where setting up is what helps.
        let button = match key {
            "e2ee.not_set_up" => Some("e2ee.setup_button"),
            "e2ee.replaced" => Some("e2ee.setup_again"),
            _ => None,
        };
        let text = t_dyn(key).to_owned();
        strip(ui, "zalor-e2ee-notice", |ui, p| {
            ui.label(egui::RichText::new(icons::LOCK).color(p.warn));
            crate::components::note::muted(ui, text);
            if let Some(button) = button
                && Button::secondary(t(button)).show(ui).clicked()
            {
                crate::e2ee_setup_ui::open(ui.ctx(), state);
            }
        });
    }
    let Some(notice) = state.security_notice(conv) else {
        return;
    };
    strip(ui, "zalor-e2ee-trust", |ui, p| {
        ui.vertical(|ui| {
            for line in notice_lines(state, notice) {
                ui.label(egui::RichText::new(line).color(p.text));
            }
            let (explain, button) = if notice.off {
                ("e2ee.off_explain", "e2ee.off_confirm")
            } else {
                ("e2ee.key_explain", "e2ee.dismiss")
            };
            crate::components::note::muted(ui, t(explain));
            if Button::text(t(button)).show(ui).clicked() {
                ui.data_mut(|d| d.insert_temp(closed_id(), (conv.clone(), notice.off)));
            }
        });
    });
}

fn closed_id() -> egui::Id {
    egui::Id::unique("zalor-e2ee-notice-closed")
}

fn strip(ui: &mut Ui, id: &str, content: impl FnOnce(&mut Ui, &theme::Palette)) {
    let p = theme::palette(ui);
    egui::Panel::top(egui::Id::unique(id)).show(ui, |ui| {
        ui.add_space(space::XS);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::XXS);
            ui.add_space(space::S);
            content(ui, p);
        });
        ui.add_space(space::XS);
    });
}

/// What the notice says: one line for encryption turned off, one for changed keys and one for
/// new devices, however many people they are about.
fn notice_lines(state: &State, notice: &SecurityNotice) -> Vec<String> {
    let me = state.account().map(|a| &a.user_id);
    let line = |who: &[UserId], one: &'static str, own: &'static str, many: &'static str| match who
    {
        [] => None,
        [uid] if Some(uid) == me => Some(t(own).to_owned()),
        [uid] => {
            // A name is outside text.
            let name = zalor_model::system_line::plain(state.display_name(uid));
            Some(tf(one, &[("name", &name)]))
        }
        _ => Some(tf(many, &[("count", &who.len().to_string())])),
    };
    notice
        .off
        .then(|| t("e2ee.off").to_owned())
        .into_iter()
        .chain(line(
            &notice.changed,
            "e2ee.key_changed",
            "e2ee.key_changed_own",
            "e2ee.key_changed_many",
        ))
        .chain(line(
            &notice.added,
            "e2ee.new_device",
            "e2ee.new_device_own",
            "e2ee.new_device_many",
        ))
        .collect()
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn the_introduction_keeps_its_button_in_view() {
        crate::responsive_tests::fits_a_finger("encryption introduction", |ui| {
            super::intro(ui.ctx());
        });
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_encryption_offer_fits() {
        fits_a_finger("zalor-e2ee-offer", |ui| {
            offer(ui.ctx());
        });
    }

    #[test]
    fn the_full_group_fits() {
        fits_a_finger("zalor-e2ee-group-full", |ui| {
            group_full(ui.ctx());
        });
    }

    #[test]
    fn leaving_encryption_fits() {
        fits_a_finger("zalor-e2ee-leave", |ui| {
            let leaving = Leaving {
                conv: zalor_model::ConvId::new("g:1"),
                action: ConversationAction::SyncFromPhone,
                line: "e2ee.copy_note",
                confirm: "common.save",
            };
            leaving.ask(ui.ctx(), &zalor_model::ConvId::new("g:1"));
        });
    }
}
