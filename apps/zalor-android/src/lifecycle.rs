//! Whether the process goes on once a window closes, and afterwards while none is open. No
//! Android in it, so that `tests/lifecycle.rs` runs on the build machine; `runtime.rs` acts on it.

/// What there is to stay for.
#[derive(Clone, Copy, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "facts about the account, not one state"
)]
pub struct Held {
    pub signed_in: bool,
    /// The "stay connected" setting, on unless the user turned it off.
    pub delivery: bool,
    pub in_call: bool,
    /// The server ended the session, or the connection was taken over: the account is still
    /// shown, but nothing more arrives until the user acts in the window.
    pub revoked: bool,
    /// Chats have windows of their own on screen or in recents.
    pub windows: bool,
    /// A bubble is open, there are chat heads, or a message or video is playing. A swipe does
    /// not stay for these; a process that stayed for a chat window does not end under them
    /// when the window closes.
    pub views: bool,
}

impl Held {
    /// Whether the user swiping zalor away leaves it running.
    fn outlives_a_swipe(self) -> bool {
        !self.revoked && (self.windows || self.in_call || (self.delivery && self.signed_in))
    }
}

/// Whether chats have windows. Android is asked, by `ask`, only where the answer counts and can
/// be yes: with no main window attached, and after a window was `opened` (or restored) in this
/// process. The answer `kept` from before stands otherwise: asking is a call into the system,
/// and this is looked at after every batch of the model's.
pub fn chat_windows(attached: bool, opened: bool, kept: bool, ask: impl FnOnce() -> bool) -> bool {
    if attached || !opened { kept } else { ask() }
}

/// Whether something shown or heard without a main window closing is a reason to look again
/// at whether to go on: only after a chat window can the process be staying for it.
pub fn look_again(attached: bool, opened: bool) -> bool {
    !attached && opened
}

/// Whether playback has just stopped.
pub fn playback_stopped(was: bool, playing: bool) -> bool {
    was && !playing
}

/// Why messages stopped arriving while the account is still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Zalo opened elsewhere. Reconnecting is the user's choice: nothing does it by itself.
    TakenOver,
    /// The session has to be signed in again.
    Expired,
    /// The connection ended for good for another reason.
    Lost,
}

/// Why, from the model: `terminated` says whether the ended connection was taken over. With no
/// account (the user signed out) there is nothing to tell.
pub fn stopped(account: bool, expired: bool, terminated: Option<bool>) -> Option<Stopped> {
    match (account, expired, terminated) {
        (false, ..) | (true, false, None) => None,
        (true, true, _) => Some(Stopped::Expired),
        (true, false, Some(true)) => Some(Stopped::TakenOver),
        (true, false, Some(false)) => Some(Stopped::Lost),
    }
}

/// How `android_main`'s window came to close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The app quit, or its window failed, with the activity still there.
    Quit,
    /// Android destroyed the activity and will make another: low memory, "Don't keep
    /// activities".
    Destroyed,
    /// The activity finished: swiped from the recent apps, or closed.
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    KeepRunning,
    /// Nothing holds the process: look once more after a moment, as what should may be only
    /// just starting (a bubble, the next voice message, the window). Never the answer to a
    /// window closing, which is the user's own act.
    Wait,
    EndProcess,
}

/// Whether something is to be heard: the media controls say so (playing, or paused not long
/// ago), or frames play it. With the controls on their own, nobody else's word is kept up.
pub fn playback(controls_hold: bool, alone: bool, playing: bool) -> bool {
    controls_hold || (!alone && playing)
}

#[expect(clippy::struct_excessive_bools, reason = "five facts, not one state")]
#[derive(Debug, Default)]
pub struct Lifecycle {
    /// The number of the newest window. A new activity can attach before the one before it is
    /// destroyed, so what closes is named.
    newest: u64,
    attached: bool,
    /// The last window was finished, not only destroyed.
    finished: bool,
    /// A chat window has kept the process since then.
    windowed: bool,
    signed_in: bool,
    /// Started with no window, and none opened yet.
    headless: bool,
    ending: bool,
    /// A second look is due.
    waiting: bool,
    /// Something held the process since that wait began: it starts over.
    held_again: bool,
}

impl Lifecycle {
    pub const fn new() -> Self {
        Self {
            newest: 0,
            attached: false,
            finished: false,
            windowed: false,
            signed_in: false,
            headless: false,
            ending: false,
            waiting: false,
            held_again: false,
        }
    }

    /// The runtime was started by the service: there is no window to stay for, or to sign in
    /// with.
    pub fn headless(&mut self) {
        self.headless = true;
    }

    /// A new activity opens its window. Returns the number to close it with.
    pub fn attach(&mut self) -> u64 {
        self.headless = false;
        self.newest += 1;
        self.attached = true;
        self.finished = false;
        self.windowed = false;
        self.newest
    }

    /// Whether a main window is open.
    pub fn attached(&self) -> bool {
        self.attached
    }

    pub fn is_newest(&self, window: u64) -> bool {
        window == self.newest
    }

    pub fn closed(&mut self, window: u64, how: Closed, held: Held) -> Next {
        if self.ending {
            return Next::EndProcess;
        }
        if !self.is_newest(window) {
            return Next::KeepRunning;
        }
        self.attached = false;
        self.signed_in = held.signed_in;
        let next = match how {
            Closed::Quit => Next::EndProcess,
            // With no window there is nothing to act in.
            Closed::Destroyed if held.revoked => Next::EndProcess,
            Closed::Destroyed => Next::KeepRunning,
            Closed::Finished => {
                self.finished = true;
                self.windowed = held.windows;
                if held.outlives_a_swipe() {
                    Next::KeepRunning
                } else {
                    Next::EndProcess
                }
            }
        };
        self.ending = next == Next::EndProcess;
        next
    }

    /// Something happened in the model. With no window, signing out or a revoked session ends
    /// everything at once. The end of what a swiped-away app, or one started without a window,
    /// stayed for does so only if the
    /// same is found a moment later: `Wait` is answered once, and the look after the wait is
    /// told as `waited`. `EndProcess` is answered once.
    pub fn changed(&mut self, held: Held, waited: bool) -> Next {
        if waited {
            self.waiting = false;
        }
        let signed_out = self.signed_in && !held.signed_in;
        self.signed_in = held.signed_in;
        if self.attached || self.ending {
            return Next::KeepRunning;
        }
        self.windowed |= held.windows;
        // With delivery on, a process started without a window stays whatever else is so;
        // with it off it is as a swiped-away app, which only what is below holds.
        let stays = held.outlives_a_swipe()
            || (self.windowed && held.views)
            || (self.headless && held.delivery);
        if signed_out || held.revoked {
            self.ending = true;
            return Next::EndProcess;
        }
        if !(self.finished || self.headless) || stays {
            self.held_again |= self.waiting;
            return Next::KeepRunning;
        }
        if waited && !self.held_again {
            self.ending = true;
            return Next::EndProcess;
        }
        if self.waiting {
            return Next::KeepRunning;
        }
        self.waiting = true;
        self.held_again = false;
        Next::Wait
    }

    /// [`Lifecycle::changed`] with what `held` was found to be while a main window was
    /// `attached` or not. `None`, and nothing done, where that is no longer so: what is asked
    /// depends on it, so it has to be found again.
    pub fn changed_if(&mut self, attached: bool, held: Held, waited: bool) -> Option<Next> {
        (self.attached == attached).then(|| self.changed(held, waited))
    }

    /// The user pressed "Disconnect": whatever closes from now on ends the process.
    pub fn disconnect(&mut self) {
        self.ending = true;
    }
}
