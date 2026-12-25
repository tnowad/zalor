//! [`BackupRunner`]: the jobs of the Settings dialog, each on a thread of its own.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use zalor_model::{ClientEvent, UserId};
use zalor_ui::{BackupOutcome, BackupRequest, BackupStatus, LeftOut, SharedModel, Waker};

use super::history::{
    History, account_history_path, adopt_unowned, delete_unowned_history, history_of, history_path,
    import_zalo, load_history, save_history,
};
use super::{HISTORY_BUDGET, HISTORY_DIR, MESSAGES_DIR};
use crate::settings::SharedSettings;
use zalor_backend::backup::archive::{
    ArchiveError, Dirs, collect_files, read_archive, write_archive, write_files,
};

/// How often the signed-in account is looked at.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(250);
/// The largest file read as an archive: what may be unpacked from one is 512 MiB, and the
/// packed and sealed file is no larger than that.
const MAX_ARCHIVE_FILE: u64 = 600 << 20;

/// Runs backup jobs for the Settings dialog and reports their status.
#[derive(Clone)]
pub struct BackupRunner {
    status: Arc<Mutex<BackupStatus>>,
    model: SharedModel,
    dirs: Dirs,
    settings: SharedSettings,
    waker: Waker,
    /// The account whose imported history is in the model. Held while history files change.
    shown: Arc<Mutex<Option<(String, u64)>>>,
    /// Run at each step of a job.
    #[cfg(test)]
    pub(super) on_step: Arc<Mutex<Option<StepHook>>>,
}

#[cfg(test)]
pub(super) type StepHook = Box<dyn FnMut(&str, f32) + Send>;

/// The sign-in a job was started for: what it writes of the account, and what it says, ends
/// with that.
struct SignedIn {
    uid: String,
    /// [`crate::cache::sign_outs`] of it then.
    session: u64,
}

impl BackupRunner {
    pub fn new(model: SharedModel, dirs: Dirs, settings: SharedSettings, waker: Waker) -> Self {
        Self {
            status: Arc::default(),
            model,
            dirs,
            settings,
            waker,
            shown: Arc::default(),
            #[cfg(test)]
            on_step: Arc::default(),
        }
    }

    /// Follows the signed-in account on a thread of its own, for as long as the app runs.
    pub fn follow(&self) {
        let runner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-history".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(FOLLOW_INTERVAL);
                    runner.follow_account();
                }
            });
        if let Err(e) = spawned {
            log::warn!("imported history is shown only at start: {e}");
        }
    }

    fn account(&self) -> Option<String> {
        self.signed_in().map(|(uid, _)| uid)
    }

    /// The signed-in account and since which [`State::data_epoch`](zalor_model::State): its
    /// data is read into the model again after another account had the window.
    fn signed_in(&self) -> Option<(String, u64)> {
        let core = self.model.lock();
        let state = core.state();
        let uid = state.account()?.user_id.as_str().to_owned();
        Some((uid, state.data_epoch()))
    }

    /// Shows the imported history of the account that has signed in since the last call.
    pub fn follow_account(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let signed_in = self.signed_in();
        if *shown == signed_in {
            return;
        }
        shown.clone_from(&signed_in);
        let account = signed_in.map(|(uid, _)| uid);
        // How the last job of another account ended is not this one's to read.
        self.update(|s| s.outcome = None);
        let (history, unowned) = match (&account, &self.dirs.data) {
            (Some(uid), Some(data_dir)) => history_of(data_dir, uid),
            _ => (History::default(), false),
        };
        if let Some(uid) = &account
            && history.message_count() > 0
        {
            self.show(uid, &history);
        }
        self.update(|s| s.unowned_history = unowned);
    }

    /// Runs `write` unless `who` has signed out since its job started.
    fn write_for<R>(&self, who: &SignedIn, write: impl FnOnce() -> R) -> Option<R> {
        match self.dirs.data.as_deref() {
            Some(data) => crate::cache::unless_signed_out(data, &who.uid, who.session, write),
            None => Some(write()),
        }
    }

    fn gone(&self, who: &SignedIn) -> bool {
        self.write_for(who, || ()).is_none()
    }

    /// Puts `history` into the model, unless another account is signed in by now.
    fn show(&self, uid: &str, history: &History) {
        let mut core = self.model.lock();
        if core
            .state()
            .account()
            .is_none_or(|a| a.user_id.as_str() != uid)
        {
            return;
        }
        let events = history.events(|id| core.state().display_name(&UserId::new(id)).to_owned());
        for event in events {
            let follow_ups = core.state_mut().apply(event);
            core.dispatch_all(follow_ups);
        }
    }

    pub fn status(&self) -> BackupStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn update(&self, f: impl FnOnce(&mut BackupStatus)) {
        f(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
        self.waker.wake();
    }

    /// [`Self::start_for`] the account signed in now. Not with the model locked.
    #[cfg(test)]
    pub fn start(&self, request: BackupRequest) {
        self.start_for(request, self.account());
    }

    /// Starts `request` on its own thread, for `account`: the one signed in where the user
    /// asked for it. Ignored while another job runs. The model may be locked.
    pub fn start_for(&self, request: BackupRequest, account: Option<String>) {
        let data = self.dirs.data.as_deref();
        let who = account.map(|uid| {
            let session = data.map_or(0, |data| crate::cache::sign_outs(data, &uid));
            SignedIn { uid, session }
        });
        let started = {
            let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
            if status.busy {
                false
            } else {
                *status = BackupStatus {
                    busy: true,
                    fraction: Some(0.0),
                    step: Some("backup.step_decrypt"),
                    outcome: None,
                    unowned_history: status.unowned_history,
                };
                true
            }
        };
        if !started {
            return;
        }
        let runner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-backup".into())
            .spawn(move || {
                let outcome = runner.run(request, who.as_ref());
                log::info!("backup job finished: {outcome:?}");
                // Nothing is said of an account that signed out meanwhile.
                let gone = who.is_some_and(|who| {
                    runner.gone(&who) || runner.account().as_ref() != Some(&who.uid)
                });
                runner.update(|s| {
                    *s = BackupStatus {
                        busy: false,
                        fraction: None,
                        step: None,
                        outcome: (!gone).then_some(outcome),
                        unowned_history: s.unowned_history,
                    };
                });
            });
        if let Err(e) = spawned {
            self.update(|s| {
                *s = BackupStatus {
                    outcome: Some(BackupOutcome::Failed(e.to_string())),
                    unowned_history: s.unowned_history,
                    ..BackupStatus::default()
                };
            });
        }
    }

    fn step(&self, step: &'static str, fraction: f32) {
        #[cfg(test)]
        if let Some(hook) = self
            .on_step
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            hook(step, fraction);
        }
        self.update(|s| {
            s.step = Some(step);
            s.fraction = Some(fraction);
        });
    }

    fn run(&self, request: BackupRequest, who: Option<&SignedIn>) -> BackupOutcome {
        let signed_out =
            || BackupOutcome::Failed(zalor_ui::i18n::t("err.not_signed_in").to_owned());
        match request {
            BackupRequest::ImportZalo { path, key } => match who {
                Some(who) => self.run_import(&path, &key, who),
                None => signed_out(),
            },
            BackupRequest::ClaimHistory => self.run_claim(),
            BackupRequest::DeleteUnownedHistory => self.run_delete_unowned(),
            BackupRequest::Export {
                path,
                password,
                history,
            } => match who {
                Some(who) => self
                    .run_export(&path, &password.0, history.then_some(HISTORY_BUDGET), who)
                    .unwrap_or_else(|e| BackupOutcome::Failed(e.to_string())),
                None => signed_out(),
            },
            BackupRequest::Restore { path, password } => self
                .run_restore(&path, &password.0, who)
                .unwrap_or_else(|e| BackupOutcome::Failed(e.to_string())),
        }
    }

    fn run_import(&self, path: &Path, key: &str, who: &SignedIn) -> BackupOutcome {
        let Some(data_dir) = &self.dirs.data else {
            return BackupOutcome::Failed(zalor_ui::i18n::t("err.no_data_dir").to_owned());
        };
        // The import is this account's, whoever is signed in when it ends.
        let uid = &who.uid;
        let Some(file) = account_history_path(data_dir, uid) else {
            return BackupOutcome::Failed(zalor_ui::i18n::t("err.bad_account").to_owned());
        };
        // The file itself is held in memory too.
        let limit = zalo_backup::memory_budget();
        if let Ok(size) = fs::metadata(path).map(|m| m.len())
            && size > limit
        {
            return BackupOutcome::TooLarge { size, limit };
        }
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) => return BackupOutcome::Failed(format!("{}: {e}", path.display())),
        };
        let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let mut history = match load_history(&file) {
            Ok(history) => history,
            Err(e) => return BackupOutcome::Failed(format!("{}: {e}", file.display())),
        };
        let (_, conversations, cut) =
            match import_zalo(&bytes, key, &mut history, |s, f| self.step(s, f)) {
                Ok(done) => done,
                Err(outcome) => return outcome,
            };
        self.step("backup.step_apply", 0.8);
        match self.write_for(who, || save_history(&file, &history)) {
            Some(Ok(())) => {}
            Some(Err(e)) => return BackupOutcome::Failed(format!("{}: {e}", file.display())),
            None => {
                return BackupOutcome::Failed(zalor_ui::i18n::t("err.not_signed_in").to_owned());
            }
        }
        if !self.gone(who) {
            self.show(uid, &history);
        }
        BackupOutcome::Imported {
            messages: history.message_count(),
            conversations,
            cut,
        }
    }

    /// The user says the history without an owner is the signed-in account's.
    fn run_claim(&self) -> BackupOutcome {
        let (Some(data_dir), Some(uid)) = (&self.dirs.data, self.account()) else {
            return BackupOutcome::Failed(zalor_ui::i18n::t("err.not_signed_in").to_owned());
        };
        let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = adopt_unowned(data_dir, &uid) {
            return BackupOutcome::Failed(e.to_string());
        }
        self.update(|s| s.unowned_history = false);
        let (history, _) = history_of(data_dir, &uid);
        self.show(&uid, &history);
        BackupOutcome::Imported {
            messages: history.message_count(),
            conversations: history.conversations.len(),
            cut: false,
        }
    }

    /// Deletes the history that no account can be told to own.
    fn run_delete_unowned(&self) -> BackupOutcome {
        let Some(data_dir) = &self.dirs.data else {
            return BackupOutcome::Failed(zalor_ui::i18n::t("err.no_data_dir").to_owned());
        };
        let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = delete_unowned_history(data_dir) {
            return BackupOutcome::Failed(e.to_string());
        }
        self.update(|s| s.unowned_history = false);
        BackupOutcome::Deleted
    }

    fn run_export(
        &self,
        path: &Path,
        password: &str,
        history: Option<usize>,
        who: &SignedIn,
    ) -> io::Result<BackupOutcome> {
        self.step("backup.step_export", 0.3);
        let uid = who.uid.clone();
        // The history is not deleted by hand while a copy of it is made.
        let _history = zalor_model::storage::use_history(&uid);
        // Not while a history file is being moved or written.
        let mut files = {
            let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            collect_files(&self.dirs, &uid)?
        };
        let mut cut = false;
        if let (Some(budget), Some(data_dir)) = (history, &self.dirs.data)
            && let Some(kept) = crate::cache::history::export(data_dir, &uid, budget)?
        {
            cut = kept.cut;
            files.push((format!("{MESSAGES_DIR}/{uid}.json"), kept.data));
        }
        let created = chrono::Utc::now().timestamp_millis();
        let mut archive = write_archive(&files, created)?;
        if !password.is_empty() {
            archive = zalor_backend::backup::archive::seal(&archive, password)
                .ok_or_else(|| io::Error::other("the archive could not be encrypted"))?;
        }
        self.step("backup.step_export", 0.8);
        // What was collected as the account signed out must not leave, and may be incomplete.
        if self.gone(who) {
            return Err(io::Error::other("signed out"));
        }
        // Written beside it first: the file the user chose is replaced in one step, which a
        // sign-out comes before or after.
        let mut part = path.as_os_str().to_owned();
        part.push(".zalor-part");
        let part = std::path::PathBuf::from(part);
        zalo_client::session::write_private_with(&part, &archive, true)
            .map_err(io::Error::other)?;
        self.step("backup.step_export", 0.9);
        let renamed = self.write_for(who, || fs::rename(&part, path));
        if !matches!(renamed, Some(Ok(()))) {
            let _ = fs::remove_file(&part);
            return Err(renamed
                .and_then(Result::err)
                .unwrap_or_else(|| io::Error::other("signed out")));
        }
        Ok(if cut {
            BackupOutcome::ExportedRecent
        } else {
            BackupOutcome::Exported
        })
    }

    /// Has the running app read the restored stickers again.
    fn reload_stickers(&self, uid: &str) {
        let mut core = self.model.lock();
        if core
            .state()
            .account()
            .is_some_and(|a| a.user_id.as_str() == uid)
        {
            core.dispatch(zalor_model::Command::MyStickers(
                zalor_model::my_stickers::MyStickersCommand::Load,
            ));
        }
    }

    /// The restored settings and preferences of `who`, unless it has signed out.
    fn restore_settings(
        &self,
        who: &SignedIn,
        settings: Option<crate::settings::Settings>,
        prefs: Option<zalor_ui::account_prefs::AccountPrefs>,
    ) -> Option<()> {
        let uid = who.uid.as_str();
        let restore = |s: &mut crate::settings::Settings| {
            if let Some(restored) = settings {
                *s = super::scope::restored_settings(s, restored, uid);
            }
            if let Some(prefs) = prefs {
                let mut all = s.app_prefs();
                let kept = all.all_accounts().remove(uid).unwrap_or_default();
                all.put_account(uid, super::scope::restored_prefs(kept, prefs));
                s.set_app_prefs(&all);
            }
        };
        self.write_for(who, || drop(self.settings.update(restore)))
    }

    /// Adds what the backup kept for writing to the running app; planned messages arrive
    /// switched off.
    fn merge_writing(&self, uid: &str, data: &[u8]) {
        let other = match zalor_model::writing::WritingData::from_file(data) {
            Ok(other) => other,
            Err(e) => {
                log::warn!(
                    "the restored writing file cannot be read: {}",
                    zalo_redact::scrub(&e.to_string())
                );
                return;
            }
        };
        let mut core = self.model.lock();
        if core
            .state()
            .account()
            .is_some_and(|a| a.user_id.as_str() == uid)
        {
            let merge = zalor_model::writing::WritingOp::Merge(Box::new(other));
            let now = zalor_model::Timestamp(chrono::Utc::now().timestamp_millis());
            let save = core.state_mut().writing_op(merge, now);
            core.dispatch_all(save);
        }
    }

    /// The chat cache and what is kept for writing go into the running app, if it is this
    /// account's: no restart needed.
    fn add_to_running_app(&self, uid: &str, files: &[(String, Vec<u8>)]) {
        for (name, data) in files {
            if name.starts_with("writing/") {
                self.merge_writing(uid, data);
            }
            if name.starts_with("chat-cache/") {
                let snapshot = match serde_json::from_slice::<zalor_model::Snapshot>(data) {
                    Ok(snapshot) => snapshot,
                    Err(e) => {
                        log::warn!(
                            "the restored chat cache cannot be read: {}",
                            zalo_redact::scrub(&e.to_string())
                        );
                        continue;
                    }
                };
                let mut core = self.model.lock();
                if core
                    .state()
                    .account()
                    .is_some_and(|a| a.user_id.as_str() == uid)
                {
                    let follow_ups = core
                        .state_mut()
                        .apply(ClientEvent::Restored(Box::new(snapshot)));
                    core.dispatch_all(follow_ups);
                }
            }
        }
    }

    fn run_restore(
        &self,
        path: &Path,
        password: &str,
        who: Option<&SignedIn>,
    ) -> io::Result<BackupOutcome> {
        self.step("backup.step_restore", 0.2);
        // An archive is held in memory: a larger file than any can be is not read.
        let size = fs::metadata(path)?.len();
        if size > MAX_ARCHIVE_FILE {
            return Ok(BackupOutcome::TooLarge {
                size,
                limit: MAX_ARCHIVE_FILE,
            });
        }
        let mut bytes = fs::read(path)?;
        if zalor_backend::backup::archive::is_sealed(&bytes) {
            let Some(open) = zalor_backend::backup::archive::open(&bytes, password) else {
                return Ok(BackupOutcome::WrongPassword);
            };
            bytes = open;
        }
        let files = match read_archive(&bytes) {
            Ok(files) => files,
            Err(ArchiveError::NotArchive) => return Ok(BackupOutcome::WrongKeyOrFile),
            Err(e) => return Ok(BackupOutcome::Failed(e.to_string())),
        };
        self.step("backup.step_restore", 0.5);
        // The restore is this account's, whoever is signed in when it ends.
        let Some(who) = who else {
            return Ok(BackupOutcome::Failed(
                zalor_ui::i18n::t("err.not_signed_in").to_owned(),
            ));
        };
        let uid = who.uid.clone();
        let signed_out = || io::Error::other("signed out");
        // Before anything of it is on the screen.
        if zalor_backend::backup::archive::had_app_lock(&files, &uid)
            && self.settings.get().app_lock.get(&uid).is_none()
        {
            zalor_ui::restored_lock::ask(&uid);
        }
        let mut scoped = super::scope::scope(files, &uid);
        forget_old_snoozes(&mut scoped.files);
        {
            // Not while a history without an owner is being moved.
            let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            // Imported messages are added to those here, never written over them. A file
            // here that cannot be read stops the restore before anything is written.
            if let Some(data_dir) = &self.dirs.data
                && let Some(path) = account_history_path(data_dir, &uid)
            {
                let own = format!("{HISTORY_DIR}/{uid}.json");
                for (_, data) in scoped.files.iter_mut().filter(|(name, _)| *name == own) {
                    let mut history = load_history(&path)?;
                    history.absorb(&serde_json::from_slice(data)?);
                    *data = serde_json::to_vec(&history)?;
                }
            }
            // The chat cache goes into the running app below, which saves it. Written here it
            // would pass for the newest cache at the next start.
            let signed_in = self.account().as_deref() == Some(uid.as_str());
            let files: Vec<(String, Vec<u8>)> = scoped
                .files
                .iter()
                // And what is kept for writing, which the app saves itself.
                .filter(|(name, _)| {
                    !(signed_in
                        && (name.starts_with("chat-cache/") || name.starts_with("writing/")))
                })
                .cloned()
                .collect();
            self.write_for(who, || write_files(&self.dirs, &files))
                .ok_or_else(signed_out)??;
            if let (Some(messages), Some(data_dir)) = (&scoped.messages, &self.dirs.data) {
                crate::cache::history::import(data_dir, &uid, who.session, messages)?;
                // The synced copy that came back may hold what was removed since.
                zalor_backend::real::scrub_restored(data_dir, &uid);
            }
            if let (Some(unowned), Some(data_dir)) = (&scoped.unowned_history, &self.dirs.data) {
                // Added to what already waits there, never written over it.
                let path = history_path(data_dir);
                let mut history = load_history(&path)?;
                history.absorb(unowned);
                self.write_for(who, || save_history(&path, &history))
                    .ok_or_else(signed_out)??;
            }
        }
        self.step("backup.step_restore", 0.8);
        self.add_to_running_app(&uid, &scoped.files);
        self.reload_stickers(&uid);
        self.restore_settings(who, scoped.settings, scoped.prefs)
            .ok_or_else(signed_out)?;
        // Restored imported history: read again, for the account it belongs to only.
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.follow_account();
        Ok(BackupOutcome::Restored(LeftOut {
            other_accounts: scoped.others.len(),
            history_aside: scoped.unowned_history.is_some(),
            account_settings: scoped.unowned_prefs,
        }))
    }
}

/// The snoozes of a backed-up chat cache that are over are not to ring once it is restored.
fn forget_old_snoozes(files: &mut [(String, Vec<u8>)]) {
    let now = zalor_model::Timestamp(chrono::Utc::now().timestamp_millis());
    for (name, data) in files {
        if name.starts_with("chat-cache/") {
            zalor_backend::backup::without_old_snoozes(data, now);
        }
    }
}
