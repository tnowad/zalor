//! The history as one document, for the app's backup archives: a JSON record a line. Restoring
//! goes through [`History::apply`], so what was recalled or deleted here since stays so.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use zalor_model::{ConvId, HistoryOp, IncomingMessage};

use super::segment::Line;
use super::{History, Pause, vanish};

/// Records applied under one hold of the files' lock.
const BATCH: usize = 2_000;

#[derive(Serialize)]
struct Written<'a> {
    c: &'a ConvId,
    m: &'a IncomingMessage,
    ttl: i64,
    plain: bool,
}

#[derive(Deserialize)]
struct Read {
    c: ConvId,
    m: IncomingMessage,
    #[serde(default)]
    ttl: i64,
    #[serde(default)]
    plain: bool,
}

/// A history written out.
pub struct Exported {
    pub data: Vec<u8>,
    /// Older messages did not fit and were left out.
    pub cut: bool,
}

/// Calls `f` with the record of every stored message of the account.
fn each_record(
    history: &History,
    now: i64,
    pause: Pause,
    mut f: impl FnMut(i64, &[u8]),
) -> io::Result<()> {
    let mut record = Vec::new();
    let unread = history.each_conv(false, pause, |mut open, pause| {
        for at in 0..open.segments.len() {
            pause()?;
            let conv = open.meta.conv.clone();
            let lines = match open.lines(at) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                lines => lines?,
            };
            for line in lines.iter() {
                if let Line::M { m, ttl, plain } = line
                    && !vanish::expired(*ttl, m.ts, now)
                {
                    record.clear();
                    let written = Written {
                        c: &conv,
                        m,
                        ttl: *ttl,
                        plain: *plain,
                    };
                    serde_json::to_writer(&mut record, &written)?;
                    record.push(b'\n');
                    f(m.ts.millis(), &record);
                }
            }
            open.segments[at].unload();
        }
        Ok(())
    })?;
    // A copy without them would be taken for all of it.
    if unread.0 > 0 {
        return Err(super::locked());
    }
    Ok(())
}

/// The newest messages of `uid`, at most about `budget` bytes of them. `None` when there are none.
pub fn export(data_dir: &Path, uid: &str, budget: usize) -> io::Result<Option<Exported>> {
    let Some(history) = History::open(data_dir, uid) else {
        return Ok(None);
    };
    let files = crate::cache::files(data_dir);
    // Nothing is exported of what is being removed.
    let (done, removed) = files.with_pauses(|pause| newest(&history, budget, pause));
    if removed { Ok(None) } else { done }
}

fn newest(history: &History, budget: usize, pause: Pause) -> io::Result<Option<Exported>> {
    let now = crate::cache::now_ms();
    let mut sizes: Vec<(i64, usize)> = Vec::new();
    each_record(history, now, pause, |ts, record| {
        sizes.push((ts, record.len()));
    })?;
    sizes.sort_unstable_by_key(|&(ts, _)| std::cmp::Reverse(ts));
    let mut total = 0;
    let fits = sizes
        .iter()
        .take_while(|&&(_, len)| {
            total += len;
            total <= budget
        })
        .count();
    let cut = fits < sizes.len();
    let Some(&(oldest, _)) = sizes[..fits].last() else {
        return Ok(None);
    };
    let mut data = Vec::new();
    each_record(history, now, pause, |ts, record| {
        if ts >= oldest {
            data.extend_from_slice(record);
        }
    })?;
    Ok(Some(Exported { data, cut }))
}

/// Adds the records of `data` to the history of `uid`; lines that cannot be read are skipped.
/// Returns how many were read. It stops at the end of the sign-in `session`
/// ([`crate::cache::sign_outs`]), also when the account has signed in again since.
pub fn import(data_dir: &Path, uid: &str, session: u64, data: &[u8]) -> io::Result<usize> {
    let Some(history) = History::open(data_dir, uid) else {
        return Ok(0);
    };
    let mut records: Vec<Read> = data
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Read>(line).ok())
        .collect();
    // One whose time is over since the export is not written back to the disk.
    let now = crate::cache::now_ms();
    records.retain(|r| !vanish::expired(r.ttl, r.m.ts, now));
    records.sort_by_key(|r| r.m.ts);
    let count = records.len();
    let mut records = records.into_iter().peekable();
    while records.peek().is_some() {
        let ops: Vec<HistoryOp> = records
            .by_ref()
            .take(BATCH)
            .map(|r| HistoryOp::Put {
                conv: r.c,
                message: Box::new(r.m),
                ttl: r.ttl,
                plain: r.plain,
            })
            .collect();
        let files = crate::cache::files(data_dir);
        // The account is being removed.
        if !files.stands(data_dir, uid, session) {
            break;
        }
        let (done, removed) = files.with_pauses(|pause| history.apply_pausing(&ops, pause));
        if removed {
            break;
        }
        done?;
    }
    Ok(count)
}
