//! Several accounts (docs/accounts.md): the list, switching, adding and removing.

use std::path::Path;

use zalo_client::roster::Remembered;
use zalor_model::{Account, AccountsCommand, RememberedAccount, Snapshot, UserId};

use crate::real::files::{Fence, sign_out};
use crate::real::stores::list_store;
use crate::real::{Arc, ClientEvent, ConnectionState, DeviceId, Platform, Runner, blocking};

/// How long a switch waits for the key of the account it goes to.
const KEY_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

fn cached(root: &Path, uid: &str) -> Option<Box<Snapshot>> {
    crate::cache::load(&crate::cache::path_for(root, uid)?).map(Box::new)
}

/// Stops what an ended sign-in of an account being removed is still writing: waits for the
/// writes under way, and none starts after.
fn silence(fence: &Fence, writers: &[list_store::Writer]) {
    fence.mute();
    fence.close();
    fence.wait();
    writers.iter().for_each(list_store::Writer::close);
}

impl<P: Platform> Runner<P> {
    /// Reports the accounts other than the signed-in one.
    pub(in crate::real) async fn announce_accounts(&mut self) {
        let p = self.platform.clone();
        let mut list = tokio::task::spawn_blocking(move || p.remembered())
            .await
            .unwrap_or_default();
        // An expired session's account is still the current one.
        let current = self.account.as_deref();
        list.retain(|a| Some(a.uid.as_str()) != current);
        // Nothing to say while there is, and was, only the one.
        if list.is_empty() && !self.has_others {
            return;
        }
        self.has_others = !list.is_empty();
        let list = list
            .into_iter()
            .map(|a| RememberedAccount {
                user_id: UserId::new(a.uid),
                display_name: a.name,
                avatar_url: a.avatar_url,
            })
            .collect();
        self.emit(ClientEvent::Accounts(list));
    }

    /// Keeps the signed-in account among the remembered ones, under its name.
    async fn park_current(&mut self) -> Result<(), String> {
        // Without a sign-in that got as far as its name (an expired session), by its id.
        let Some(label) = self.profile.clone().or_else(|| {
            self.account.clone().map(|uid| Remembered {
                uid,
                name: String::new(),
                avatar_url: None,
            })
        }) else {
            return Ok(());
        };
        let p = self.platform.clone();
        blocking(move || p.park_session(&label)).await
    }

    pub(in crate::real) async fn park_if_several(&mut self) {
        if self.has_others
            && let Err(e) = self.park_current().await
        {
            log::warn!("cannot keep the account among the others: {e}");
        }
    }

    pub(in crate::real) async fn accounts(&mut self, command: AccountsCommand) {
        match command {
            AccountsCommand::Switch(uid) => self.switch_to(uid.as_str().to_owned()).await,
            AccountsCommand::Add => self.add_account().await,
            AccountsCommand::Remove(uid) => self.remove_account(uid.as_str().to_owned()).await,
            // Taken in `command`, which drops everything until it comes.
            AccountsCommand::Switched => {}
        }
    }

    /// Ends the current sign-in so that none of it reaches the model from here on. Its files
    /// and login stay.
    async fn leave_account(&mut self) {
        if let Some(gate) = self.gate.take() {
            gate.close();
        }
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
            let _ = task.await;
        }
        // A login that finished just now is for the screen that goes away: it is not signed in
        // over the account that takes over. Its session is stored and gets parked with the
        // others.
        while self.logged_in_rx.try_recv().is_ok() {}
        // A session being saved (the to-do setting) must not land over the next account's.
        let writing: Vec<_> = self.ended.iter().map(|e| e.1.clone()).collect();
        let _ = tokio::task::spawn_blocking(move || writing.iter().for_each(Fence::wait)).await;
        self.stale = true;
        self.password_login = None;
        self.account = None;
        self.profile = None;
        self.connection = ConnectionState::Offline;
    }

    fn accounts_failed(&self, why: &str) {
        self.emit(ClientEvent::AccountKept);
        self.emit(ClientEvent::Error {
            message: zalor_ui::i18n::tf("err.account_switch", &[("e", why)]),
        });
    }

    async fn switch_to(&mut self, uid: String) {
        if self.live.as_ref().is_some_and(|l| l.uid == uid) {
            return self.emit(ClientEvent::AccountKept);
        }
        if let Err(e) = self.park_current().await {
            return self.accounts_failed(&e);
        }
        let p = self.platform.clone();
        let target = uid.clone();
        let root = self.platform.sync_root().ok();
        let keyring = self.platform.e2ee_keyring();
        // The key of what it has sealed, before anything of it is read or written. A store that
        // does not answer does not hold up the switch: the cache then waits for the key.
        if let Some(root) = root {
            let uid = target.clone();
            let fetch = tokio::task::spawn_blocking(move || {
                crate::cache::fetch_key(&root, &uid, keyring);
            });
            if tokio::time::timeout(KEY_WAIT, fetch).await.is_err() {
                log::warn!("the key store does not answer");
            }
        }
        let known = tokio::task::spawn_blocking(move || {
            p.remembered().into_iter().find(|a| a.uid == target)
        })
        .await
        .ok()
        .flatten();
        self.leave_account().await;
        let p = self.platform.clone();
        let target = uid.clone();
        let loaded = blocking(move || {
            p.activate_session(&target)?;
            p.load_session()
        })
        .await;
        let session = match loaded {
            Ok(Some(session)) if session.uid == uid => session,
            other => {
                let why = other.err().unwrap_or_default();
                log::warn!("cannot switch accounts: {why}");
                self.emit(ClientEvent::AccountSwitched {
                    next: None,
                    cache: None,
                });
                self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::tf("err.account_switch", &[("e", &why)]),
                });
                self.announce_accounts().await;
                return;
            }
        };
        // Its chats from the cache at once, in the step that clears the old account's.
        let root = self.platform.sync_root().ok();
        let target = uid.clone();
        let cache = tokio::task::spawn_blocking(move || cached(&root?, &target))
            .await
            .ok()
            .flatten();
        let next = cache.as_ref().map_or_else(
            || Account {
                user_id: UserId::new(uid.clone()),
                display_name: known.as_ref().map(|k| k.name.clone()).unwrap_or_default(),
                phone: None,
                avatar_url: known.and_then(|k| k.avatar_url),
            },
            |c| c.account.clone(),
        );
        self.emit(ClientEvent::AccountSwitched {
            next: Some(next),
            cache,
        });
        let (p, s) = (self.platform.clone(), session.clone());
        let device = tokio::task::spawn_blocking(move || p.session_device(&s))
            .await
            .unwrap_or_else(|_| DeviceId::for_session(None, &session));
        self.sign_in(session, device, true).await;
        // Also when that sign-in did not get through.
        self.announce_accounts().await;
    }

    /// The sign-in screen for another account; the current one stays the active session until
    /// that succeeds.
    async fn add_account(&mut self) {
        if let Err(e) = self.park_current().await {
            return self.accounts_failed(&e);
        }
        self.leave_account().await;
        self.emit(ClientEvent::AccountSwitched {
            next: None,
            cache: None,
        });
        self.announce_accounts().await;
    }

    async fn remove_account(&mut self, uid: String) {
        if self.live.as_ref().is_some_and(|l| l.uid == uid) {
            return;
        }
        let p = Arc::clone(&self.platform);
        let keep = self.live.as_ref().map(|l| l.uid.clone());
        let target = uid.clone();
        // What that account's earlier sign-ins are still writing stops first, or it would
        // bring a file back.
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.ended)
            .into_iter()
            .partition(|e| e.0 == uid);
        self.ended = kept;
        let removed = blocking(move || {
            for (_, fence, writers) in &gone {
                silence(fence, writers);
            }
            // Noted first, as at sign-out.
            sign_out::owe(&*p, &target);
            p.forget_session(&target)?;
            sign_out::retry(&*p, keep.as_deref());
            Ok(())
        })
        .await;
        if let Err(e) = removed {
            self.emit(ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.session_remove", &[("e", &e.clone())]),
            });
        }
        if self.account.as_deref() == Some(uid.as_str()) {
            self.account = None;
        }
        // The list changed, even if to empty.
        self.has_others = true;
        self.announce_accounts().await;
    }

    /// What is kept of a new sign-in for the list of accounts.
    pub(in crate::real) async fn remember_sign_in(&mut self, account: &Account) {
        let label = Remembered {
            uid: account.user_id.as_str().to_owned(),
            name: account.display_name.clone(),
            avatar_url: account.avatar_url.clone(),
        };
        let p = self.platform.clone();
        let uid = label.uid.clone();
        self.profile = Some(label);
        let _ = tokio::task::spawn_blocking(move || p.unpark_session(&uid)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_accounts_late_writers_write_nothing() {
        let (fence, writer) = (Fence::default(), list_store::Writer::default());
        // Taken before the removal, run after it.
        let ticket = writer.ticket();
        silence(&fence, std::slice::from_ref(&writer));
        let mut wrote = false;
        writer.run(ticket, || wrote = true);
        assert!(!wrote);
        assert!(fence.write(|| ()).is_none());
        assert!(fence.write_unless_signed_out(|| ()).is_none());
    }
}
