//! The checks of `docs/live-checks.md` as steps: what to do, what should happen, and how it
//! went. zalor does nothing by itself here; every action is the user's.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub(super) const FILE: &str = "live-checks.json";
/// The longest note kept.
pub(crate) const NOTE_LIMIT: usize = 300;

/// The steps in order: first the ten of "Start here" in `docs/live-checks.md`, then the finer
/// ones. Each has the strings `live.<id>.do` and `live.<id>.expect`.
pub(crate) const STEPS: &[(&str, &str, &str)] = &[
    ("sign-in", "live.sign_in.do", "live.sign_in.expect"),
    ("times", "live.times.do", "live.times.expect"),
    ("read-only", "live.read_only.do", "live.read_only.expect"),
    ("send", "live.send.do", "live.send.expect"),
    ("seen", "live.seen.do", "live.seen.expect"),
    ("send-media", "live.send_media.do", "live.send_media.expect"),
    ("reactions", "live.reactions.do", "live.reactions.expect"),
    ("chat-list", "live.chat_list.do", "live.chat_list.expect"),
    ("call", "live.call.do", "live.call.expect"),
    ("encrypted", "live.encrypted.do", "live.encrypted.expect"),
    ("receive", "live.receive.do", "live.receive.expect"),
    (
        "attachments",
        "live.attachments.do",
        "live.attachments.expect",
    ),
    ("downloads", "live.downloads.do", "live.downloads.expect"),
    ("phone-sync", "live.phone_sync.do", "live.phone_sync.expect"),
    ("key-notice", "live.key_notice.do", "live.key_notice.expect"),
    ("leaves", "live.leaves.do", "live.leaves.expect"),
    ("own-window", "live.own_window.do", "live.own_window.expect"),
    (
        "call-window",
        "live.call_window.do",
        "live.call_window.expect",
    ),
    (
        "call-network",
        "live.call_network.do",
        "live.call_network.expect",
    ),
    ("media-box", "live.media_box.do", "live.media_box.expect"),
    ("notify", "live.notify.do", "live.notify.expect"),
    ("background", "live.background.do", "live.background.expect"),
    ("restart", "live.restart.do", "live.restart.expect"),
    ("killed", "live.killed.do", "live.killed.expect"),
    ("away", "live.away.do", "live.away.expect"),
    ("app-lock", "live.app_lock.do", "live.app_lock.expect"),
    ("sign-out", "live.sign_out.do", "live.sign_out.expect"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Outcome {
    Pass,
    Fail,
    Skip,
}

impl Outcome {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StepResult {
    pub outcome: Option<Outcome>,
    pub note: String,
}

#[derive(Default)]
pub(crate) struct Results(BTreeMap<String, StepResult>);

impl Results {
    pub(crate) fn load() -> Self {
        Self(
            super::read(FILE)
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default(),
        )
    }

    pub(crate) fn store(&self) {
        if let Ok(text) = serde_json::to_string(&self.0) {
            super::save(FILE, &text);
        }
    }

    pub(crate) fn get(&self, id: &str) -> StepResult {
        self.0.get(id).cloned().unwrap_or_default()
    }

    pub(crate) fn set(&mut self, id: &str, result: StepResult) {
        self.0.insert(id.to_owned(), result);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The results in the order of the steps.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&'static str, &StepResult)> {
        STEPS
            .iter()
            .filter_map(|(id, ..)| self.0.get(*id).map(|r| (*id, r)))
    }
}
