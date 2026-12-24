//! Several accounts in the window (docs/accounts.md): switching, adding, removing, and keeping
//! the app lock over all of them.

use std::sync::Arc;

use zalor_model::{AccountsCommand, Command, Session, UserId};

use super::UiApp;
use super::leave::Leave;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::i18n::{t, tf};
use crate::model::ModelCore;

impl UiApp {
    /// What the rows of [`crate::switcher`] asked for.
    pub(super) fn account_command(&mut self, core: &mut ModelCore, command: AccountsCommand) {
        // The call is this account's: the rows say to finish it first.
        if core.state().call().is_some() {
            return;
        }
        match command {
            AccountsCommand::Remove(uid) => self.removing_account = Some(uid),
            // Asks first about a recording in the chat that goes away.
            command => self.leave(core, Leave::Account(command)),
        }
    }

    /// Hands over what is still in the window, then asks the client to change accounts.
    pub(super) fn change_account(&mut self, core: &mut ModelCore, command: AccountsCommand) {
        self.conversation.composer_mut().flush_draft(core);
        self.dialog = None;
        core.dispatch(Command::Accounts(command));
    }

    pub(super) fn remove_account_prompt(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let Some(uid) = self.removing_account.clone() else {
            return;
        };
        let Some(account) = core
            .state()
            .other_accounts()
            .iter()
            .find(|a| a.user_id == uid)
        else {
            self.removing_account = None;
            return;
        };
        let name = if account.display_name.is_empty() {
            uid.as_str()
        } else {
            &account.display_name
        };
        let text = tf("accounts.remove_text", &[("name", name)]);
        let choice = ConfirmDialog::new(
            "zalor-remove-account",
            t("accounts.remove_title"),
            t("accounts.remove_yes"),
        )
        .width(360.0)
        .danger()
        .show(ctx, |ui| {
            ui.label(text);
        })
        .0;
        if let Some(choice) = choice {
            self.removing_account = None;
            if choice == Choice::Confirm {
                Arc::make_mut(&mut self.app_prefs.app_lock).remove(uid.as_str());
                core.dispatch(Command::Accounts(AccountsCommand::Remove(uid)));
            }
        }
    }

    /// Everyone on this computer: the signed-in account and the remembered ones.
    fn everyone(core: &ModelCore, current: &str) -> Vec<UserId> {
        let mut all: Vec<UserId> = core
            .state()
            .other_accounts()
            .iter()
            .map(|a| a.user_id.clone())
            .collect();
        all.push(UserId::new(current));
        all
    }

    /// The app lock is the device's: once one account has a passcode, each account without its
    /// own gets that one.
    pub(super) fn cover_accounts(&mut self, core: &ModelCore, account: Option<&str>) {
        let Some(current) = account.filter(|_| !core.state().other_accounts().is_empty()) else {
            return;
        };
        let store = &self.app_prefs.app_lock;
        let all = Self::everyone(core, current);
        let Some(entry) = store
            .get(current)
            .or_else(|| all.iter().find_map(|u| store.get(u.as_str())))
            .cloned()
        else {
            return;
        };
        for user in all {
            if store_lacks(&self.app_prefs.app_lock, &user) {
                Arc::make_mut(&mut self.app_prefs.app_lock).set(user.as_str(), entry.clone());
            }
        }
    }

    /// The passcode was turned off in the dialog (it took the passcode to): for every account,
    /// or the others' would come back to this one.
    pub(super) fn after_lock_dialogs(
        &mut self,
        core: &ModelCore,
        account: Option<&str>,
        had_lock: bool,
    ) {
        let Some(current) = account else {
            return;
        };
        if had_lock && self.app_prefs.app_lock.get(current).is_none() {
            for user in Self::everyone(core, current) {
                Arc::make_mut(&mut self.app_prefs.app_lock).remove(user.as_str());
            }
        }
    }

    /// After a start, or a "Log out" from the lock screen, the next account to show up is
    /// locked: the sign-in screen in between must not be a way past the lock.
    pub(super) fn lock_after_logout(&mut self, core: &ModelCore) {
        let Session::SignedIn(account) = core.state().session() else {
            return;
        };
        // Still the frames of the account that is being logged out.
        if self.logging_out.as_ref() == Some(&account.user_id) {
            return;
        }
        self.logging_out = None;
        if self.lock_due && !self.lock.is_locked() && !core.state().other_accounts().is_empty() {
            let user = account.user_id.as_str();
            self.cover_accounts(core, Some(user));
            self.lock.lock_now(user, &self.app_prefs.app_lock);
        }
        // From here the lock screen decides.
        self.lock_due = false;
    }
}

fn store_lacks(store: &zalor_model::app_lock::LockStore, user: &UserId) -> bool {
    !store.0.contains_key(user.as_str())
}

#[cfg(test)]
mod tests {
    use zalor_model::app_lock::LockEntry;
    use zalor_model::{Account, ClientEvent, RememberedAccount};

    use super::super::back::tests::{CONV, Screen};
    use super::*;

    fn other() -> ClientEvent {
        ClientEvent::Accounts(vec![RememberedAccount {
            user_id: UserId::new("two"),
            display_name: "Hai".into(),
            avatar_url: None,
        }])
    }

    fn two() -> Account {
        Account {
            user_id: UserId::new("two"),
            display_name: "Hai".into(),
            phone: None,
            avatar_url: None,
        }
    }

    fn screen(width: f32) -> Screen {
        let mut s = Screen::with_chat(width);
        s.rig.events.send(other());
        s.settle();
        while s.rig.commands.try_recv().is_ok() {}
        s
    }

    fn asked(s: &Screen) -> Vec<AccountsCommand> {
        s.rig
            .commands
            .try_iter()
            .filter_map(|c| match c {
                Command::Accounts(c) => Some(c),
                _ => None,
            })
            .collect()
    }

    fn do_(s: &mut Screen, command: AccountsCommand) {
        let model = s.rig.app.model().clone();
        let mut core = model.lock();
        s.rig.app.account_command(&mut core, command);
    }

    fn lock_me(s: &mut Screen) {
        let store = Arc::make_mut(&mut s.rig.app.app_prefs.app_lock);
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    }

    #[test]
    fn switching_saves_the_draft_first() {
        for width in [320.0, 1000.0] {
            let mut s = screen(width);
            assert!(s.rig.app.model().lock().state().active().is_some());
            s.frame(vec![egui::Event::Text("chưa gửi".into())]);
            s.frame(Vec::new());
            while s.rig.commands.try_recv().is_ok() {}
            do_(&mut s, AccountsCommand::Switch(UserId::new("two")));
            let sent: Vec<Command> = s.rig.commands.try_iter().collect();
            let draft = sent.iter().position(
                |c| matches!(c, Command::SaveDraft { conv, .. } if conv.as_str() == CONV),
            );
            let switch = sent
                .iter()
                .position(|c| matches!(c, Command::Accounts(AccountsCommand::Switch(_))));
            assert!(switch.is_some(), "{width}: {sent:?}");
            assert!(draft < switch, "{width}: {sent:?}");
        }
    }

    #[test]
    fn removing_asks_first() {
        let mut s = screen(1000.0);
        do_(&mut s, AccountsCommand::Remove(UserId::new("two")));
        s.settle();
        assert!(asked(&s).is_empty());
        assert!(s.rig.app.removing_account.is_some());
    }

    #[test]
    fn the_lock_covers_every_account() {
        let mut s = screen(1000.0);
        lock_me(&mut s);
        s.settle();
        assert!(s.rig.app.app_prefs.app_lock.get("two").is_some());
        // Turned off with the passcode: for everyone.
        Arc::make_mut(&mut s.rig.app.app_prefs.app_lock).remove("me");
        let model = s.rig.app.model().clone();
        s.rig
            .app
            .after_lock_dialogs(&model.lock(), Some("me"), true);
        s.settle();
        assert!(s.rig.app.app_prefs.app_lock.is_empty());
    }

    #[test]
    fn after_a_logout_from_the_lock_screen_the_next_account_is_locked() {
        let mut s = screen(1000.0);
        lock_me(&mut s);
        s.settle();
        assert!(!s.rig.app.lock.is_locked(), "switched on while unlocked");
        // What the lock screen's "Log out" leaves behind.
        Arc::make_mut(&mut s.rig.app.app_prefs.app_lock).remove("me");
        s.rig.app.lock_due = true;
        s.rig.app.logging_out = Some(UserId::new("me"));
        s.rig.events.send(ClientEvent::LoggedOut { reason: None });
        s.settle();
        s.rig.events.send(ClientEvent::AccountSwitched {
            next: Some(two()),
            cache: None,
        });
        s.settle();
        assert!(s.rig.app.lock.is_locked());
    }

    #[test]
    fn switching_from_an_unlocked_window_asks_nothing() {
        let mut s = screen(1000.0);
        lock_me(&mut s);
        s.settle();
        s.rig.events.send(ClientEvent::AccountSwitched {
            next: Some(two()),
            cache: None,
        });
        s.settle();
        assert!(!s.rig.app.lock.is_locked());
    }
}
