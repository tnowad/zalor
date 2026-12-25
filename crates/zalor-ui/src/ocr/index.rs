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
    /// The one of them that is a reduced picture.
    thumb: Option<String>,
}

impl Photo {
    /// Whether the words read from `url` are the best there will be: a thumbnail's are not,
    /// unless the message has nothing else.
    fn full(&self, url: &str) -> bool {
        self.urls.len() == 1 || self.thumb.as_deref() != Some(url)
    }
}

struct Reading {
    conv: ConvId,
    msg: MsgId,
    full: bool,
    /// Started by the background work: given up when the user comes back, and taken up again
    /// later.
    background: Option<Photo>,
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
        + usize::from(q.reading.as_ref().is_some_and(|r| r.background.is_some()));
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

/// The words were deleted: stops the work, and the background work does not read the photos
/// loaded now again.
pub(crate) fn forget(ctx: &Context, state: &State) {
    let loaded = state.conversations().flat_map(|c| {
        state
            .messages(&c.id)
            .into_iter()
            .flat_map(zalor_model::MessageWindow::iter)
            .filter_map(|m| {
                let MessageBody::Attachment(a) = &m.body else {
                    return None;
                };
                matches!(a.kind, AttachmentKind::Image { .. })
                    .then(|| m.server_id.clone().map(|msg| (c.id.clone(), msg)))?
            })
    });
    let shared = queue(ctx);
    let mut q = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let mut tried = std::mem::take(&mut q.tried);
    tried.extend(loaded);
    *q = Queue {
        tried,
        ..Queue::default()
    };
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
        // Not read yet, or only from a thumbnail: then only a better picture will do.
        if !matches!(a.kind, AttachmentKind::Image { .. })
            || !state.wants_photo_text(conv, msg, true)
            || q.tried.contains(&(conv.clone(), msg.clone()))
        {
            continue;
        }
        let unread = state.wants_photo_text(conv, msg, false);
        let thumb = a.thumb_url.as_ref();
        let mut urls: Vec<String> = Vec::new();
        for url in [&a.full_url, &a.url, &a.thumb_url].into_iter().flatten() {
            if !urls.contains(url) && (unread || Some(url) != thumb) {
                urls.push(url.clone());
            }
        }
        if !urls.is_empty() {
            q.backlog.push_back(Photo {
                conv: conv.clone(),
                msg: msg.clone(),
                urls,
                thumb: a.thumb_url.clone(),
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
    background: Option<Photo>,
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

/// Takes what was read once it is there, or gives a background reading up when the user is
/// back. Says whether something else may be read now.
fn take_read(ctx: &Context, state: &mut State, q: &mut Queue, away: bool, now: f64) -> bool {
    if !away
        && q.reading.as_ref().is_some_and(|r| r.background.is_some())
        && let Some(photo) = q.reading.take().and_then(|r| r.background)
    {
        q.backlog.push_front(photo);
    }
    if let Some(reading) = &q.reading {
        let Some(done) = reading.job.poll(ctx) else {
            return false;
        };
        match done {
            Ok(pages) => {
                state.add_photo_text(&reading.conv, &reading.msg, &text_of(&pages), reading.full);
            }
            Err(_) => {
                q.tried.insert((reading.conv.clone(), reading.msg.clone()));
            }
        }
        if reading.background.is_some() {
            q.rest_until = now + REST;
        }
        q.reading = None;
    }
    true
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
    if !take_read(ctx, state, q, away, now) {
        return None;
    }
    if let Some((asked, found)) = state.take_local_photo()
        && q.asked.as_ref().is_some_and(|p| p.urls[0] == asked)
        && let Some(photo) = q.asked.take()
    {
        match found {
            Some((url, bytes)) => {
                let full = photo.full(&url);
                if away && state.wants_photo_text(&photo.conv, &photo.msg, full) {
                    let of = (photo.conv.clone(), photo.msg.clone(), full);
                    q.reading = Some(start(ctx, engine, bytes.into(), of, Some(photo)));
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
        q.reading = Some(start(ctx, engine, bytes, of, None));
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

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, Attachment, ClientEvent, Conversation, ConversationKind, IncomingMessage,
        Reactions, Timestamp, UserId,
    };

    use super::*;

    const FULL: &str = "https://p.zdn.vn/full.jpg";
    const SMALL: &str = "https://p.zdn.vn/small.jpg";

    /// One chat with one photo, with photo search on.
    fn state(thumb: Option<&str>) -> (State, ConvId, MsgId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("a");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation {
            id: conv.clone(),
            kind: ConversationKind::Direct {
                peer: UserId::new("a"),
            },
            name: "An".into(),
            avatar_url: None,
            last_message: None,
            last_activity: Timestamp(1_000),
            unread: 0,
            marked_unread: false,
            pin_ts: None,
            tab: zalor_model::ChatTab::default(),
            top_members: Vec::new(),
            stranger: false,
            special: zalor_model::SpecialChat::None,
            rev: 0,
        }]));
        let msg = MsgId::new("10");
        s.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: IncomingMessage {
                server_id: msg.clone(),
                local_id: None,
                sender: UserId::new("a"),
                ts: Timestamp(1_000),
                body: MessageBody::Attachment(Attachment {
                    kind: AttachmentKind::Image {
                        width: 10,
                        height: 10,
                    },
                    name: String::new(),
                    size: 0,
                    url: Some(FULL.into()),
                    thumb_url: thumb.map(Into::into),
                    full_url: None,
                    duration_ms: 0,
                    album: None,
                    folder: false,
                    urgency: None,
                }),
                reactions: Reactions::default(),
            },
        });
        s.set_photo_search(true);
        s.load_photo_texts(Vec::new());
        (s, conv, msg)
    }

    fn found(s: &State, conv: &ConvId) -> Vec<Vec<String>> {
        let mut q = Queue::default();
        scan(s, conv, &mut q);
        q.backlog.into_iter().map(|p| p.urls).collect()
    }

    #[test]
    fn words_from_a_thumbnail_are_read_again_from_the_full_picture_only() {
        let (mut s, conv, msg) = state(Some(SMALL));
        assert_eq!(found(&s, &conv), [vec![FULL.to_owned(), SMALL.to_owned()]]);
        s.add_photo_text(&conv, &msg, "x", false);
        assert_eq!(found(&s, &conv), [vec![FULL.to_owned()]]);
        s.add_photo_text(&conv, &msg, "x", true);
        assert!(found(&s, &conv).is_empty());
    }

    #[test]
    fn the_only_picture_of_a_message_is_not_a_reduced_one() {
        let (s, conv, msg) = state(None);
        let mut q = Queue::default();
        scan(&s, &conv, &mut q);
        let photo = q.backlog.pop_front().unwrap();
        assert!(photo.msg == msg && photo.full(FULL));
    }

    #[test]
    fn deleted_words_are_not_read_again_in_the_background() {
        let (mut s, conv, msg) = state(Some(SMALL));
        s.add_photo_text(&conv, &msg, "x", true);
        s.forget_photo_texts();
        let ctx = Context::default();
        forget(&ctx, &s);
        let shared = queue(&ctx);
        let mut q = shared.lock().unwrap();
        scan(&s, &conv, &mut q);
        assert!(q.backlog.is_empty());
    }
}
