//! "Undo delete conversation" (Zalo Android's optional setting): with it on, a deleted
//! conversation leaves the list at once but its delete is sent only after [`SECONDS`], and until
//! then "Undo" puts it back. Closing the app in that time keeps the conversation.

use crate::components::button::Button;
use crate::tokens::space;
use egui::{Context, Ui};
use zalor_model::{Command, ListCommand, State, UserId};

use crate::i18n::t;
use crate::model::ModelCore;
use crate::theme;

/// How long a delete can be taken back.
pub const SECONDS: f64 = 5.0;

struct Pending {
    ticket: u64,
    command: Command,
    due: f64,
    /// Whose conversation it is: another account never sends it.
    account: UserId,
}

/// The deletes not yet sent.
#[derive(Default)]
pub struct Held {
    pending: Vec<Pending>,
    undo: bool,
}

impl Held {
    /// Keeps `command` back when it is a delete and the setting is on; otherwise returns it.
    pub fn hold(&mut self, ctx: &Context, state: &State, command: Command) -> Option<Command> {
        if !crate::chat_prefs::get(ctx).undo_delete {
            return Some(command);
        }
        let Command::List(ListCommand::Delete { ticket, .. }) = &command else {
            return Some(command);
        };
        let Some(account) = state.account() else {
            return Some(command);
        };
        self.pending.push(Pending {
            ticket: *ticket,
            command,
            due: ctx.input(|i| i.time) + SECONDS,
            account: account.user_id.clone(),
        });
        None
    }

    /// The "Conversation deleted · Undo" line, while something can be taken back.
    pub fn bar(&mut self, ui: &mut Ui) {
        if self.pending.is_empty() {
            return;
        }
        let p = theme::palette(ui);
        ui.horizontal(|ui| {
            ui.add_space(space::L);
            ui.label(egui::RichText::new(t("list.deleted")).color(p.text_secondary));
            if Button::text(t("list.undo")).show(ui).clicked() {
                self.undo = true;
            }
        });
        ui.add_space(space::XS);
    }

    #[cfg(test)]
    pub(crate) fn press_undo(&mut self) {
        self.undo = true;
    }

    /// Takes the deletes back after "Undo", and sends the ones whose time is up.
    pub fn drive(&mut self, ctx: &Context, core: &mut ModelCore) {
        if std::mem::take(&mut self.undo) {
            for p in self.pending.drain(..).rev() {
                core.state_mut().undo_delete(p.ticket);
            }
            ctx.request_repaint();
            return;
        }
        let account = core.state().account().map(|a| a.user_id.clone());
        self.pending
            .retain(|p| account.as_ref() == Some(&p.account));
        let now = ctx.input(|i| i.time);
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| p.due <= now);
        self.pending = later;
        for p in due {
            core.dispatch(p.command);
        }
        if let Some(next) = self.pending.iter().map(|p| p.due).reduce(f64::min) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).max(0.0)));
        }
    }
}
