//! The summary of what arrived while the account was busy (`BUSY_PREVIEW`: "When you are busy /
//! Zalo helped you to collect:"), shown once the account is no longer busy.

use crate::components::button::Button;
use crate::tokens::{pad, space, text};
use egui::{Context, RichText, ScrollArea, Sense};
use zalor_model::busy::BusyChat;
use zalor_model::{ConvId, State};

use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::{modal, theme};

/// The lines of one chat (`STR_SUMMARY_*`).
fn lines(state: &State, chat: &BusyChat) -> Vec<String> {
    let mut out = Vec::new();
    for (n, key) in [
        (chat.messages, "busy.messages"),
        (chat.photos, "busy.photos"),
        (chat.files, "busy.files"),
    ] {
        if n > 0 {
            out.push(tf(key, &[("n", &n.to_string())]));
        }
    }
    if let Some(who) = &chat.mentioned_by {
        out.push(tf("busy.mention", &[("name", state.display_name(who))]));
    }
    out
}

/// Shows the summary when there is one; returns the chat a click asks for.
pub fn show(ctx: &Context, core: &mut ModelCore) -> Option<ConvId> {
    let state = core.state();
    if state.user_mode().is_busy() || state.busy_stats().is_empty() {
        return None;
    }
    let mut open = None;
    let mut read = false;
    let mut close = false;
    let ((), closed) = modal::show(
        ctx,
        "zalor-busy-summary",
        t("busy.title"),
        440.0,
        true,
        |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::same(pad::XL))
                .show(ui, |ui| {
                    let p = theme::palette(ui);
                    ui.label(RichText::new(t("busy.desc")).color(p.text_secondary));
                    let scrolled = ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for (conv, chat) in state.busy_stats().chats() {
                            let Some(c) =
                                state.conversation(conv).filter(|_| !state.is_hidden(conv))
                            else {
                                continue;
                            };
                            ui.separator();
                            let name = RichText::new(&c.name).font(theme::semibold(text::BODY));
                            let head = ui.add(egui::Label::new(name).sense(Sense::click()));
                            if head.clicked() {
                                open = Some(conv.clone());
                            }
                            for line in lines(state, chat) {
                                ui.label(RichText::new(line).small().color(p.text));
                            }
                        }
                    });
                    finger_scroll(ui, &scrolled);
                    ui.add_space(space::M);
                    ui.horizontal(|ui| {
                        read = Button::secondary(t("busy.mark_read")).show(ui).clicked();
                        close = Button::secondary(t("busy.close")).show(ui).clicked();
                    });
                });
        },
    );
    if read {
        let convs: Vec<ConvId> = state
            .busy_stats()
            .chats()
            .into_iter()
            .map(|(c, _)| c.clone())
            .collect();
        for conv in convs {
            let commands = core.state_mut().mark_conversation_read(&conv);
            core.dispatch_all(commands);
        }
    }
    if closed || close || read || open.is_some() {
        core.state_mut().clear_busy_stats();
    }
    open
}
