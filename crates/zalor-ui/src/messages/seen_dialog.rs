//! The "Seen by" dialog of a group message: tabs All, Seen and Received with the members.

use crate::components::tabs;
use crate::tokens::space;
use crate::tokens::text;
use egui::{Context, Pos2, ScrollArea, Sense, Ui, vec2};
use zalor_model::group_admin::Action;
use zalor_model::{ConvId, ReceiptRoster, State, UserId};

use crate::avatar::Avatar;
use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::{modal, theme};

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
            Self::All => t("chat.receipts_all"),
            Self::Seen => t("receipt.seen"),
            Self::Received => t("receipt.received"),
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
            t("chat.receipts_title"),
            380.0,
            true,
            |ui| self.body(ui, state),
        );
        closed
    }

    fn body(&mut self, ui: &mut Ui, state: &State) {
        let Some(message) = state.messages(&self.conv).and_then(|w| w.by_uid(self.uid)) else {
            ui.add_space(space::L);
            ui.vertical_centered(|ui| crate::components::note::muted(ui, t("chat.receipts_empty")));
            return;
        };
        let roster = state.receipt_roster(&self.conv, message);
        let p = theme::palette(ui);
        ui.add_space(space::M);
        let labels = Tab::ALL.map(|tab| {
            let count = tab_users(&roster, tab).len();
            let args = [("name", tab.name()), ("count", &count.to_string())];
            (tab, tf("chat.tab_count", &args))
        });
        let choices = labels.each_ref().map(|(tab, label)| (*tab, label.as_str()));
        tabs::show_wrapped(ui, "seen-tabs", &choices, &mut self.tab);
        ui.separator();
        // With the member list hidden, who saw the message is hidden too.
        if !state.may(&self.conv, Action::ViewMembers) {
            ui.vertical_centered(|ui| {
                ui.add_space(space::L);
                crate::components::note::muted(ui, t("chat.receipts_private"));
                ui.add_space(space::L);
            });
            return;
        }
        if !roster.members_known && self.tab != Tab::Seen {
            ui.add_space(space::S);
            ui.horizontal(|ui| {
                ui.add_space(space::XL);
                crate::components::note::muted(ui, t("chat.receipts_loading"));
            });
        }
        let users = tab_users(&roster, self.tab);
        let scrolled = ScrollArea::vertical()
            .id_salt("zalor-seen-list")
            .max_height(320.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if users.is_empty() {
                    ui.add_space(space::L);
                    ui.vertical_centered(|ui| {
                        crate::components::note::muted(ui, t("chat.receipts_empty"))
                    });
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
                    crate::emoji_art::text(
                        ui.painter(),
                        Pos2::new(rect.min.x + 60.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        state.display_name(user),
                        theme::regular(text::BODY),
                        p.text,
                    );
                }
            });
        finger_scroll(ui, &scrolled);
        ui.add_space(space::M);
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
