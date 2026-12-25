//! "Move to another device": what one device holds goes to another of the same account over the
//! local network, without a server (docs/move.md).
//!
//! The sending side shows a code ([`code`]) and listens while the page is open ([`send`]); the
//! other side connects ([`receive`]). Both speak Noise `NNpsk0` ([`channel`]), so only who holds
//! the code gets through, and both show a number from the handshake that the user compares before
//! anything is sent. What crosses is an allowlist ([`payload`]), merged into what is there
//! ([`merge`]) only once all of it has arrived.

mod channel;
mod code;
mod file;
mod merge;
mod payload;
mod receive;
mod send;
mod wire;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use zalor_model::Command;
use zalor_ui::move_api::{Failure, Mover, Parts, SendOptions, Session, Stage};
use zalor_ui::{Password, SharedModel, Waker};

/// The directory of what has arrived and is not merged yet, in the data directory.
pub const DIR: &str = "move-in";
pub use file::OUT_DIR;
/// What an interrupted move left is removed once it is this old.
const KEPT_FOR: Duration = Duration::from_hours(24);
const SWEEP_EVERY: Duration = Duration::from_mins(15);
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// How long one side waits for the other. Tests make them short.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The code is good this long.
    pub pairing: Duration,
    /// The user's yes or no.
    pub confirm: Duration,
    /// Without a word from the other device, a move under way ends.
    pub idle: Duration,
    /// The port is never open longer than this.
    pub total: Duration,
    /// How long the receiving side waits for the first answer of a connection: the other may be
    /// finishing with one that died.
    pub handshake: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        let min = |n: u64| Duration::from_secs(n * 60);
        Self {
            pairing: min(5),
            confirm: min(2),
            idle: min(3),
            total: min(30),
            handshake: Duration::from_secs(40),
        }
    }
}

/// The app's side of a move.
#[derive(Clone)]
pub struct Transfer {
    model: SharedModel,
    waker: Waker,
    data: PathBuf,
    /// Where `settings.json` is.
    config: Option<PathBuf>,
    limits: Limits,
    /// Only for tests and tools: the loopback address instead of the local network's.
    loopback: bool,
    metered: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl Transfer {
    pub fn new(model: SharedModel, waker: Waker, data: PathBuf) -> Self {
        // What a closed or killed run left of a move: nothing of it was merged. It waits for
        // the move to be taken up again, a day at most.
        receive::sweep(&data, KEPT_FOR);
        // A question a restore left unanswered.
        zalor_ui::restored_lock::keep_in(&data);
        let _ = std::fs::remove_dir_all(data.join(OUT_DIR));
        Self {
            model,
            waker,
            data,
            limits: Limits::default(),
            config: None,
            loopback: false,
            metered: None,
        }
    }

    /// Where `settings.json` is, for a move by file.
    #[must_use]
    pub fn with_config(mut self, config: PathBuf) -> Self {
        self.config = Some(config);
        self
    }

    /// Says whether the network may cost money (Android).
    #[must_use]
    pub fn metered_by(mut self, metered: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.metered = Some(Arc::new(metered));
        self
    }

    fn account(&self) -> Option<String> {
        let core = self.model.lock();
        core.state()
            .account()
            .map(|a| a.user_id.as_str().to_owned())
    }
}

/// What a move's thread and its [`Session`] share.
struct Shared {
    stage: Mutex<Stage>,
    /// The session was dropped.
    stop: AtomicBool,
    pause: AtomicBool,
    apply: AtomicBool,
    /// The user asked for a new code.
    renew: AtomicBool,
    /// The parts that could not be read, and so do not move.
    unread: Mutex<Parts>,
    /// The user's answer at [`Stage::Confirm`].
    answer: Mutex<Option<bool>>,
    waker: Waker,
}

impl Shared {
    fn new(stage: Stage, waker: Waker) -> Arc<Self> {
        Arc::new(Self {
            stage: Mutex::new(stage),
            stop: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            apply: AtomicBool::new(false),
            renew: AtomicBool::new(false),
            unread: Mutex::default(),
            answer: Mutex::new(None),
            waker,
        })
    }

    fn set(&self, stage: Stage) {
        let mut now = self.stage.lock().unwrap_or_else(PoisonError::into_inner);
        // How it ended stays.
        if matches!(*now, Stage::Failed(_) | Stage::Done { .. }) {
            return;
        }
        if *now != stage {
            *now = stage;
            drop(now);
            self.waker.wake();
        }
    }

    fn stage(&self) -> Stage {
        self.stage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_unread(&self, parts: Parts) {
        *self.unread.lock().unwrap_or_else(PoisonError::into_inner) = parts;
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn answer(&self) -> Option<bool> {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The sign-in a move was started in: it ends with that, and at the app's lock.
#[derive(Clone)]
struct Watch {
    transfer: Transfer,
    shared: Arc<Shared>,
    uid: String,
    session: u64,
    /// When the account was last looked at: a read asks far more often than it can change.
    looked: Arc<Mutex<Option<Instant>>>,
}

impl Watch {
    fn check(&self) -> Result<(), Failure> {
        if self.shared.stopped() {
            return Err(Failure::Cancelled);
        }
        if zalor_ui::app_lock_ui::is_locked() {
            return Err(Failure::Locked);
        }
        let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        if looked.is_some_and(|at| at.elapsed() < LOOK_EVERY) {
            return Ok(());
        }
        let signed_in = self.transfer.account().as_deref() == Some(self.uid.as_str())
            && crate::cache::sign_outs(&self.transfer.data, &self.uid) == self.session;
        if signed_in {
            *looked = Some(Instant::now());
            Ok(())
        } else {
            Err(Failure::NotSignedIn)
        }
    }
}

struct Handle(Arc<Shared>);

impl Session for Handle {
    fn stage(&self) -> Stage {
        self.0.stage()
    }

    fn confirm(&self, yes: bool) {
        *self.0.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(yes);
    }

    fn pause(&self, pause: bool) {
        self.0.pause.store(pause, Ordering::SeqCst);
    }

    fn renew(&self) {
        self.0.renew.store(true, Ordering::SeqCst);
    }

    fn unread(&self) -> Parts {
        *self.0.unread.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn apply(&self) {
        self.0.apply.store(true, Ordering::SeqCst);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::SeqCst);
    }
}

impl Transfer {
    /// Runs `work` on a thread of its own as one move of the signed-in account.
    fn start(
        &self,
        stage: Stage,
        work: impl FnOnce(Watch) -> Result<(), Failure> + Send + 'static,
    ) -> Box<dyn Session> {
        let shared = Shared::new(stage, self.waker.clone());
        let handle = Box::new(Handle(shared.clone()));
        let Some(uid) = self.account() else {
            shared.set(Stage::Failed(Failure::NotSignedIn));
            return handle;
        };
        let watch = Watch {
            session: crate::cache::sign_outs(&self.data, &uid),
            transfer: self.clone(),
            shared: shared.clone(),
            uid,
            looked: Arc::default(),
        };
        let spawned = std::thread::Builder::new()
            .name("zalor-move".into())
            .spawn(move || {
                let shared = watch.shared.clone();
                if let Err(failure) = work(watch.clone()) {
                    log::info!("move ended: {failure:?}");
                    shared.set(Stage::Failed(failure));
                }
                receive::linger(&watch.transfer.data, &watch.uid, KEPT_FOR, SWEEP_EVERY);
            });
        if let Err(e) = spawned {
            log::warn!("cannot start a move: {e}");
            shared.set(Stage::Failed(Failure::NoNetwork));
        }
        handle
    }

    /// Has the running app read what was merged.
    fn dispatch(&self, command: Command) {
        self.model.lock().dispatch(command);
        self.waker.wake();
    }
}

impl Mover for Transfer {
    fn send(&self, options: SendOptions) -> Box<dyn Session> {
        self.start(Stage::Preparing, move |watch| send::run(&watch, &options))
    }

    fn receive(&self, code: &str) -> Box<dyn Session> {
        let code = code::parse(code).filter(|c| reachable(c.address.ip(), self.loopback));
        self.start(Stage::Connecting, move |watch| {
            receive::run(&watch, &code.ok_or(Failure::BadCode)?)
        })
    }

    fn save_file(
        &self,
        path: PathBuf,
        password: Password,
        options: SendOptions,
    ) -> Box<dyn Session> {
        self.start(Stage::Preparing, move |watch| {
            file::save(&watch, &path, &password, &options)
        })
    }

    fn open_file(&self, path: PathBuf, password: Password) -> Box<dyn Session> {
        self.start(Stage::Preparing, move |watch| {
            file::open(&watch, &path, &password)
        })
    }

    fn scratch_file(&self, name: &str) -> Option<PathBuf> {
        let uid = self.account()?;
        crate::cache::path_for(&self.data, &uid)?;
        Some(self.data.join(OUT_DIR).join(uid).join(name))
    }

    fn metered(&self) -> bool {
        self.metered.as_ref().is_some_and(|m| m())
    }
}

/// Whether `ip` is on a local network: the only kind a move listens on or connects to.
fn reachable(ip: IpAddr, loopback: bool) -> bool {
    match ip {
        IpAddr::V4(ip) if loopback => ip.is_loopback(),
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(_) => false,
    }
}

/// This device's address on the local network. Connecting a UDP socket sends nothing: it only
/// asks the system which of its addresses leads there.
fn local_address(loopback: bool) -> Option<IpAddr> {
    if loopback {
        return Some(IpAddr::from([127, 0, 0, 1]));
    }
    // The default route first, then the private ranges (a network without one, a hotspot).
    ["192.0.2.1", "192.168.0.1", "10.0.0.1", "172.16.0.1"]
        .into_iter()
        .filter_map(|to| {
            let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
            socket.connect((to, 9)).ok()?;
            Some(socket.local_addr().ok()?.ip())
        })
        .find(|ip| reachable(*ip, false))
}

#[cfg(test)]
mod tests;
