//! The runner's loop, and ending a sign-in.

use crate::real::{
    Arc, ClientEvent, Command, ConnectionState, EventSink, HistoryStore, IDENTITY_FILE, LOGGED_OUT,
    Platform, RealtimeEvent, Runner, SyncIdentity, SyncPhase, SyncStatus, UnboundedReceiver,
    blocking, connection, download_index, draft_store, emit_to, list_store, mpsc, recent_store,
    search_index, sticker_store, t, todo_store, versions_store,
};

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
            live: None,
            receipts_task: None,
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
            ClientEvent::LoggedOut { .. } => crate::service::status("Signed out"),
            _ => {}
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
                }
            }
        }
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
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
        self.stop_sync();
        self.temp_key = None;
        if let Some(live) = self.live.take() {
            live.fence.close();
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
    }

    /// The server ended the session: stop the realtime client and the account's background
    /// tasks, and tell the UI to ask for a new login. The stored session stays until the user
    /// agrees ([`Self::log_in_again`]); the chats stay on screen.
    pub(in crate::real) fn session_expired(&mut self) {
        log::warn!("the session expired; asking the user to log in again");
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
        let p = self.platform.clone();
        let cleared = blocking(move || {
            // A session being saved must not come back after this.
            if let Some(fence) = fence {
                fence.wait();
            }
            p.clear_session()
        });
        if let Err(e) = cleared.await {
            self.emit(ClientEvent::Error {
                message: format!("Could not remove the stored session: {e}"),
            });
        }
        self.start_qr();
    }

    pub(in crate::real) async fn logout(&mut self) {
        let uid = self.live.as_ref().map(|l| l.uid.clone());
        let writers = self.live.as_ref().map(|l| {
            [
                l.list_writer.clone(),
                l.versions_writer.clone(),
                l.drafts.writer(),
            ]
        });
        let fence = self.live.as_ref().map(|l| l.fence.clone());
        if let Some(fence) = &fence {
            fence.mute();
        }
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        let p = self.platform.clone();
        let cleared = blocking(move || {
            // What is being written finishes first, then goes with the rest.
            if let Some(fence) = fence {
                fence.wait();
            }
            p.clear_queue_store();
            if let (Some(uid), Ok(root)) = (uid, p.sync_root()) {
                if let Err(e) = HistoryStore::open(HistoryStore::dir_in(&root, &uid)).clear() {
                    log::warn!("cannot remove the synced history: {e}");
                }
                // A background save still running must not bring the file back.
                for writer in writers.iter().flatten() {
                    writer.close();
                }
                list_store::remove(&root, &uid);
                search_index::remove(&root, &uid);
                sticker_store::remove(&root, &uid);
                download_index::remove(&root, &uid);
                versions_store::remove(&root, &uid);
                draft_store::remove(&root, &uid);
                recent_store::remove(&root, &uid);
                todo_store::remove(&root, &uid);
                if let Err(e) = SyncIdentity::remove(&root.join(IDENTITY_FILE)) {
                    log::warn!("cannot remove the sync key: {e}");
                }
            }
            p.clear_session()
        })
        .await;
        if let Err(e) = cleared {
            self.emit(ClientEvent::Error {
                message: format!("Could not remove the stored session: {e}"),
            });
        }
        self.connection = ConnectionState::Offline;
        self.emit(ClientEvent::LoggedOut {
            reason: Some(LOGGED_OUT.into()),
        });
    }
}

pub(in crate::real) async fn next_realtime(
    rx: &mut Option<UnboundedReceiver<RealtimeEvent>>,
) -> Option<RealtimeEvent> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}
