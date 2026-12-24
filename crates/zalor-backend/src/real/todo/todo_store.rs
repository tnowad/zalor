//! What the To-do board remembers between runs, as the PC client does: the cursor of the last
//! read (`setTodoVerifyInfo`: `scrollId`, `lastUpdatedTime`, `lastUpdatedTime36`), the tasks
//! (its task table), and the -69 lock (`Request-Locker`). One 0600 JSON file per account,
//! `todo/<uid>.json`, removed at sign-out. It is derived data (the server has it all), so the
//! backup leaves it out.
//!
//! The decisions are pure functions so they can be tested:
//! - [`Setting`]: `task_setting` (`enable_feature`, `verify_time`, `reset_time`);
//! - [`plan`]: `getAllTodos` asks the server only when `verify_time` has passed since the last
//!   read, and starts over (`lastUpdatedTime` 0, table cleared) after `reset_time`;
//! - [`skew_ms`]: the stored times are moved back by `60 * (uid % 120)` seconds, which spreads
//!   the accounts' next reads in time;
//! - [`Block`]: after error -69 the call is not made for 2, 4, 8, 16, then 32 minutes (+ up to
//!   30%), until it succeeds once.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zalor_model::Task;

/// The directory of the files, in the data directory.
pub(crate) const DIR: &str = "todo";

/// `verify_time` of the PC client's default `task_setting`: one day.
pub(in crate::real) const VERIFY_TIME_MS: i64 = 86_400_000;
/// `reset_time` of the default: 36 hours.
pub(in crate::real) const RESET_TIME_MS: i64 = 129_600_000;
/// `rank_time_block_69` of the default `network_policy`: the lock times in milliseconds.
const BLOCK_STEPS_MS: [i64; 5] = [120_000, 240_000, 480_000, 960_000, 1_920_000];
/// `percent_random_time`: the lock time grows by up to this share, at random.
const BLOCK_JITTER: f64 = 0.3;

/// `<root>/todo/<uid>.json`; `None` for a uid that is not a plain id (never a path).
fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// The -69 lock of the verify call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::real) struct Block {
    /// How many times it was hit again after the first (`countErr`).
    pub count: u32,
    /// Unix milliseconds the call may be made again.
    pub until: i64,
}

impl Block {
    /// The lock after another -69 at `now`; `previous` is the lock the last -69 left, expired or
    /// not (`addItemBlock` keeps counting until a success removes it). `random` is in `[0, 1)`.
    pub(in crate::real) fn hit(previous: Option<Self>, now: i64, random: f64) -> Self {
        let count = previous.map_or(0, |b| b.count.saturating_add(1));
        let step = BLOCK_STEPS_MS[(count as usize).min(BLOCK_STEPS_MS.len() - 1)];
        #[expect(clippy::cast_precision_loss, reason = "minutes in milliseconds")]
        #[expect(clippy::cast_possible_truncation, reason = "floored, under 10 minutes")]
        let jitter = (random.clamp(0.0, 1.0) * BLOCK_JITTER * step as f64) as i64;
        Self {
            count,
            until: now + step + jitter,
        }
    }

    pub(in crate::real) fn is_active(&self, now: i64) -> bool {
        now < self.until
    }
}

/// `task_setting` as far as the board needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) struct Setting {
    pub enabled: bool,
    pub verify_time: i64,
    pub reset_time: i64,
}

impl Setting {
    /// `None` (nothing known yet) reads as on with the default times; a setting that says
    /// anything but `enable_feature: 1` (the PC test is `1 !== enable_feature`) reads as off.
    pub(in crate::real) fn of(task_setting: Option<&Value>) -> Self {
        let Some(s) = task_setting else {
            return Self {
                enabled: true,
                verify_time: VERIFY_TIME_MS,
                reset_time: RESET_TIME_MS,
            };
        };
        let time = |key: &str, default: i64| {
            s.get(key)
                .and_then(Value::as_i64)
                .filter(|v| *v > 0)
                .unwrap_or(default)
        };
        Self {
            enabled: s.get("enable_feature").and_then(Value::as_i64) == Some(1),
            verify_time: time("verify_time", VERIFY_TIME_MS),
            reset_time: time("reset_time", RESET_TIME_MS),
        }
    }
}

/// The stored state of one account's board.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(in crate::real) struct Stored {
    /// `scrollId` of the last answer.
    pub scroll_id: String,
    /// `lastUpdatedTime`: the server time of the last read, less the skew; 0 = never.
    pub last_updated: i64,
    /// `lastUpdatedTime36`: where the last full read started, less the skew.
    pub last_updated36: i64,
    pub tasks: BTreeMap<String, Task>,
    pub block: Option<Block>,
}

/// What `getAllTodos` does with the stored state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::real) enum Plan {
    /// Show the stored tasks: the last read is younger than `verify_time`.
    Cached,
    /// Ask the server from `scroll_id` and `last_updated`; with `reset` the stored tasks are
    /// dropped first (the last full read is older than `reset_time`).
    Verify {
        scroll_id: String,
        last_updated: i64,
        reset: bool,
    },
}

/// `u - l > reset_time` starts over; then it asks if `u - o > verify_time` (`u` now, `o` the
/// stored `lastUpdatedTime`, `l` the stored `lastUpdatedTime36`).
pub(in crate::real) fn plan(stored: &Stored, setting: &Setting, now: i64) -> Plan {
    let mut last_updated = stored.last_updated;
    let reset = now - stored.last_updated36 > setting.reset_time;
    if reset {
        last_updated = 0;
    }
    if now - last_updated > setting.verify_time {
        Plan::Verify {
            scroll_id: stored.scroll_id.clone(),
            last_updated,
            reset,
        }
    } else {
        Plan::Cached
    }
}

/// `60 * (uid % 120) * 1000`: 0 to 119 minutes by account (`parseInt(userId) % 120`).
pub(in crate::real) fn skew_ms(uid: &str) -> i64 {
    uid.parse::<i64>().map_or(0, |u| 60 * (u % 120) * 1000)
}

impl Stored {
    /// `setTodoVerifyInfo(scrollId || previous, ts - skew, anchor - skew)` after an answer:
    /// `sent` is the `lastUpdatedTime` the call carried, `ts` the answer's `timestamp` (or now).
    /// The anchor is `ts` after a read from 0, else the stored one (and, as in the PC client,
    /// moved back by the skew on every answer).
    pub(in crate::real) fn record(&mut self, sent: i64, scroll_id: &str, ts: i64, uid: &str) {
        let skew = skew_ms(uid);
        let anchor = if sent <= 0 { ts } else { self.last_updated36 };
        if !scroll_id.is_empty() {
            scroll_id.clone_into(&mut self.scroll_id);
        }
        self.last_updated = ts - skew;
        self.last_updated36 = anchor - skew;
    }
}

/// The stored state; empty when the file is missing or unreadable.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Stored {
    let Some(path) = path(root, uid) else {
        return Stored::default();
    };
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log::warn!(
                "the to-do cache {} is not valid: {}",
                path.display(),
                zalo_redact::scrub(&e.to_string())
            );
            Stored::default()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Stored::default(),
        Err(e) => {
            log::warn!("cannot read the to-do cache {}: {e}", path.display());
            Stored::default()
        }
    }
}

pub(in crate::real) fn save(root: &Path, uid: &str, stored: &Stored) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(stored)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the to-do cache {}: {e}", path.display());
    }
}

pub(in crate::real) fn remove(root: &Path, uid: &str) {
    if let Some(path) = path(root, uid)
        && let Err(e) = fs::remove_file(&path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove the to-do cache {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const H: i64 = 3_600_000;

    #[test]
    fn the_setting_gates_the_feature_like_the_pc_client() {
        assert!(Setting::of(None).enabled, "unknown shows the entry");
        assert!(!Setting::of(Some(&json!({"enable_feature": 0}))).enabled);
        assert!(!Setting::of(Some(&json!({}))).enabled);
        assert!(!Setting::of(Some(&json!({"enable_feature": 2}))).enabled);
        let s = Setting::of(Some(&json!({"enable_feature": 1})));
        assert!(s.enabled);
        assert_eq!((s.verify_time, s.reset_time), (24 * H, 36 * H));
        let s = Setting::of(Some(
            &json!({"enable_feature": 1, "verify_time": 1000, "reset_time": 5000}),
        ));
        assert_eq!((s.verify_time, s.reset_time), (1000, 5000));
    }

    #[test]
    fn a_first_run_reads_everything_from_zero() {
        let p = plan(&Stored::default(), &Setting::of(None), 100 * H);
        assert_eq!(
            p,
            Plan::Verify {
                scroll_id: String::new(),
                last_updated: 0,
                reset: true
            }
        );
    }

    #[test]
    fn it_asks_again_only_after_verify_time() {
        let setting = Setting::of(None);
        let now = 1000 * H;
        let stored = Stored {
            scroll_id: "s".into(),
            last_updated: now - 23 * H,
            last_updated36: now - 30 * H,
            ..Stored::default()
        };
        assert_eq!(plan(&stored, &setting, now), Plan::Cached);
        let stored = Stored {
            last_updated: now - 25 * H,
            ..stored
        };
        assert_eq!(
            plan(&stored, &setting, now),
            Plan::Verify {
                scroll_id: "s".into(),
                last_updated: now - 25 * H,
                reset: false
            }
        );
    }

    #[test]
    fn it_starts_over_after_reset_time() {
        let setting = Setting::of(None);
        let now = 1000 * H;
        // Read an hour ago, but the full read is 37 hours old.
        let stored = Stored {
            last_updated: now - H,
            last_updated36: now - 37 * H,
            ..Stored::default()
        };
        assert_eq!(
            plan(&stored, &setting, now),
            Plan::Verify {
                scroll_id: String::new(),
                last_updated: 0,
                reset: true
            }
        );
    }

    #[test]
    fn the_skew_depends_on_the_account() {
        assert_eq!(skew_ms("0"), 0);
        assert_eq!(skew_ms("120"), 0);
        assert_eq!(skew_ms("7"), 7 * 60_000);
        assert_eq!(skew_ms("1000000000000000090"), 10 * 60_000);
        assert_eq!(skew_ms("abc"), 0);
    }

    #[test]
    fn an_answer_moves_the_cursor_back_by_the_skew() {
        let mut s = Stored::default();
        s.record(0, "next", 10 * H, "5");
        let skew = 5 * 60_000;
        assert_eq!(s.scroll_id, "next");
        assert_eq!(s.last_updated, 10 * H - skew);
        assert_eq!(s.last_updated36, 10 * H - skew, "a read from 0 anchors");
        // An incremental read keeps the anchor (moved back again, as the PC client does) and
        // the old scrollId when the answer has none.
        s.record(s.last_updated, "", 20 * H, "5");
        assert_eq!(s.scroll_id, "next");
        assert_eq!(s.last_updated, 20 * H - skew);
        assert_eq!(s.last_updated36, 10 * H - 2 * skew);
    }

    #[test]
    fn the_block_escalates_and_a_success_forgets_it() {
        let min = 60_000;
        let b = Block::hit(None, 0, 0.0);
        assert_eq!((b.count, b.until), (0, 2 * min));
        assert!(b.is_active(2 * min - 1));
        assert!(!b.is_active(2 * min));
        let b = Block::hit(Some(b), 3 * min, 0.0);
        assert_eq!((b.count, b.until), (1, 3 * min + 4 * min));
        let mut b = b;
        for expected in [8, 16, 32, 32, 32] {
            b = Block::hit(Some(b), 0, 0.0);
            assert_eq!(b.until, expected * min);
        }
        // Up to 30% more.
        let b = Block::hit(None, 0, 0.999);
        assert!(b.until > 2 * min && b.until <= 2 * min + 36_000);
    }

    #[test]
    fn the_state_survives_a_restart_per_account() {
        let dir = std::env::temp_dir().join(format!("zalor-todo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(load(&dir, "1"), Stored::default());
        let mut s = Stored::default();
        s.record(0, "x", 5 * H, "1");
        s.block = Some(Block::hit(None, 7, 0.0));
        s.tasks.insert(
            "t1".into(),
            Task {
                id: "t1".into(),
                content: "buy milk".into(),
                ..Task::default()
            },
        );
        save(&dir, "1", &s);
        assert_eq!(load(&dir, "1"), s);
        assert_eq!(load(&dir, "2"), Stored::default());
        remove(&dir, "1");
        assert_eq!(load(&dir, "1"), Stored::default());
        let _ = fs::remove_dir_all(&dir);
    }
}
