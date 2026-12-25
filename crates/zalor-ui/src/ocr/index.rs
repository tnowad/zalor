//! Search by the words in photos, when the user turned it on: the photos the app shows are read
//! one at a time, and the model keeps the words ([`zalor_model::PhotoText`]). Nothing is
//! fetched for this: only pictures that were loaded to be shown.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Context, Id};
use zalor_model::{ConvId, MessageBody, MsgId, State};

use super::{Job, engine, text_of};

/// Pictures waiting to be read, and their bytes together. More than that are left for the next
/// time they are shown.
const WAITING: usize = 16;
const WAITING_BYTES: usize = 24 * 1024 * 1024;

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(String, Arc<[u8]>)>,
    reading: Option<(ConvId, MsgId, Job)>,
}

type Shared = Arc<Mutex<Queue>>;

fn id() -> Id {
    Id::unique("zalor-ocr-index")
}

fn queue(ctx: &Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(id()).clone())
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

/// The message that shows the picture at `url` and whose words are wanted.
fn wanted(state: &State, url: &str) -> Option<(ConvId, MsgId)> {
    let shows = |body: &MessageBody| match body {
        MessageBody::Attachment(a) => [&a.url, &a.full_url]
            .into_iter()
            .any(|u| u.as_deref() == Some(url)),
        _ => false,
    };
    state.conversations().find_map(|c| {
        let found = state.messages(&c.id)?.iter().find(|m| shows(&m.body))?;
        let msg = found.server_id.clone()?;
        state
            .wants_photo_text(&c.id, &msg)
            .then(|| (c.id.clone(), msg))
    })
}

/// Once a frame: hands what was read to the model and starts the next picture.
pub(crate) fn tick(ctx: &Context, state: &mut State) {
    if !state.photo_search_on() {
        clear(ctx);
        return;
    }
    let Some(engine) = engine(ctx) else {
        return;
    };
    let shared = queue(ctx);
    let mut q = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((conv, msg, job)) = &q.reading {
        let Some(done) = job.poll(ctx) else {
            return;
        };
        // One that failed is tried again when the picture is next shown.
        if let Ok(pages) = done {
            state.add_photo_text(conv, msg, &text_of(&pages));
        }
        q.reading = None;
    }
    while let Some((url, bytes)) = q.waiting.pop_front() {
        let Some((conv, msg)) = wanted(state, &url) else {
            continue;
        };
        let load = move || Some(vec![crate::picture::decode(&bytes).ok()?.to_rgba8()]);
        q.reading = Some((conv, msg, Job::start(ctx, engine, load)));
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
}
