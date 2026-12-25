//! One action on several chats (read, label, folder, archive, mute, unsnooze) and the few
//! seconds in which "Undo" takes it back. A "mark as read" is only sent once those are over.

use egui::{Context, Ui};
use zalor_model::organizer::arrange::Arrangement;
use zalor_model::{Command, ConvId, ListCommand, UserId};

use crate::chat_list_menu::{Bulk, ListIntent};
use crate::components::button::Button;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::mute::MuteRequest;
use crate::theme;
use crate::tokens::space;

/// What puts an action back as it was.
pub(crate) struct Reversal {
    text: String,
    /// The arrangement before and after the action.
    arranged: Option<Box<(Arrangement, Arrangement)>>,
    /// The label the action gave; only chats that still have it are given their old one.
    label: Option<i64>,
    intents: Vec<ListIntent>,
    unmute: Vec<ConvId>,
    /// Commands not sent yet, with their tickets.
    held: Vec<(u64, Command)>,
}

impl Reversal {
    /// An action that only changed the arrangement.
    pub fn arrangement(text: String, arranged: Box<(Arrangement, Arrangement)>) -> Self {
        Self {
            text,
            arranged: Some(arranged),
            label: None,
            intents: Vec::new(),
            unmute: Vec::new(),
            held: Vec::new(),
        }
    }
}

fn counted(key: &'static str, n: usize) -> String {
    tf(key, &[("n", &n.to_string())])
}

/// Does `bulk` on `convs`; hidden chats are left alone. `None` when nothing changed.
pub(crate) fn run(
    ctx: &Context,
    core: &mut ModelCore,
    bulk: Bulk,
    mut convs: Vec<ConvId>,
    mutes: &mut Vec<MuteRequest>,
) -> Option<Reversal> {
    // "Unhide" is not among these, so nothing here may touch a hidden chat.
    convs.retain(|c| !core.state().is_hidden(c));
    let mut reversal = Reversal {
        text: String::new(),
        arranged: None,
        label: None,
        intents: Vec::new(),
        unmute: Vec::new(),
        held: Vec::new(),
    };
    let before = matches!(bulk, Bulk::Archive(_) | Bulk::Folder(..) | Bulk::Unsnooze)
        .then(|| core.state().arrangement().clone());
    let count = match bulk {
        Bulk::Read => {
            for conv in &convs {
                if let Some(command) = core.state_mut().mark_unread(conv, false)
                    && let Command::List(ListCommand::MarkUnread { ticket, .. }) = &command
                {
                    reversal.held.push((*ticket, command));
                }
            }
            reversal.text = counted("undo.read", reversal.held.len());
            reversal.held.len()
        }
        Bulk::Label(label) => {
            reversal.label = label;
            relabel(core, &convs, label, &mut reversal)
        }
        Bulk::MoveTab(other) => {
            for conv in &convs {
                if let Some(command) = core.state_mut().archive_conversation(conv, other) {
                    core.dispatch(command);
                    reversal
                        .intents
                        .push(ListIntent::Archive(conv.clone(), !other));
                }
            }
            reversal.text = counted("undo.moved", reversal.intents.len());
            reversal.intents.len()
        }
        Bulk::Archive(on) => {
            let n = convs
                .iter()
                .filter(|c| core.state_mut().set_archived(c, on))
                .count();
            reversal.text = counted(
                if on {
                    "undo.archived"
                } else {
                    "undo.unarchived"
                },
                n,
            );
            n
        }
        Bulk::Folder(id, on) => {
            let mut n = 0;
            core.state_mut().arrange(|a| {
                if let Some(f) = a.folders.iter_mut().find(|f| f.id == id) {
                    for conv in &convs {
                        n += usize::from(if on {
                            f.rules.chats.insert(conv.clone())
                        } else {
                            f.rules.chats.remove(conv)
                        });
                    }
                }
            });
            reversal.text = counted(if on { "undo.filed" } else { "undo.unfiled" }, n);
            n
        }
        Bulk::Unsnooze => {
            let n = convs.len();
            for conv in &convs {
                core.state_mut().unsnooze(conv);
            }
            reversal.text = counted("undo.unsnoozed", n);
            n
        }
        Bulk::Mute(choice) => {
            let now = crate::time_fmt::now().millis();
            for conv in &convs {
                // One muted already keeps its own end.
                if !crate::mute::is_muted(ctx, conv.as_str(), now) {
                    mutes.push(MuteRequest {
                        conv: conv.as_str().to_owned(),
                        choice: Some(choice),
                        exceptions: None,
                    });
                    reversal.unmute.push(conv.clone());
                }
            }
            reversal.text = counted("undo.muted", reversal.unmute.len());
            reversal.unmute.len()
        }
    };
    reversal.arranged = before.map(|b| Box::new((b, core.state().arrangement().clone())));
    (count > 0).then_some(reversal)
}

/// Gives `convs` the label; taking it back returns each to the one it had.
fn relabel(
    core: &mut ModelCore,
    convs: &[ConvId],
    label: Option<i64>,
    reversal: &mut Reversal,
) -> usize {
    let state = core.state();
    let changed: Vec<(ConvId, Option<i64>)> = convs
        .iter()
        .map(|c| (c.clone(), state.label_of(c).map(|l| l.id)))
        .filter(|(_, was)| *was != label)
        .collect();
    let ids: Vec<ConvId> = changed.iter().map(|(c, _)| c.clone()).collect();
    let command = core.state_mut().assign_label_many(&ids, label);
    core.dispatch_all(command);
    reversal.text = counted("undo.label", ids.len());
    let mut groups: Vec<(Option<i64>, Vec<ConvId>)> = Vec::new();
    for (conv, was) in changed {
        match groups.iter_mut().find(|(l, _)| *l == was) {
            Some((_, list)) => list.push(conv),
            None => groups.push((was, vec![conv])),
        }
    }
    reversal.intents = groups
        .into_iter()
        .map(|(was, list)| ListIntent::AssignMany(list, was))
        .collect();
    ids.len()
}

/// The last action, while it can still be taken back.
#[derive(Default)]
pub(crate) struct Undoable {
    /// With when the offer ends and whose chats it is about.
    current: Option<(Reversal, f64, UserId)>,
    undo: bool,
}

impl Undoable {
    /// Offers to take `reversal` back; what was offered before is final now.
    pub fn offer(&mut self, ctx: &Context, core: &mut ModelCore, reversal: Reversal) {
        self.settle(core);
        if let Some(account) = core.state().account() {
            let due = ctx.input(|i| i.time) + crate::undo_delete::SECONDS;
            self.current = Some((reversal, due, account.user_id.clone()));
            ctx.request_repaint();
        }
    }

    /// Makes the last action final now: what it holds back is sent.
    pub fn settle(&mut self, core: &mut ModelCore) {
        if let Some((reversal, _, account)) = self.current.take()
            && core.state().account().is_some_and(|a| a.user_id == account)
        {
            core.dispatch_all(reversal.held.into_iter().map(|(_, c)| c));
        }
    }

    /// The "... · Undo" line.
    pub fn bar(&mut self, ui: &mut Ui) {
        let Some((reversal, ..)) = &self.current else {
            return;
        };
        let p = theme::palette(ui);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(space::L);
            ui.label(egui::RichText::new(&reversal.text).color(p.text_secondary));
            if Button::text(t("list.undo")).show(ui).clicked() {
                self.undo = true;
            }
        });
        ui.add_space(space::XS);
    }

    /// Makes the action final when its time is up.
    pub fn expire(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some((_, due, _)) = &self.current else {
            return;
        };
        let left = *due - ctx.input(|i| i.time);
        if left <= 0.0 {
            self.settle(core);
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
    }

    #[cfg(test)]
    pub(crate) fn press_undo(&mut self) {
        self.undo = true;
    }

    /// Takes the action back after "Undo", or makes it final when its time is up. Returns the
    /// intents that put it back.
    pub fn drive(
        &mut self,
        ctx: &Context,
        core: &mut ModelCore,
        mutes: &mut Vec<MuteRequest>,
    ) -> Vec<ListIntent> {
        let Some((.., account)) = &self.current else {
            self.undo = false;
            return Vec::new();
        };
        let same = core
            .state()
            .account()
            .is_some_and(|a| &a.user_id == account);
        if !same {
            self.current = None;
            return Vec::new();
        }
        if std::mem::take(&mut self.undo)
            && let Some((reversal, ..)) = self.current.take()
        {
            for (ticket, _) in reversal.held.iter().rev() {
                core.state_mut().undo_delete(*ticket);
            }
            if let Some(arranged) = &reversal.arranged {
                core.state_mut()
                    .arrange(|a| a.revert(&arranged.0, &arranged.1));
            }
            mutes.extend(reversal.unmute.iter().map(|conv| MuteRequest {
                conv: conv.as_str().to_owned(),
                choice: None,
                exceptions: None,
            }));
            ctx.request_repaint();
            let mut intents = reversal.intents;
            for intent in &mut intents {
                if let ListIntent::AssignMany(convs, _) = intent {
                    let state = core.state();
                    convs.retain(|c| state.label_of(c).map(|l| l.id) == reversal.label);
                }
            }
            return intents;
        }
        self.expire(ctx, core);
        Vec::new()
    }
}
