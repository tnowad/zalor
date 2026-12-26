//! Signing in, and what starts with it.

use crate::real::files::sign_out;
use crate::real::{
    ApiClient, Arc, ClientEvent, CookieJar, DeviceId, GetMe, Live, Mutex, Names, Platform, Runner,
    Session, SessionCodec, SyncPhase, SyncStatus, ThreadKind, UnboundedSender, VecDeque, attach,
    blocking, call, call_note_store, composer, config_from_session, connection, draft_store, e2ee,
    emoji, files, group_cache, group_cards, group_tools, list_store, maintenance, map, mpsc,
    my_profile, outbox, password_login, phone_sync, phrases, qr_flow, receipts_loop, recent_store,
    t, tf, todo, vanish, versions_live, voice_text, watch, writing_store,
};
use zalo_client::Transport;
use zalo_client::at_rest::NoKey;
use zalo_client::at_rest::account as data_key;
use zalor_model::AtRest;

/// Takes in what was out of reach at sign-in once a late key is there: the queue, the chosen
/// times and the drafts.
fn recover_late<T: Transport + Send + Sync + 'static>(fetch: KeyFetch, live: &Arc<Live<T>>) {
    let live = Arc::downgrade(live);
    drop(tokio::spawn(async move {
        if !matches!(fetch.await, Ok(Ok(()))) {
            return;
        }
        let Some(live) = live.upgrade() else {
            return;
        };
        // What was written meanwhile changes over at the next start.
        live.emit(ClientEvent::AtRest(AtRest::ChangingOver));
        let found = tokio::task::spawn_blocking({
            let live = live.clone();
            move || {
                live.outbox.recover(&live.events, &live.fence);
                live.vanish.recover();
                live.sync_root
                    .as_deref()
                    .map_or_else(Vec::new, |root| live.drafts.recover(root, &live.uid))
            }
        })
        .await
        .unwrap_or_default();
        live.drafts_recovered(found);
    }));
}

/// How long a sign-in waits for the secret store.
const KEY_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// A key fetch that outlasted the sign-in's wait.
type KeyFetch = tokio::task::JoinHandle<Result<(), NoKey>>;

impl<P: Platform> Runner<P> {
    pub(in crate::real) async fn startup(&mut self) {
        emoji::spawn_load(&*self.platform, &self.events);
        // Copies an earlier run left behind (a player still had one open, or it was killed).
        let p = self.platform.clone();
        let _ = tokio::task::spawn_blocking(move || sign_out::remove_temporary(&*p)).await;
        let p = self.platform.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let (Some(keyring), Ok(root)) = (p.e2ee_keyring(), p.sync_root()) {
                e2ee::seal_stores(&root, keyring.as_ref());
            }
        })
        .await;
        let p = self.platform.clone();
        let stored = blocking(move || p.load_session()).await;
        if let Ok(session) = &stored {
            let p = self.platform.clone();
            let keep = session.as_ref().map(|s| s.uid.clone());
            let _ =
                tokio::task::spawn_blocking(move || sign_out::retry(&*p, keep.as_deref())).await;
        }
        match stored {
            Ok(Some(session)) => {
                let (p, s) = (self.platform.clone(), session.clone());
                let device = tokio::task::spawn_blocking(move || p.session_device(&s))
                    .await
                    .unwrap_or_else(|_| DeviceId::for_session(None, &session));
                self.sign_in(session, device, true).await;
                self.announce_accounts().await;
            }
            Ok(None) => {
                self.emit(ClientEvent::SessionUnavailable { reason: None });
                self.announce_accounts().await;
                self.start_qr();
            }
            Err(e) => {
                log::warn!("cannot read the stored session: {e}");
                self.emit(ClientEvent::SessionUnavailable {
                    reason: Some(t(phrases::SESSION_UNREADABLE).into()),
                });
                self.announce_accounts().await;
                self.start_qr();
            }
        }
    }

    pub(in crate::real) fn password(&mut self, command: zalor_model::PasswordCommand) {
        if self
            .password_login
            .as_ref()
            .is_none_or(UnboundedSender::is_closed)
        {
            if let Some(task) = self.login_task.take() {
                task.abort();
            }
            let (tx, rx) = mpsc::unbounded_channel();
            self.password_login = Some(tx);
            self.login_task = Some(tokio::spawn(password_login::flow(
                self.platform.clone(),
                self.events.clone(),
                rx,
                self.logged_in_tx.clone(),
            )));
        }
        if let Some(tx) = &self.password_login {
            let _ = tx.send(command);
        }
    }

    pub(in crate::real) fn start_qr(&mut self) {
        self.password_login = None;
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        self.login_task = Some(tokio::spawn(qr_flow(
            self.platform.clone(),
            self.events.clone(),
            self.logged_in_tx.clone(),
            // Set while the account is known: not after a sign-out.
            self.account.clone(),
        )));
    }

    /// A stored session (`restored`) could not be used: show `shown` and fall back to the QR
    /// login, deleting nothing. A fresh login that cannot be used fails the QR screen.
    pub(in crate::real) fn sign_in_failed(&mut self, restored: bool, why: String, shown: String) {
        self.set_connection(zalor_model::ConnectionState::Offline);
        if restored {
            log::warn!("the stored session cannot be used: {why}");
            self.emit(ClientEvent::SessionUnavailable {
                reason: Some(shown),
            });
            self.start_qr();
        } else {
            self.emit(ClientEvent::LoginFailed { reason: why });
        }
    }

    #[allow(clippy::too_many_lines)] // one flow, step by step
    pub(in crate::real) async fn sign_in(
        &mut self,
        session: Session,
        device: DeviceId,
        restored: bool,
    ) {
        self.end_session();
        // Another account than before: what still runs of the earlier sign-ins says and
        // sends nothing into this one.
        if self.account.as_ref().is_some_and(|a| *a != session.uid) {
            for (_, fence, _) in &self.ended {
                fence.silence();
            }
        }
        // This account's queue is read below: not while an earlier sign-in of it still copies
        // a file into it.
        for (uid, fence, _) in &self.ended {
            if *uid == session.uid {
                fence.copied().await;
            }
        }
        // Said first: what follows waits on the disk and the network, and the cached chats
        // are on screen meanwhile.
        self.set_connection(zalor_model::ConnectionState::Connecting);
        self.account = Some(session.uid.clone());
        // Signed in again: a removal still owed to an earlier sign-out is off. First: a note
        // that appears from here on is a sign-out of this sign-in.
        let p = self.platform.clone();
        let uid = session.uid.clone();
        let kept = tokio::task::spawn_blocking(move || sign_out::keep(&*p, &uid)).await;
        // The sign-in holds anyway: the note is told apart from a later one.
        let note_stays = kept.is_ok_and(|removed| !removed);
        // Kept past sign-out: what an earlier version stored for every account together is
        // given to one only if it was the only one ever here.
        if let Ok(root) = self.platform.sync_root()
            && let Err(e) = zalo_client::accounts::remember_accounts(&root, [session.uid.as_str()])
        {
            log::warn!("cannot note the account: {e}");
        }
        let jar = CookieJar::from_cookies(session.cookies.iter().cloned());
        let transport = match self.platform.transport(&device.user_agent, jar) {
            Ok(t) => t,
            Err(e) => {
                return self.sign_in_failed(
                    restored,
                    zalor_ui::i18n::tf("err.http_client", &[("e", &e.clone())]),
                    t(phrases::SESSION_UNREADABLE).into(),
                );
            }
        };
        let codec = match SessionCodec::from_session(&session) {
            Ok(c) => c,
            Err(e) => {
                return self.sign_in_failed(
                    restored,
                    zalor_ui::i18n::tf("err.session_key", &[("e", &e.to_string())]),
                    t(phrases::SESSION_UNREADABLE).into(),
                );
            }
        };
        let fence = files::Fence::default();
        let gate = fence.clone();
        self.session_gen += 1;
        let (expired_tx, generation) = (self.expired_tx.clone(), self.session_gen);
        let api = ApiClient::new(transport, device.client_info(), session.hosts.clone())
            .with_end_check(move || gate.is_quiet())
            .with_session_expired_hook(move || {
                let _ = expired_tx.send(generation);
            });
        let me = match api.call_api(&GetMe::default(), &codec).await {
            Ok(me) => Some(me),
            // The server refused the stored session. A fresh login's session cannot be
            // expired; if it is, the login fails like any other.
            Err(e) if restored && e.is_session_expired() => {
                log::warn!("the stored session has expired: {e}");
                return self.session_expired();
            }
            Err(e) if restored && e.api_code().is_some() => {
                let shown = tf(phrases::SESSION_REJECTED, &[("error", &e.to_string())]);
                return self.sign_in_failed(
                    restored,
                    format!("The stored session was rejected ({e})"),
                    shown,
                );
            }
            Err(e) => {
                log::warn!("me-v2 failed, signing in with the uid only: {e}");
                None
            }
        };
        let account = map::account(&session.uid, me.as_ref());
        self.remember_sign_in(&account).await;
        // Its own sink: what this sign-in reports after another account took over is dropped.
        let (events, gate) = self.events.gated();
        self.gate = Some(gate);
        let p = self.platform.clone();
        let uid = session.uid.clone();
        // Signed in again: a removal still owed to an earlier sign-out is off.
        let _ = tokio::task::spawn_blocking(move || sign_out::keep(&*p, &uid)).await;
        let (receipts, receipts_rx) = mpsc::unbounded_channel();
        let p = self.platform.clone();
        let sync_root = match blocking(move || p.sync_root()).await {
            Ok(root) => Some(root),
            Err(e) => {
                log::warn!("no data directory for synced history: {e}");
                None
            }
        };
        // Before anything stored of the account is read.
        let late_key = match sync_root.clone() {
            Some(root) => self.open_data_key(root, &session.uid).await,
            None => None,
        };
        let keyring = self.platform.e2ee_keyring();
        let uid = session.uid.clone();
        let root = sync_root.clone();
        // The keyring and the store file block.
        let e2ee = tokio::task::spawn_blocking(move || {
            e2ee::E2ee::open(root.as_deref(), &uid, keyring.as_deref())
        })
        .await
        .unwrap_or_else(|_| e2ee::E2ee::open(None, &session.uid, None));
        let list_cache = match sync_root.clone() {
            Some(root) => {
                let uid = session.uid.clone();
                tokio::task::spawn_blocking(move || list_store::load(&root, &uid))
                    .await
                    .unwrap_or_else(|_| zalo_client::list_cache::ListCache::new())
            }
            None => zalo_client::list_cache::ListCache::new(),
        };
        let (versions, server_versions) = versions_live::open(sync_root.clone(), &session).await;
        let drafts = match sync_root.clone() {
            Some(root) => {
                let uid = session.uid.clone();
                tokio::task::spawn_blocking(move || draft_store::load_and_seal(&root, &uid))
                    .await
                    .unwrap_or_default()
            }
            None => draft_store::Loaded::default(),
        };
        let limits = self.platform.outbox_limits();
        let limits_ttl = limits.ttl;
        let queue = {
            let (root, uid) = (sync_root.clone(), session.uid.clone());
            let check_at = tokio::time::Instant::now() + limits.check_after;
            // What an earlier sign-in of this account is still sending writes the stored queue
            // no more: its copy of it is older than what this one is about to read and change.
            // Another account's earlier sign-in goes on saving its own.
            let earlier: Vec<_> = self
                .ended
                .iter()
                .filter(|(owner, ..)| *owner == session.uid)
                .map(|(.., w)| w[3].clone())
                .collect();
            tokio::task::spawn_blocking(move || {
                earlier
                    .iter()
                    .for_each(crate::real::stores::list_store::Writer::close);
                outbox::Outbox::open(root, &uid, limits, check_at)
            })
            .await
        };
        let queue = queue.unwrap_or_else(|_| {
            let limits = self.platform.outbox_limits();
            outbox::Outbox::open(None, &session.uid, limits, tokio::time::Instant::now())
        });
        let (chosen, keep) = queue.choices();
        let ttls = vanish::Ttls::new(limits_ttl, chosen, keep, &session.uid, fence.clone());
        let live = Arc::new(Live {
            outbox: Arc::new(queue),
            history_searches: std::sync::atomic::AtomicU64::default(),
            name_queue: crate::real::chat::name_queue::NameQueue::default(),
            global_searches: std::sync::atomic::AtomicU64::default(),
            hidden_retry: std::sync::Mutex::default(),
            uid: session.uid.clone(),
            imei: device.imei.clone(),
            device_name: if device.computer_name.is_empty() {
                "zalor".to_owned()
            } else {
                device.computer_name.clone()
            },
            sync_root,
            passing: self.platform.open_dir(),
            send2me_id: session.send2me_id.clone(),
            task_setting: Mutex::new(session.task_setting.clone()),
            api,
            codec,
            events,
            names: Mutex::new(Names::new()),
            phone_found: Mutex::default(),
            list_cache: Mutex::new(list_cache),
            versions: Mutex::new(versions),
            versions_writer: list_store::Writer::default(),
            drafts: draft_store::Store::with(drafts),
            writing_writer: list_store::Writer::default(),
            server_versions,
            list_writer: list_store::Writer::default(),
            group_timer: group_cache::Timer::default(),
            recent: Mutex::new(VecDeque::new()),
            voice_text: voice_text::Requests::default(),
            redirects: Mutex::default(),
            receipts,
            seen_sent: Mutex::default(),
            known: Mutex::default(),
            social: Mutex::default(),
            pin_fetch: tokio::sync::Mutex::default(),
            in_flight: files::InFlight::default(),
            fence,
            attachments: attach::Attachments::new(self.platform.upload_chunk()),
            tools: group_tools::Tools::default(),
            e2ee: Arc::new(e2ee),
            vanish: ttls,
            call_task: group_cards::CallTask::default(),
        });
        group_tools::spawn_timer(&live);
        vanish::start(&live);
        crate::real::chat_list::index_later(&live);
        live.names()
            .insert_user(&session.uid, &account.display_name);
        self.receipts_task = Some(tokio::spawn(receipts_loop(live.clone(), receipts_rx)));
        self.start_calls(&live);
        self.outbox_task = Some(outbox::start(&live));
        let keyring = self.platform.e2ee_keyring();
        self.store_task = Some(tokio::spawn(e2ee::watch(live.clone(), keyring)));
        self.live = Some(live);
        self.emit(ClientEvent::LoggedIn(account));
        if note_stays {
            self.emit(ClientEvent::Error {
                message: t("err.signed_out_note").to_owned(),
            });
        }
        self.announce_accounts().await;
        // Before any chat data: no chat is shown until the hidden ones are known.
        self.emit(ClientEvent::List(zalor_model::ListEvent::HiddenPending));
        self.emit(ClientEvent::UrgencyConfig(composer::urgency_config(
            session.important_msg_config.as_ref(),
        )));
        if let Some(live) = &self.live {
            // Held sends have their way out in the notice, also while offline.
            e2ee::trust::announce_notices(live);
            self.emit(ClientEvent::DraftsLoaded(live.drafts.list()));
            if let Some(fetch) = late_key {
                recover_late(fetch, live);
            }
            live.outbox.show(&live.events, &live.fence);
            // Only the process that has the account's queue plans and sends: never twice.
            if live.sync_root.is_none() || live.outbox.owns_account() {
                let data = match live.sync_root.clone() {
                    Some(root) => {
                        let uid = live.uid.clone();
                        tokio::task::spawn_blocking(move || writing_store::load(&root, &uid))
                            .await
                            .unwrap_or_default()
                    }
                    None => zalor_model::writing::WritingData::default(),
                };
                self.emit(ClientEvent::WritingLoaded(Box::new(data)));
            }
            if let Some(root) = live.sync_root.clone() {
                let uid = live.uid.clone();
                let stored = tokio::task::spawn_blocking(move || recent_store::load(&root, &uid))
                    .await
                    .unwrap_or_default();
                self.emit(ClientEvent::RecentSearchesLoaded(stored));
                let root = live.sync_root.clone().unwrap_or_default();
                let uid = live.uid.clone();
                let words =
                    tokio::task::spawn_blocking(move || recent_store::load_words(&root, &uid))
                        .await
                        .unwrap_or_default();
                self.emit(ClientEvent::SearchWordsLoaded(words));
                let root = live.sync_root.clone().unwrap_or_default();
                let uid = live.uid.clone();
                let notes = tokio::task::spawn_blocking(move || call_note_store::load(&root, &uid))
                    .await
                    .unwrap_or_default();
                self.emit(ClientEvent::CallUpdate(
                    zalor_model::CallUpdate::NotesLoaded(notes),
                ));
            }
        }
        if let Some(me) = &me {
            self.emit(ClientEvent::MyProfile(zalor_model::MyProfileEvent::Loaded(
                my_profile::loaded(me),
            )));
        }
        if let Some(live) = &self.live {
            todo::start(live, self.platform.clone(), &session, device.server_hints);
            if let Some(l) = session.pin_limits {
                live.emit(ClientEvent::List(zalor_model::ListEvent::PinLimits(
                    zalor_model::list_actions::PinLimits {
                        focused: l.focused,
                        other: l.other,
                    },
                )));
            }
        }
        if let Some(root) = self.live.as_ref().and_then(|l| l.sync_root.clone()) {
            drop(tokio::task::spawn_blocking(move || {
                files::sweep_partial(&root);
                files::sweep_staging(&root);
            }));
        }
        if let Some(live) = &self.live {
            maintenance::start(live, device.server_hints);
        }
        self.connect_realtime(&session, &device);
    }

    /// The key of what is kept encrypted on this device. A secret store that does not answer
    /// does not hold up the sign-in: the fetch still under way is returned.
    async fn open_data_key(&self, root: std::path::PathBuf, uid: &str) -> Option<KeyFetch> {
        let keyring = self.platform.e2ee_keyring();
        let uid = uid.to_owned();
        let mut fetch =
            tokio::task::spawn_blocking(move || data_key::open(&root, &uid, keyring.as_deref()));
        let waited = tokio::time::timeout(KEY_WAIT, &mut fetch).await;
        let late = waited.is_err();
        let at_rest = match waited {
            Ok(Ok(Ok(()))) => AtRest::ChangingOver,
            Ok(Ok(Err(NoKey::Off))) => AtRest::Off,
            Ok(Ok(Err(NoKey::NoStore))) => {
                log::info!("no secret store: the message history is not encrypted");
                AtRest::NoStore
            }
            Ok(Ok(Err(NoKey::Locked)) | Err(_)) | Err(_) => AtRest::Locked,
        };
        self.emit(ClientEvent::AtRest(at_rest));
        if at_rest == AtRest::Locked {
            self.emit(ClientEvent::Error {
                message: t("err.history_locked").into(),
            });
        }
        // Awaited again only when the wait ran out.
        late.then_some(fetch)
    }

    pub(in crate::real) fn connect_realtime(&mut self, session: &Session, device: &DeviceId) {
        let mut cfg = match config_from_session(session, device, None) {
            Ok(cfg) => cfg,
            Err(e) => {
                self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::tf("err.realtime", &[("e", &e.to_string())]),
                });
                return;
            }
        };
        cfg.queue_store = self.platform.queue_store(&session.uid);
        if let Some(live) = &self.live {
            // The client stops in its own time: it must not save a cursor after sign-out.
            cfg.queue_store = Arc::new(connection::FencedQueueStore {
                store: cfg.queue_store,
                fence: live.fence.clone(),
            });
            cfg.session_check = Some(Arc::new(connection::LiveCheck {
                live: Arc::downgrade(live),
            }));
        }
        self.platform.tune_realtime(&mut cfg);
        self.start_realtime(cfg);
    }

    /// Starts the account's call task. It ends (hanging up a running call) when its input
    /// channel closes in [`Self::end_session`].
    pub(in crate::real) fn start_calls(&mut self, live: &Arc<Live<P::Transport>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let audio = call::CpalIo;
        // The scripted client must not depend on the sound devices of the machine it is tested
        // on: with `call-audio` and none there, every call is refused.
        #[cfg(test)]
        let audio = crate::real::tests::TestAudio::instead_of(audio);
        let driver = call::CallDriver::new(
            live.imei.clone(),
            live.events.clone(),
            |id| map::conv_id(ThreadKind::User, id),
            audio,
        )
        .with_video(self.video.clone(), crate::video::SystemCamera);
        let signals = Arc::new(call::LiveSignals { live: live.clone() });
        self.call_task = Some(tokio::spawn(driver.run(signals, rx)));
        let _ = live.call_task.set(tx.downgrade());
        self.calls = Some(tx);
    }

    /// Hands `input` to the call task. Returns `false` when there is none.
    pub(in crate::real) fn call_input(&self, input: call::CallInput) -> bool {
        self.calls.as_ref().is_some_and(|tx| tx.send(input).is_ok())
    }

    pub(in crate::real) fn start_sync(&mut self) {
        if self.sync_task.as_ref().is_some_and(|t| !t.is_finished()) {
            log::info!("a sync is already running");
            return;
        }
        let (Some(live), Some(realtime)) = (self.live.clone(), self.realtime.clone()) else {
            self.emit(ClientEvent::SyncProgress(SyncStatus {
                phase: SyncPhase::Failed,
                text: t("sync.offline").into(),
            }));
            return;
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.sync_controls = Some(tx);
        self.sync_cancel = Some(cancel_tx);
        log::info!(
            "sync from phone: starting (one-time key from login: {})",
            self.temp_key.is_some()
        );
        self.sync_task = Some(tokio::spawn(phone_sync(
            live,
            realtime,
            rx,
            cancel_rx,
            self.temp_key.take(),
        )));
    }
}
