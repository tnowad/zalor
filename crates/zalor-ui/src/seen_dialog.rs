//! The "Seen by" dialog of a group message: tabs All, Seen and Received with the members.

use egui::{Context, Pos2, RichText, ScrollArea, Sense, Ui, vec2};
use zalor_model::{ConvId, ReceiptRoster, State, UserId};

use crate::avatar::Avatar;
use crate::{modal, msg_strings, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    Seen,
    Received,
}

impl Tab {
    const ALL: [Self; 3] = [Self::All, Self::Seen, Self::Received];

    fn name(self) -> &'static str {
        match self {
            Self::All => msg_strings::SEEN_TAB_ALL,
            Self::Seen => msg_strings::SEEN_TAB_SEEN,
            Self::Received => msg_strings::SEEN_TAB_RECEIVED,
        }
    }
}

/// The members `tab` lists.
pub fn tab_users(roster: &ReceiptRoster, tab: Tab) -> Vec<&UserId> {
    match tab {
        Tab::All => roster.all().collect(),
        Tab::Seen => roster.seen.iter().collect(),
        Tab::Received => roster.received.iter().collect(),
    }
}

/// The dialog's state while it is open.
pub struct SeenDialog {
    conv: ConvId,
    uid: u64,
    tab: Tab,
}

impl SeenDialog {
    pub fn new(conv: ConvId, uid: u64) -> Self {
        Self {
            conv,
            uid,
            tab: Tab::All,
        }
    }

    pub fn is_for(&self, conv: &ConvId) -> bool {
        &self.conv == conv
    }

    /// Shows the dialog; returns whether it is done.
    pub fn show(&mut self, ctx: &Context, state: &State) -> bool {
        let ((), closed) = modal::show(
            ctx,
            "zalor-seen-by",
            msg_strings::SEEN_TITLE,
            380.0,
            true,
            |ui| self.body(ui, state),
        );
        closed
    }

    fn body(&mut self, ui: &mut Ui, state: &State) {
        let Some(message) = state.messages(&self.conv).and_then(|w| w.by_uid(self.uid)) else {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.weak(msg_strings::SEEN_EMPTY));
            return;
        };
        let roster = state.receipt_roster(&self.conv, message);
        let p = theme::palette(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            for tab in Tab::ALL {
                let count = tab_users(&roster, tab).len();
                let label = msg_strings::tab_label(tab.name(), count);
                let on = self.tab == tab;
                let text = if on {
                    RichText::new(label).color(p.primary).strong()
                } else {
                    RichText::new(label).color(p.text_secondary)
                };
                if ui.add(egui::Button::new(text).frame(false)).clicked() {
                    self.tab = tab;
                }
            }
        });
        ui.separator();
        if !roster.members_known && self.tab != Tab::Seen {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.weak(msg_strings::SEEN_LOADING_MEMBERS);
            });
        }
        let users = tab_users(&roster, self.tab);
        ScrollArea::vertical()
            .id_salt("zalor-seen-list")
            .max_height(320.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if users.is_empty() {
                    ui.add_space(12.0);
                    ui.vertical_centered(|ui| ui.weak(msg_strings::SEEN_EMPTY));
                }
                for user in users {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
                    Avatar::user(state, user).paint(
                        ui,
                        state,
                        Pos2::new(rect.min.x + 32.0, rect.center().y),
                        36.0,
                    );
                    ui.painter().text(
                        Pos2::new(rect.min.x + 60.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        state.display_name(user),
                        theme::regular(14.0),
                        p.text,
                    );
                }
            });
        ui.add_space(8.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(id: &str) -> UserId {
        UserId::new(id)
    }

    #[test]
    fn tabs_list_seen_received_and_everyone() {
        let roster = ReceiptRoster {
            seen: vec![u("a"), u("b")],
            received: vec![u("c")],
            members_known: true,
        };
        assert_eq!(tab_users(&roster, Tab::All), [&u("a"), &u("b"), &u("c")]);
        assert_eq!(tab_users(&roster, Tab::Seen), [&u("a"), &u("b")]);
        assert_eq!(tab_users(&roster, Tab::Received), [&u("c")]);
        assert!(tab_users(&ReceiptRoster::default(), Tab::All).is_empty());
    }
}
