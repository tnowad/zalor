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
            AccountsCommand::Add if !self.app_prefs.accounts_warned => {
                self.adding_account = true;
            }
            // A message on its way is this account's too: the rows say to wait for it.
            command if !core.state().sending() => {
                // Asks first about a recording in the chat that goes away.
                self.leave(core, Leave::Account(command));
            }
            _ => {}
        }
    }

    /// Hands over what is still in the window, then asks the client to change accounts.
    pub(super) fn change_account(&mut self, core: &mut ModelCore, command: AccountsCommand) {
        // Either may have started while a question was open.
        if core.state().call().is_some() || core.state().sending() {
            return;
        }
        self.conversation.composer_mut().flush_draft(core);
        self.dialog = None;
        core.state_mut().begin_account_switch();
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
                self.forget_account_here(uid.as_str());
                core.dispatch(Command::Accounts(AccountsCommand::Remove(uid)));
            }
        }
    }

    /// Asked once, before the first account is added to the one there is.
    pub(super) fn add_account_prompt(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if !self.adding_account {
            return;
        }
        let choice = ConfirmDialog::new(
            "zalor-add-account",
            t("accounts.add"),
            t("accounts.warning_yes"),
        )
        .width(360.0)
        .show(ctx, |ui| {
            ui.label(t("accounts.warning"));
        })
        .0;
        if let Some(choice) = choice {
            self.adding_account = false;
            if choice == Choice::Confirm {
                self.app_prefs.accounts_warned = true;
                if let Some(desktop) = &mut self.desktop {
                    desktop.hooks.app_prefs_changed(&self.app_prefs);
                    self.reported_app_prefs = self.app_prefs.clone();
                }
                self.account_command(core, AccountsCommand::Add);
            }
        }
    }

    /// What the window and the app keep of an account that is removed from this device; the
    /// client removes the login, the chats and the files.
    fn forget_account_here(&mut self, uid: &str) {
        Arc::make_mut(&mut self.app_prefs.app_lock).remove(uid);
        Arc::make_mut(&mut self.app_prefs.accounts).remove(uid);
        Arc::make_mut(&mut self.app_prefs.sync_handled).remove(uid);
        if let Some(desktop) = &mut self.desktop {
            desktop.hooks.app_prefs_changed(&self.app_prefs);
            self.reported_app_prefs = self.app_prefs.clone();
            desktop.hooks.forget_account(uid);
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
        // "Log out" on the lock screen took its passcode away: it does not come back.
        if self
            .logging_out
            .as_ref()
            .is_some_and(|u| u.as_str() == current)
        {
            return;
        }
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

    /// The lock is not left behind by a screen on the way to another account: after a start, a
    /// "Log out" from the lock screen or a lock that ended with a sign-in screen, the account
    /// picked there is locked.
    pub(super) fn follow_lock(&mut self, core: &ModelCore, was_locked: bool) {
        let others = !core.state().other_accounts().is_empty();
        let Session::SignedIn(account) = core.state().session() else {
            self.logging_out = None;
            if was_locked && !self.lock.is_locked() {
                self.lock_due = true;
            }
            self.lock_listed |= self.lock_due && others;
            return;
        };
        // Still the frames of the account that is being logged out.
        if self.logging_out.as_ref() == Some(&account.user_id) {
            return;
        }
        self.logging_out = None;
        if !self.lock_due {
            return;
        }
        let user = account.user_id.as_str();
        if !self.lock.is_locked() {
            if self.lock_listed || others {
                self.cover_accounts(core, Some(user));
                self.lock.lock_now(user, &self.app_prefs.app_lock);
            } else if !self.app_prefs.app_lock.is_empty()
                && self.app_prefs.app_lock.get(user).is_none()
            {
                // An account `zalor login --add` made the active one has no passcode until
                // the others are listed.
                return;
            }
        }
        // From here the lock screen decides.
        self.lock_due = false;
        self.lock_listed = false;
    }
}

/// In place of the window while the client changes accounts.
pub(super) fn switching_screen(ui: &mut egui::Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        ui.centered_and_justified(|ui| {
            ui.label(t("accounts.switching"));
        });
    });
}

fn store_lacks(store: &zalor_model::app_lock::LockStore, user: &UserId) -> bool {
    !store.0.contains_key(user.as_str())
}

#[cfg(test)]
mod tests {
    use zalor_model::app_lock::LockEntry;
    use zalor_model::{Account, ClientEvent, RememberedAccount, Timestamp};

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

    fn switched(s: &mut Screen) {
        s.rig.events.send(ClientEvent::AccountSwitched {
            next: Some(two()),
            cache: None,
        });
        s.settle();
    }

    #[test]
    fn a_second_account_is_added_after_a_warning_and_only_the_first_time() {
        let mut s = screen(1000.0);
        do_(&mut s, AccountsCommand::Add);
        s.settle();
        assert!(s.rig.app.adding_account);
        assert!(asked(&s).is_empty());
        s.rig.app.app_prefs.accounts_warned = true;
        s.rig.app.adding_account = false;
        do_(&mut s, AccountsCommand::Add);
        assert!(!s.rig.app.adding_account);
        assert_eq!(asked(&s), [AccountsCommand::Add]);
    }

    #[test]
    fn a_message_on_its_way_holds_the_switch() {
        let mut s = screen(1000.0);
        let model = s.rig.app.model().clone();
        model
            .lock()
            .state_mut()
            .send_text(&zalor_model::ConvId::new(CONV), "đang gửi", Timestamp(1))
            .expect("a send");
        do_(&mut s, AccountsCommand::Switch(UserId::new("two")));
        do_(&mut s, AccountsCommand::Add);
        s.settle();
        assert!(asked(&s).is_empty());
        assert!(!model.lock().state().switching_accounts());
    }

    #[test]
    fn nothing_acts_on_the_old_account_while_the_switch_is_under_way() {
        let mut s = screen(1000.0);
        let model = s.rig.app.model().clone();
        let conv = zalor_model::ConvId::new(CONV);
        do_(&mut s, AccountsCommand::Switch(UserId::new("two")));
        assert!(model.lock().state().switching_accounts());
        s.settle();
        while s.rig.commands.try_recv().is_ok() {}
        let reply = crate::shell::ShellRequest::Reply {
            conv: conv.clone(),
            text: "trả lời".into(),
        };
        let applied = crate::shell::apply_conversation_request(&model, &reply, false);
        assert_eq!(applied, crate::shell::Applied::Refused);
        s.frame(vec![egui::Event::Text("gõ vào đâu".into())]);
        s.settle();
        assert!(s.rig.commands.try_recv().is_err());
        switched(&mut s);
        assert!(!model.lock().state().switching_accounts());
    }

    #[test]
    fn what_was_left_open_closes_with_the_account() {
        let mut s = screen(1000.0);
        let item = crate::image_viewer::ViewerItem {
            url: "https://p.test/a".into(),
            name: "a.jpg".into(),
            thumb_url: "https://p.test/t".into(),
            origin: None,
        };
        crate::image_viewer::open(&s.ctx, vec![item], 0);
        assert!(crate::image_viewer::is_open(&s.ctx));
        s.rig.app.expired_logout = true;
        switched(&mut s);
        assert!(!crate::image_viewer::is_open(&s.ctx));
        assert!(!s.rig.app.expired_logout);
    }

    #[test]
    fn a_lock_that_ended_on_the_sign_in_screen_asks_the_next_account() {
        let mut s = screen(1000.0);
        lock_me(&mut s);
        s.settle();
        s.rig.app.lock.lock_now("me", &s.rig.app.app_prefs.app_lock);
        assert!(s.rig.app.lock.is_locked());
        // The server refused the session while the window was locked.
        s.rig.events.send(ClientEvent::LoggedOut { reason: None });
        s.settle();
        s.rig.events.send(other());
        s.settle();
        assert!(!s.rig.app.lock.is_locked());
        switched(&mut s);
        assert!(s.rig.app.lock.is_locked());
    }

    #[test]
    fn an_account_the_command_line_added_is_locked_too() {
        let mut s = Screen::with_chat(1000.0);
        let store = Arc::make_mut(&mut s.rig.app.app_prefs.app_lock);
        store.set("two", LockEntry::with_iterations("1234", [3; 16], 20));
        // As at a start: the others are not listed yet.
        s.rig.app.lock_due = true;
        s.settle();
        assert!(!s.rig.app.lock.is_locked());
        s.rig.events.send(other());
        s.settle();
        assert!(s.rig.app.lock.is_locked());
        assert!(s.rig.app.app_prefs.app_lock.get("me").is_some());
    }

    #[test]
    fn the_logged_out_accounts_passcode_does_not_come_back() {
        let mut s = screen(1000.0);
        lock_me(&mut s);
        s.settle();
        Arc::make_mut(&mut s.rig.app.app_prefs.app_lock).remove("me");
        s.rig.app.logging_out = Some(UserId::new("me"));
        s.settle();
        assert!(s.rig.app.app_prefs.app_lock.get("me").is_none());
    }

    #[test]
    fn the_account_questions_fit_a_finger() {
        let mut s = screen(1000.0);
        let model = s.rig.app.model().clone();
        crate::responsive_tests::fits_a_finger("add account", |ui| {
            s.rig.app.adding_account = true;
            let mut core = model.lock();
            s.rig.app.add_account_prompt(ui.ctx(), &mut core);
        });
        crate::responsive_tests::fits_a_finger("remove account", |ui| {
            s.rig.app.removing_account = Some(UserId::new("two"));
            let mut core = model.lock();
            s.rig.app.remove_account_prompt(ui.ctx(), &mut core);
        });
    }
}
