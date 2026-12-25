//! The dialogs a message's menu opens: "Message detail" (`STR_MSG_DETAIL`: who sent it, when,
//! and for an own message who has seen it) and reporting the message
//! (`docs/re/message-actions.md` sections 14 and 15).

use crate::tokens::pad;
use egui::{Context, RichText, ScrollArea, Ui};
use zalor_model::{ConvId, Message, ReportReason, State, UserId};

use crate::components::loading;
use crate::i18n::{t, tf};
use crate::tokens::{size, space};
use crate::{modal, theme, time_fmt};

/// What a dialog asks of the app.
#[derive(Clone, PartialEq, Eq)]
pub enum MsgRequest {
    Report {
        uid: u64,
        reason: ReportReason,
        text: String,
    },
    /// The report dialog was closed: forget how the report went.
    ReportClosed,
}

zalo_redact::redacted_debug!(
    enum MsgRequest {
        Report,
        ReportClosed,
    }
);

enum Kind {
    Details,
    Report { reason: ReportReason, text: String },
}

/// One open dialog about message `uid` of `conv`.
pub struct MsgDialog {
    conv: ConvId,
    uid: u64,
    kind: Kind,
}

impl MsgDialog {
    pub fn details(conv: ConvId, uid: u64) -> Self {
        Self {
            conv,
            uid,
            kind: Kind::Details,
        }
    }

    pub fn report(conv: ConvId, uid: u64) -> Self {
        Self {
            conv,
            uid,
            kind: Kind::Report {
                reason: ReportReason::Annoying,
                text: String::new(),
            },
        }
    }

    /// Draws the dialog over conversation `conv`. Returns what it asks for and whether it is
    /// done (closed, or its message or conversation is gone).
    pub fn show(
        &mut self,
        ctx: &Context,
        state: &State,
        conv: &ConvId,
    ) -> (Option<MsgRequest>, bool) {
        let message = state.messages(conv).and_then(|w| w.by_uid(self.uid));
        let Some(message) = message.filter(|_| conv == &self.conv) else {
            return (None, true);
        };
        match &mut self.kind {
            Kind::Details => {
                let ((), closed) = modal::show(
                    ctx,
                    "zalor-msg-detail",
                    t("msg.detail_title"),
                    400.0,
                    true,
                    |ui| details_body(ui, state, conv, message),
                );
                (None, closed)
            }
            Kind::Report { reason, text } => {
                let uid = self.uid;
                let (send, closed) = crate::row_dialogs::report_dialog(
                    ctx,
                    "zalor-msg-report",
                    state,
                    reason,
                    text,
                    |ui| {
                        ui.add_space(space::M);
                        ui.horizontal(|ui| {
                            ui.add_space(space::XL);
                            ui.vertical(|ui| {
                                crate::modal::max_width(ui, 380.0);
                                crate::components::note::muted(ui, t("report.attached"));
                                ui.label(excerpt(message));
                                crate::e2ee::copy_line(ui, state, conv, "e2ee.copy_report");
                            });
                        });
                    },
                );
                let request = if closed {
                    Some(MsgRequest::ReportClosed)
                } else {
                    send.then(|| MsgRequest::Report {
                        uid,
                        reason: *reason,
                        text: text.clone(),
                    })
                };
                (request, closed)
            }
        }
    }
}

/// The message in one line, at most 200 characters.
fn excerpt(m: &Message) -> String {
    let text = crate::system_line::body_line(&m.body);
    match text.char_indices().nth(200) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

fn details_body(ui: &mut Ui, state: &State, conv: &ConvId, m: &Message) {
    let p = theme::palette(ui);
    let when = time_fmt::local_naive(m.ts)
        .map(|t| t.format("%H:%M - %d/%m/%Y").to_string())
        .unwrap_or_default();
    ui.add_space(space::M);
    let scrolled = ScrollArea::vertical()
        .id_salt("zalor-msg-detail")
        .max_height(420.0_f32.min(ui.ctx().content_rect().height() - size::HEADER - space::XXL))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                .show(ui, |ui| {
                    ui.label(RichText::new(state.display_name(&m.sender)).strong());
                    ui.label(RichText::new(when).color(p.text_secondary));
                    ui.separator();
                    ui.label(excerpt(m));
                    if !m.outgoing {
                        return;
                    }
                    let roster = state.receipt_roster(conv, m);
                    let list = |ui: &mut Ui, name: &str, users: &[UserId]| {
                        ui.add_space(space::M);
                        ui.label(
                            RichText::new(tf(
                                "chat.tab_count",
                                &[("name", name), ("count", &users.len().to_string())],
                            ))
                            .color(p.text_secondary),
                        );
                        for user in users {
                            ui.label(state.display_name(user));
                        }
                    };
                    list(ui, t("receipt.seen"), &roster.seen);
                    if roster.members_known {
                        list(ui, t("receipt.received"), &roster.received);
                    } else {
                        loading::show(ui, Some(t("chat.receipts_loading")));
                    }
                });
        });
    crate::components::scroll::finger_scroll(ui, &scrolled);
    ui.add_space(space::M);
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_message_details_fit() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let conv = zalor_model::ConvId::new("g:1");
        let uid = core
            .state()
            .messages(&conv)
            .and_then(|w| w.last())
            .expect("a message")
            .uid;
        let mut dialog = MsgDialog::details(conv.clone(), uid);
        fits_a_finger("zalor-msg-detail", |ui| {
            dialog.show(ui.ctx(), core.state(), &conv);
        });
    }
}
