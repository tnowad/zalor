//! Two copies of zalor on one account. Only the one that holds `outbox/<uid>.lock` has the
//! queue and sends from it. What the other one stops (a chat deleted, a person blocked, a group
//! left, "stop", a recall) it leaves as a note in `outbox/<uid>.stop/`, which the first reads
//! before it sends anything and every [`LOOK`] while something is queued. See `docs/locks.md`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zalor_model::{ClientEvent, ConvId, MsgId};
use zalor_ui::EventSink;

use super::Outbox;
use crate::real::attach::Attachments;
use crate::real::files::Fence;
use crate::real::stores::outbox_store as store;

/// How often the sending copy looks for notes while it has something to send.
pub(super) const LOOK: Duration = Duration::from_secs(1);

/// What the other copy stopped. A kind this version does not know holds everything.
#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Stop {
    Chat { conv: String, why: String },
    Recalled { conv: String, msg: String },
    Hold,
}

#[derive(Serialize, Deserialize)]
struct Note {
    /// Wall clock ms: what was queued after it is the user's newer word.
    at: i64,
    stop: Stop,
}

fn folder(root: &Path, uid: &str) -> Option<PathBuf> {
    store::path(root, uid).map(|p| p.with_extension("stop"))
}

fn write_note(folder: &Path, at: i64, stop: Stop) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = folder.join(format!("{at}-{}-{n}.json", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)?;
    let bytes = serde_json::to_vec(&Note { at, stop }).map_err(io::Error::other)?;
    zalo_client::session::write_private_with(&path, &bytes, true).map_err(io::Error::other)?;
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    Ok(())
}

impl Outbox {
    /// Leaves word for the copy that sends, when this one does not.
    pub(super) fn tell_sender(&self, stop: Stop, events: &EventSink, fence: &Fence) {
        if self.owns_account() {
            return;
        }
        let Some(folder) = self.shared.as_deref().and_then(|r| folder(r, &self.uid)) else {
            return;
        };
        // A recall is heard by the sending copy itself, most likely: only a user's word that
        // was not passed on is worth saying.
        let say = !matches!(stop, Stop::Recalled { .. });
        let (events, fence) = (events.clone(), fence.clone());
        let pending = super::take_back::Pending::begin();
        let at = crate::real::map::now().millis();
        std::thread::spawn(move || {
            if let Err(e) = write_note(&folder, at, stop) {
                log::warn!("cannot tell the other zalor to stop: {}", e.kind());
                if say {
                    fence.send(|| {
                        crate::real::emit_to(&events, ClientEvent::OutboxOtherNotTold);
                    });
                }
            }
            drop(pending);
        });
    }

    /// Does what another copy asked for. A note goes once the queue with it done is on disk.
    pub(super) fn read_notes(
        self: &Arc<Self>,
        attachments: &Attachments,
        events: &EventSink,
        fence: &Fence,
    ) {
        if !self.owns_account() {
            return;
        }
        let Some(folder) = self.shared.as_deref().and_then(|r| folder(r, &self.uid)) else {
            return;
        };
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        let paths = entries.flatten().map(|e| e.path());
        for path in paths.filter(|p| p.extension().is_some_and(|x| x == "json")) {
            if self.lock().applied.contains(&path) {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let note = serde_json::from_slice(&bytes).unwrap_or(Note {
                at: i64::MAX,
                stop: Stop::Hold,
            });
            match note.stop {
                Stop::Chat { conv, why } => {
                    let conv = ConvId::new(conv);
                    self.stop_and_say(&conv, &why, note.at, attachments, events, fence);
                }
                Stop::Recalled { conv, msg } => {
                    self.recalled(&ConvId::new(conv), &MsgId::new(msg), events, fence);
                }
                Stop::Hold => self.hold_until(note.at, events, fence),
            }
            self.lock().applied.insert(path);
        }
        // Asked first: it may wait for a write under way, which the queue's lock must not.
        let written = self.is_written();
        self.lock().drop_applied(written);
    }
}
