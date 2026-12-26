//! What zalor gives the phone's own apps: its downloaded files to the system's file picker
//! ([`documents`], off until turned on), a person to the phone's contacts, a phone contact into
//! the composer, and a pinned shortcut that asks to call someone. Nothing is written to the
//! phone's contacts by zalor itself and nothing of them is uploaded: each step is the system's
//! own screen, and needs no permission.
//!
//! Everything here is decided in Rust and done by Java through [`Bridge`].

pub(crate) mod documents;
pub(crate) mod screens;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use zalor_model::{Command, ConvId, Session, State};

use documents::Documents;

/// What the phone does for this module.
pub(crate) trait Bridge: Send + Sync {
    /// Offers the documents to the system's file picker, or withdraws them: `revoke` are the
    /// document ids whose grants go, and with `on` false every grant does.
    fn documents(&self, on: bool, revoke: Vec<String>);
    /// Takes the name off pinned call shortcuts: off every one that is not `keep`'s (the account
    /// that pinned it; with `None`, off all), and off `keep`'s chats in `hidden`.
    /// True only once none of those is left named: the system refuses changes made too often.
    fn unname_calls(&self, keep: Option<&str>, hidden: &[String]) -> bool;
    /// Asks the launcher to pin a call shortcut of `account`'s. False where it pins none.
    fn pin_call(&self, account: &str, conv: &str, name: &str) -> bool;
    /// Opens the phone's "new contact" screen. False without a contacts app.
    fn add_contact(&self, name: &str, phone: &str) -> bool;
    /// Opens the phone's contact picker; the answer comes to [`picked`].
    fn pick_contact(&self) -> bool;
}

struct Phone {
    bridge: Arc<dyn Bridge>,
    documents: Documents,
    names: Mutex<Names>,
}

/// What the call shortcuts were last told.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts, not one state"
)]
struct Names {
    /// What must hold.
    wanted: Option<Unname>,
    /// The phone said it does.
    done: bool,
    /// Refusals in a row, and when to ask next.
    refused: u32,
    again_at: Option<Instant>,
    /// A thread is waiting to ask again.
    retrying: bool,
    passcode: bool,
    /// Whether the app was in front at the last frame.
    focused: bool,
    /// Who the contact picker was opened for: the account and the chat.
    picking: Option<(String, ConvId)>,
}

static PHONE: OnceLock<Phone> = OnceLock::new();
/// A contact picked on the phone: name and number.
static PICKED: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Wires the module; `files` is the app's private files directory.
#[cfg(target_os = "android")]
pub(crate) fn install(bridge: Arc<dyn Bridge>, files: &std::path::Path) {
    let _ = PHONE.set(Phone {
        documents: Documents::new(files, bridge.clone()),
        bridge,
        names: Mutex::default(),
    });
}

/// Whether there is a phone to hand things to; false everywhere but on Android.
pub(crate) fn available() -> bool {
    PHONE.get().is_some()
}

/// The contact picker's answer, from Java.
#[cfg(target_os = "android")]
pub(crate) fn picked(name: String, number: String) {
    *PICKED.lock().unwrap_or_else(PoisonError::into_inner) = Some((name, number));
}

/// Which call shortcuts must show no name.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Unname {
    All,
    /// Those another account pinned, and `account`'s own `hidden` chats. The first part holds
    /// before the hidden chats are known.
    Others {
        account: String,
        hidden: BTreeSet<String>,
    },
}

/// What holds now; `None` while nothing can be said yet.
fn unnamed(state: &State, passcode: bool) -> Option<Unname> {
    match state.session() {
        Session::QrLogin(_) => Some(Unname::All),
        // Or the stored session is not restored yet.
        Session::SignedOut => documents::signed_out(state).then_some(Unname::All),
        Session::SignedIn(_) if passcode => Some(Unname::All),
        Session::SignedIn(_) => state.account().map(|account| Unname::Others {
            account: account.user_id.as_str().to_owned(),
            // None yet while they are not known.
            hidden: state
                .conversations()
                .filter(|c| state.hidden_known() && state.is_hidden(&c.id))
                .map(|c| c.id.as_str().to_owned())
                .collect(),
        }),
    }
}

/// How long to wait after `refused` refusals in a row.
fn wait(refused: u32) -> Duration {
    Duration::from_secs(1 << refused.min(6))
}

impl Names {
    /// Takes `now_wanted` (`None`: nothing new can be said) and asks the phone, unless it has
    /// already done it or refused a moment ago. How long to wait after a refusal.
    ///
    /// Nothing is remembered across a restart: a new process asks again, and the phone looks at
    /// its shortcuts themselves, so what an earlier one left undone is done then.
    fn tell(
        &mut self,
        bridge: &dyn Bridge,
        now_wanted: Option<Unname>,
        now: Instant,
    ) -> Option<Duration> {
        if now_wanted.is_some() && now_wanted != self.wanted {
            self.wanted = now_wanted;
            self.look_again();
        }
        if self.done || self.again_at.is_some_and(|at| now < at) {
            return None;
        }
        let done = match self.wanted.as_ref()? {
            Unname::All => bridge.unname_calls(None, &[]),
            Unname::Others { account, hidden } => {
                let hidden: Vec<String> = hidden.iter().cloned().collect();
                bridge.unname_calls(Some(account), &hidden)
            }
        };
        if done {
            self.done = true;
            self.refused = 0;
            self.again_at = None;
            return None;
        }
        self.refused = self.refused.saturating_add(1);
        self.again_at = Some(now + wait(self.refused));
        self.again_at.map(|at| at - now)
    }

    /// The next [`Self::tell`] asks, whatever was done before.
    fn look_again(&mut self) {
        self.done = false;
        self.refused = 0;
        self.again_at = None;
    }
}

fn names(phone: &Phone) -> MutexGuard<'_, Names> {
    phone.names.lock().unwrap_or_else(PoisonError::into_inner)
}

fn tell_names(phone: &'static Phone, state: &State) {
    let mut locked = names(phone);
    let wanted = unnamed(state, locked.passcode);
    let refused = locked.tell(phone.bridge.as_ref(), wanted, Instant::now());
    if refused.is_some() && !locked.retrying {
        // With no frame and no event nothing else would ask.
        locked.retrying = std::thread::Builder::new()
            .name("zalor-unname".into())
            .spawn(move || ask_until_done(phone))
            .is_ok();
    }
}

fn ask_until_done(phone: &'static Phone) {
    loop {
        let pause = names(phone).again_at.map_or(Duration::ZERO, |at| {
            at.saturating_duration_since(Instant::now())
        });
        std::thread::sleep(pause);
        let mut locked = names(phone);
        locked.tell(phone.bridge.as_ref(), None, Instant::now());
        if locked.done {
            locked.retrying = false;
            return;
        }
    }
}

/// Once per frame, before anything is drawn. Returns what is to be asked of the backend.
pub(crate) fn frame(ctx: &egui::Context, state: &mut State, passcode: bool) -> Option<Command> {
    let phone = PHONE.get()?;
    {
        let focused = ctx.input(|i| i.focused);
        let mut names = phone.names.lock().unwrap_or_else(PoisonError::into_inner);
        names.passcode = passcode;
        let was = std::mem::replace(&mut names.focused, focused);
        if was != focused {
            // In front, the system takes changes again; and a shortcut may have been accepted
            // by the launcher since.
            names.look_again();
        }
        if was && !focused {
            phone.documents.left();
        }
    }
    tell_names(phone, state);
    let picked = PICKED.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((name, number)) = picked {
        let asked = phone
            .names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .picking
            .take();
        if let Some((account, conv)) = asked
            && state
                .account()
                .is_some_and(|a| a.user_id.as_str() == account)
        {
            // Typed, never sent: the user looks at it first.
            crate::composer::request_prefill(ctx, conv, contact_line(&name, &number));
        }
    }
    phone.documents.frame(state, passcode)
}

/// After the model applied events, with or without frames: what must not be listed any more
/// goes at once.
pub(crate) fn model_changed(state: &State) {
    if let Some(phone) = PHONE.get() {
        tell_names(phone, state);
        phone.documents.model_changed(state);
    }
}

/// A phone contact as a line of a message.
fn contact_line(name: &str, number: &str) -> String {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let (name, number) = (clean(name), clean(number));
    if name.is_empty() || name == number {
        number
    } else {
        format!("{name}: {number}")
    }
}

/// Opens the contact picker for a message into `conv`.
pub(crate) fn pick_contact_for(state: &State, conv: &ConvId) {
    let (Some(phone), Some(account)) = (PHONE.get(), state.account()) else {
        return;
    };
    PICKED.lock().unwrap_or_else(PoisonError::into_inner).take();
    phone
        .names
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .picking = Some((account.user_id.as_str().to_owned(), conv.clone()));
    if !phone.bridge.pick_contact() {
        crate::platform::deliver(crate::platform::Incoming::Notice(
            crate::platform::Notice::NoApp,
        ));
    }
}

#[cfg(test)]
mod tests;
