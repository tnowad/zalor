//! The end-to-end encryption marks of a conversation (`docs/re/e2ee.md`): a lock after the
//! name in the header, and a notice under it when this computer cannot read or send yet.

use crate::tokens::size;
use egui::{Pos2, Rect, Sense, Ui, vec2};
use zalor_model::e2ee::SecurityNotice;
use zalor_model::{ConvId, E2eeStatus, State, UserId};

use crate::components::button::Button;
use crate::components::dialog::{self, Choice, ConfirmDialog};
use crate::conversation::ConversationAction;
use crate::i18n::{t, t_dyn, tf};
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
    let (done, closed) = crate::modal::show(
        ctx,
        "zalor-e2ee-intro",
        t("e2ee.intro_title"),
        400.0,
        true,
        |ui| {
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
                Button::primary(t("e2ee.got_it")).show(ui).clicked()
            })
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
/// unencrypted (`docs/re/e2ee.md` §13.4). Nothing for other chats.
pub(crate) fn copy_line(ui: &mut Ui, state: &State, conv: &ConvId, key: &'static str) {
    if state.e2ee(conv).is_some() {
        let line = egui::RichText::new(t(key)).weak().size(text::CAPTION);
        ui.add(egui::Label::new(line).wrap());
    }
}

/// Whether message `uid` of `conv` has text written in an encrypted chat.
pub(crate) fn copies_text(state: &State, conv: &ConvId, uid: u64) -> bool {
    state.e2ee(conv).is_some()
        && state
            .messages(conv)
            .and_then(|w| w.by_uid(uid))
            .is_some_and(|m| match &m.body {
                zalor_model::MessageBody::Attachment(a) => a.caption().is_some(),
                body => body.text().is_some(),
            })
}

/// The notice strips under the header: a chat this computer cannot take part in yet, and
/// what changed about its encryption.
pub(crate) fn notice(ui: &mut Ui, state: &State, conv: &ConvId) {
    if let Some(text) = state.e2ee(conv).and_then(E2eeStatus::notice) {
        let text = t_dyn(text).to_owned();
        strip(ui, "zalor-e2ee-notice", |ui, p| {
            ui.label(egui::RichText::new(icons::LOCK).color(p.warn));
            ui.weak(text);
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
            ui.weak(t(explain));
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
