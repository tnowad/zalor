//! Search by the words in photos, when the user turned it on: photos are read one at a time and
//! the model keeps the words ([`zalor_model::PhotoText`]). Two kinds of work, both on what is on
//! this device only, never a download:
//!
//! - a picture the app just loaded to show is read soon after;
//! - the other photos of the loaded messages are read while the user is away from the app, from
//!   the media cache ([`Command::ReadLocalPhoto`]), with a pause between them, not on a battery
//!   saver, and not when the user paused it.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Context, Id};
use zalor_model::{AttachmentKind, Command, ConvId, MessageBody, MsgId, State};

use super::{Job, engine, text_of};

/// Pictures waiting to be read, and their bytes together. More than that are left for later.
const WAITING: usize = 16;
const WAITING_BYTES: usize = 24 * 1024 * 1024;
/// A reduced picture smaller than this on its long side is not read: its letters are too small
/// (`docs/ocr.md`).
const MIN_REDUCED_SIDE: u32 = 480;
/// Without input for this long, the user is away.
const IDLE: f64 = 20.0;
/// Between two pictures of the background work, in seconds.
const REST: f64 = 2.0;
/// Between two looks through all conversations.
const AGAIN: f64 = 600.0;

/// A photo of a message still to be read.
struct Photo {
    conv: ConvId,
    msg: MsgId,
    /// The full picture first, the thumbnail last.
    urls: Vec<String>,
}

struct Reading {
    conv: ConvId,
    msg: MsgId,
    full: bool,
    /// Started by the background work: given up when the user comes back.
    background: bool,
    job: Job,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(String, Arc<[u8]>)>,
    reading: Option<Reading>,
    /// The background work: what is left to look through and to read.
    unscanned: Vec<ConvId>,
    backlog: VecDeque<Photo>,
    asked: Option<Photo>,
    /// Not on this device, or not readable: not asked again this run.
    tried: HashSet<(ConvId, MsgId)>,
    looked: Option<f64>,
    last_input: f64,
    rest_until: f64,
}

type Shared = Arc<Mutex<Queue>>;

fn id() -> Id {
    Id::unique("zalor-ocr-index")
}

fn paused_id() -> Id {
    Id::unique("zalor-ocr-index-paused")
}

fn queue(ctx: &Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(id()).clone())
}

/// The user's pause of the background work, until the app ends or they resume.
pub(crate) fn paused(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(paused_id()))
        .unwrap_or(false)
}

pub(crate) fn set_paused(ctx: &Context, paused: bool) {
    ctx.data_mut(|d| d.insert_temp(paused_id(), paused));
}

/// How many photos the background work has found and not read yet, and whether it still looks
/// through conversations.
pub(crate) fn left(ctx: &Context) -> (usize, bool) {
    let shared = queue(ctx);
    let q = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let asked = usize::from(q.asked.is_some())
        + usize::from(q.reading.as_ref().is_some_and(|r| r.background));
    (q.backlog.len() + asked, !q.unscanned.is_empty())
}

/// A picture's bytes are being decoded for the screen.
pub(crate) fn seen(ctx: &Context, url: &str, bytes: &Arc<[u8]>) {
    if !crate::chat_prefs::get(ctx).photo_search || engine(ctx).is_none() {
        return;
    }
    let shared = queue(ctx);
    let mut q = shared.lock().unwrap_or_else(PoisonError::into_inner);
    q.waiting.retain(|(u, _)| u != url);
    q.waiting.push_back((url.to_owned(), bytes.clone()));
    while q.waiting.len() > WAITING
        || q.waiting.iter().map(|(_, b)| b.len()).sum::<usize>() > WAITING_BYTES
    {
        q.waiting.pop_front();
    }
}

/// Stops the work and forgets what waits.
pub(crate) fn clear(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Shared>(id()));
}

/// The message that shows the picture at `url` and whose words are wanted, and whether `url`
/// is the full picture.
fn wanted(state: &State, url: &str) -> Option<(ConvId, MsgId, bool)> {
    let is = |u: &Option<String>| u.as_deref() == Some(url);
    state.conversations().find_map(|c| {
        let (msg, full) = state.messages(&c.id)?.iter().find_map(|m| {
            let MessageBody::Attachment(a) = &m.body else {
                return None;
            };
            let full = is(&a.url) || is(&a.full_url);
            (full || is(&a.thumb_url)).then(|| (m.server_id.clone(), full))
        })?;
        let msg = msg?;
        state
            .wants_photo_text(&c.id, &msg, full)
            .then(|| (c.id.clone(), msg, full))
    })
}

/// The photos of one conversation's loaded messages that were not read.
fn scan(state: &State, conv: &ConvId, q: &mut Queue) {
    let Some(window) = state.messages(conv) else {
        return;
    };
    for m in window.iter() {
        let (Some(msg), MessageBody::Attachment(a)) = (&m.server_id, &m.body) else {
            continue;
        };
        if !matches!(a.kind, AttachmentKind::Image { .. })
            || !state.wants_photo_text(conv, msg, false)
            || q.tried.contains(&(conv.clone(), msg.clone()))
        {
            continue;
        }
        let mut urls: Vec<String> = Vec::new();
        for url in [&a.full_url, &a.url, &a.thumb_url].into_iter().flatten() {
            if !urls.contains(url) {
                urls.push(url.clone());
            }
        }
        if !urls.is_empty() {
            q.backlog.push_back(Photo {
                conv: conv.clone(),
                msg: msg.clone(),
                urls,
            });
        }
    }
}

/// Starts reading `bytes`. A reduced picture too small to be read gives no words, so that the
/// full one is still read later.
fn start(
    ctx: &Context,
    engine: Arc<dyn zalor_ocr::Engine>,
    bytes: Arc<[u8]>,
    (conv, msg, full): (ConvId, MsgId, bool),
    background: bool,
) -> Reading {
    let load = move || {
        let picture = crate::picture::decode(&bytes).ok()?.to_rgba8();
        let small = !full && picture.width().max(picture.height()) < MIN_REDUCED_SIDE;
        Some(if small { Vec::new() } else { vec![picture] })
    };
    Reading {
        conv,
        msg,
        full,
        background,
        job: Job::start(ctx, engine, load),
    }
}

/// Once a frame: hands what was read to the model and starts what is next. Returns the command
/// to ask the device for a photo.
pub(crate) fn tick(ctx: &Context, state: &mut State) -> Option<Command> {
    if !state.photo_search_on() {
        clear(ctx);
        return None;
    }
    let engine = engine(ctx)?;
    let (now, input) = ctx.input(|i| {
        (
            i.time,
            !i.events.is_empty() || i.pointer.is_moving() || i.pointer.any_down(),
        )
    });
    let shared = queue(ctx);
    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let q = &mut *guard;
    if input || q.looked.is_none() && q.last_input == 0.0 {
        q.last_input = now;
    }
    let held = paused(ctx) || crate::media::autoplay::restricted();
    let away = now - q.last_input >= IDLE && !held;
    // The user is back: the background work gives way, and takes the photo up again later.
    if !away && q.reading.as_ref().is_some_and(|r| r.background) {
        q.reading = None;
    }
    if let Some(reading) = &q.reading {
        let done = reading.job.poll(ctx)?;
        match done {
            Ok(pages) => {
                let words = text_of(&pages);
                state.add_photo_text(&reading.conv, &reading.msg, &words, reading.full);
            }
            Err(_) => {
                q.tried.insert((reading.conv.clone(), reading.msg.clone()));
            }
        }
        if reading.background {
            q.rest_until = now + REST;
        }
        q.reading = None;
    }
    if let Some((asked, found)) = state.take_local_photo()
        && q.asked.as_ref().is_some_and(|p| p.urls[0] == asked)
        && let Some(photo) = q.asked.take()
    {
        match found {
            Some((url, bytes)) => {
                let full = photo.urls.len() == 1 || photo.urls.last() != Some(&url);
                if away && state.wants_photo_text(&photo.conv, &photo.msg, full) {
                    let of = (photo.conv, photo.msg, full);
                    q.reading = Some(start(ctx, engine, bytes.into(), of, true));
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                return None;
            }
            None => {
                q.tried.insert((photo.conv, photo.msg));
            }
        }
    }
    // What was just shown comes first.
    while let Some((url, bytes)) = q.waiting.pop_front() {
        let Some(of) = wanted(state, &url) else {
            continue;
        };
        q.reading = Some(start(ctx, engine, bytes, of, false));
        ctx.request_repaint_after(Duration::from_millis(100));
        return None;
    }
    if held {
        return None;
    }
    let due = q.looked.is_none_or(|at| now - at >= AGAIN);
    if due && q.unscanned.is_empty() && q.backlog.is_empty() && q.asked.is_none() {
        q.looked = Some(now);
        q.unscanned = state.conversations().map(|c| c.id.clone()).collect();
        q.unscanned.reverse();
    }
    let working = !q.unscanned.is_empty() || !q.backlog.is_empty();
    if !away {
        if working {
            let wait = (IDLE - (now - q.last_input)).max(0.5);
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
        return None;
    }
    // One conversation a frame: the work of a frame does not grow with the account.
    if let Some(conv) = q.unscanned.pop() {
        scan(state, &conv, q);
        ctx.request_repaint_after(Duration::from_millis(50));
        return None;
    }
    if q.asked.is_some() {
        return None;
    }
    if now < q.rest_until {
        ctx.request_repaint_after(Duration::from_secs_f64(q.rest_until - now));
        return None;
    }
    let photo = q.backlog.pop_front()?;
    let command = Command::ReadLocalPhoto {
        urls: photo.urls.clone(),
    };
    q.asked = Some(photo);
    Some(command)
}
