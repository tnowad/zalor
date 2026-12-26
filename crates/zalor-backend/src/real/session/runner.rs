//! The runner's loop, and ending a sign-in.

use crate::real::files::sign_out;
use crate::real::{
    Arc, ClientEvent, Command, ConnectionState, EventReceiver, EventSink, LOGGED_OUT, Platform,
    RealtimeEvent, Runner, SyncPhase, SyncStatus, UnboundedReceiver, blocking, connection, emit_to,
    mpsc, t,
};
use std::time::Duration;
use zalor_model::VanishCommand;

impl<P: Platform> Runner<P> {
    pub(in crate::real) fn new(platform: Arc<P>, events: EventSink) -> Self {
        let (logged_in_tx, logged_in_rx) = mpsc::unbounded_channel();
        let (expired_tx, expired_rx) = mpsc::unbounded_channel();
        Self {
            platform,
            events,
            logged_in_tx,
            logged_in_rx,
            expired_tx,
            expired_rx,
            session_gen: 0,
            account: None,
            profile: None,
            has_others: false,
            gate: None,
            stale: false,
            ended: Vec::new(),
            live: None,
            receipts_task: None,
            outbox_task: None,
            list_calls: Vec::new(),
            store_task: None,
            login_task: None,
            password_login: None,
            realtime: None,
            realtime_events: None,
            connection: ConnectionState::Offline,
            link: None,
            sync_controls: None,
            sync_cancel: None,
            sync_task: None,
            temp_key: None,
            calls: None,
            call_task: None,
            video: zalor_model::VideoFeed::new(),
        }
    }

    pub(in crate::real) fn emit(&self, event: ClientEvent) {
        // `systemctl status` shows the connection (`crate::service`).
        match &event {
            ClientEvent::Connection(state) => {
                crate::service::status(crate::service::connection_text(*state));
            }
            ClientEvent::SessionExpired => {
                crate::service::status("Signed out: the session expired");
            }
            ClientEvent::LoggedOut { .. } | ClientEvent::SessionUnavailable { .. } => {
                crate::service::status("Signed out");
            }
            _ => {}
        }
        if let Some(live) = &self.live
            && !live
                .outbox
                .observe(&event, &live.events, &live.fence, &live.attachments)
        {
            return;
        }
        emit_to(&self.events, event);
    }

    pub(in crate::real) async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        self.startup().await;
        let mut resume = connection::resume_timer();
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    None | Some(Command::Shutdown) => break,
                    Some(command) => self.command(command).await,
                },
                Some(done) = self.logged_in_rx.recv() => {
                    self.login_task = None;
                    self.sign_in(*done.session, done.device, false).await;
                }
                Some(generation) = self.expired_rx.recv() => {
                    if generation == self.session_gen && self.live.is_some() {
                        self.session_expired();
                    }
                }
                event = next_realtime(&mut self.realtime_events) => match event {
                    Some(event) => self.realtime_event(event),
                    None => self.realtime_events = None,
                },
                _ = resume.tick() => {
                    // Also the systemd watchdog's proof that this loop runs (`crate::service`).
                    crate::service::beat();
                    self.check_resume();
                    self.check_signed_out_elsewhere().await;
                }
            }
        }
        // What was just asked (a "mark as read" held until now) gets to leave.
        finish(std::mem::take(&mut self.list_calls), QUIT_GRACE).await;
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        // The call task hangs up once `end_session` closed its input; returning now would drop
        // the runtime with the signal unsent, and the other side would go on ringing.
        finish(self.call_task.take().into_iter().collect(), QUIT_GRACE).await;
    }

    /// Stops the realtime client and the account's background tasks.
    pub(in crate::real) fn end_session(&mut self) {
        self.calls = None;
        if let Some(handle) = self.realtime.take() {
            handle.shutdown();
        }
        self.realtime_events = None;
        self.link = None;
        if let Some(task) = self.receipts_task.take() {
            task.abort();
        }
        if let Some(task) = self.store_task.take() {
            task.abort();
        }
        if let Some(task) = self.outbox_task.take() {
            task.abort();
        }
        self.stop_sync();
        self.temp_key = None;
        if let Some(live) = self.live.take() {
            live.fence.close();
            // Sign-out waits for what this sign-in is still writing, also after it has ended.
            let writers = [
                live.list_writer.clone(),
                live.versions_writer.clone(),
                live.drafts.writer(),
                live.outbox.writer(),
                live.writing_writer.clone(),
            ];
            self.ended
                .push((live.uid.clone(), live.fence.clone(), writers));
        }
    }

    /// Ends a running sync (its task is aborted; the phone side times out).
    pub(in crate::real) fn stop_sync(&mut self) {
        self.sync_controls = None;
        self.sync_cancel = None;
        if let Some(task) = self.sync_task.take()
            && !task.is_finished()
        {
            task.abort();
            self.emit(ClientEvent::SyncProgress(SyncStatus {
                phase: SyncPhase::Failed,
                text: t("sync.stopped").into(),
            }));
        }
    }

    pub(in crate::real) fn set_connection(&mut self, state: ConnectionState) {
        if self.connection != state {
            self.connection = state;
            self.emit(ClientEvent::Connection(state));
        }
        self.tell_outbox();
    }

    /// The queue sends only while the connection is up.
    pub(in crate::real) fn tell_outbox(&self) {
        if let Some(live) = &self.live {
            let online = self.connection == ConnectionState::Online;
            if live.outbox.set_online(online, &live.events, &live.fence) {
                if !online {
                    live.vanish.forget();
                } else if live.vanish.was_forgotten() {
                    // As the PC does after a reconnect.
                    crate::real::vanish::command(live.clone(), VanishCommand::Load);
                }
            }
        }
    }

    /// The server ended the session: stop the realtime client and the account's background
    /// tasks, and tell the UI to ask for a new login. The stored session stays until the user
    /// agrees ([`Self::log_in_again`]); the chats stay on screen.
    pub(in crate::real) fn session_expired(&mut self) {
        log::warn!("the session expired; asking the user to log in again");
        if let Some(live) = &self.live {
            live.fence.expire();
        }
        self.end_session();
        self.connection = ConnectionState::Offline;
        self.emit(ClientEvent::SessionExpired);
    }

    /// [`Command::LogInAgain`]: forget the stored session (not the chat cache, queue cursors or
    /// synced history, which belong to the account and are kept until another one signs in) and
    /// start the QR login.
    pub(in crate::real) async fn log_in_again(&mut self) {
        let fence = self.live.as_ref().map(|l| l.fence.clone());
        self.end_session();
        // With several accounts, this one stays on the list to come back to.
        self.park_if_several().await;
        let p = self.platform.clone();
        let account = self.account.clone();
        let cleared = blocking(move || {
            // A session being saved must not come back after this.
            if let Some(fence) = fence {
                fence.wait();
            }
            clear_login(&*p, account.as_deref())
        });
        if let Err(e) = cleared.await {
            self.emit(ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.session_remove", &[("e", &e.clone())]),
            });
        }
        self.announce_accounts().await;
        self.start_qr();
    }

    /// [`Command::DeleteImportedHistory`].
    pub(in crate::real) async fn delete_imported_history(&mut self) {
        let live = self.live.as_ref().map(|l| l.uid.clone());
        let Some(uid) = self.account.clone().or(live) else {
            return;
        };
        let p = self.platform.clone();
        let removed = tokio::task::spawn_blocking(move || sign_out::delete_imported(&*p, &uid));
        if let Err(e) = removed.await {
            log::warn!("removing the imported messages failed: {e}");
        }
    }

    /// [`Command::Logout`], also when the session has expired: removes what the account left on
    /// this computer ([`sign_out`] has the list).
    pub(in crate::real) async fn logout(&mut self) {
        self.sign_out(true).await;
    }

    /// Another process (`zalor logout`) signed the account out: it left the note that its files
    /// are to be removed. The same as a sign-out here, except that the stored session is left:
    /// it was removed there, and one that is stored now is from a later login.
    pub(in crate::real) async fn check_signed_out_elsewhere(&mut self) {
        let Some(uid) = self.account.clone() else {
            return;
        };
        let p = self.platform.clone();
        let noted = tokio::task::spawn_blocking(move || sign_out::noted(&*p, &uid)).await;
        if noted.is_ok_and(|noted| noted) {
            log::info!("signed out by another process");
            self.sign_out(false).await;
        }
    }

    async fn sign_out(&mut self, clear_session: bool) {
        let uid = self
            .account
            .take()
            .or_else(|| self.live.as_ref().map(|l| l.uid.clone()));
        let live = self.live.as_ref().map(|l| &l.fence);
        // Another account's earlier sign-in is not signed out: it says nothing more, but its
        // copies and its queue go on.
        let gone = |owner: &str| gone_owner(uid.as_deref(), owner);
        if let Some(fence) = live {
            fence.mute();
        }
        for (owner, fence, _) in &self.ended {
            if gone(owner) {
                fence.mute();
            } else {
                fence.silence();
            }
        }
        // Session items still being handled may write the key store after the files are
        // removed: without the plaintexts.
        if let Some(live) = &self.live {
            live.e2ee.drop_plaintexts();
            live.attachments.stop_all();
        }
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        // A login that finished just now must not sign in after this.
        while self.logged_in_rx.try_recv().is_ok() {}
        self.profile = None;
        let (ended, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.ended)
            .into_iter()
            .partition(|(owner, ..)| gone_owner(uid.as_deref(), owner));
        let theirs: Vec<_> = others.iter().map(|e| e.1.clone()).collect();
        self.ended = others;
        // The copies stop now that the fences are muted; their folders are removed below.
        for (_, fence, _) in &ended {
            fence.copied().await;
        }
        let p = self.platform.clone();
        let account = uid.clone();
        let forgotten = blocking(move || {
            // What is being written finishes first, then goes with the rest; a background save
            // still to run must not bring a file back.
            for (_, fence, writers) in &ended {
                fence.wait();
                for writer in writers {
                    writer.close();
                }
            }
            for fence in &theirs {
                fence.wait();
            }
            // Noted first: should the app end while the files are being removed, the next
            // start finishes.
            if let Some(uid) = &account {
                sign_out::owe(&*p, uid);
                // Its copy among the remembered accounts, if there is one.
                p.unpark_session(uid);
            }
            if clear_session {
                clear_login(&*p, account.as_deref())
            } else {
                Ok(())
            }
        })
        .await;
        if let Err(e) = forgotten {
            self.emit(ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.session_remove", &[("e", &e.clone())]),
            });
        }
        self.connection = ConnectionState::Offline;
        // Before the files: the window shows signed out while large folders are removed.
        // Whatever is asked for meanwhile waits in the queue until they are gone.
        self.emit(ClientEvent::LoggedOut {
            reason: Some(LOGGED_OUT.into()),
        });
        self.announce_accounts().await;
        let p = self.platform.clone();
        let removed = tokio::task::spawn_blocking(move || sign_out::run(&*p, uid.as_deref()));
        if let Err(e) = removed.await {
            log::warn!("removing the account's files failed: {e}");
        }
    }
}

/// Whether a sign-in of `owner` ends with the sign-out of `uid` (of everything when unknown).
fn gone_owner(uid: Option<&str>, owner: &str) -> bool {
    uid.is_none_or(|uid| uid == owner)
}

/// Forgets the stored login of the account that is ending. Another process (`zalor login
/// --add`) may have made another account the stored one meanwhile: that one stays.
fn clear_login<P: Platform>(platform: &P, account: Option<&str>) -> zalo_client::Result<()> {
    if let Some(uid) = account
        && let Ok(Some(stored)) = platform.load_session()
        && stored.uid != uid
    {
        return platform.forget_session(uid);
    }
    platform.clear_session()
}

pub(in crate::real) async fn next_realtime(
    rx: &mut Option<EventReceiver>,
) -> Option<RealtimeEvent> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// How long quitting waits for what is being sent; the app itself waits a little longer.
const QUIT_GRACE: Duration = Duration::from_millis(1500);

/// Waits for `calls`, together no longer than `limit`.
async fn finish(calls: Vec<tokio::task::JoinHandle<()>>, limit: Duration) {
    let all = async {
        for call in calls {
            let _ = call.await;
        }
    };
    if tokio::time::timeout(limit, all).await.is_err() {
        log::warn!("quitting before every change was sent");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[tokio::test]
    async fn quitting_waits_for_a_call_on_its_way_but_not_for_one_that_hangs() {
        let sent = Arc::new(AtomicBool::new(false));
        let done = sent.clone();
        let call = tokio::spawn(async move {
            tokio::task::yield_now().await;
            done.store(true, Ordering::SeqCst);
        });
        finish(vec![call], Duration::from_secs(60)).await;
        assert!(sent.load(Ordering::SeqCst));
        let hangs = tokio::spawn(std::future::pending());
        finish(vec![hangs], Duration::ZERO).await;
    }
}
