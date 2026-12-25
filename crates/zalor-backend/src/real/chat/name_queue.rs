//! Names of senders nobody knows yet, asked together. After a long time offline the queue
//! brings hundreds of messages at once: one request each, all at the same moment, becomes one
//! per [`MOST`] people, one after another. The messages themselves do not wait.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::history::look_up_users;
use crate::real::Live;
use zalo_client::Transport;

/// How long the first of them waits for more.
const GATHER: Duration = Duration::from_millis(100);
/// The most people of one request, as for renewing avatars.
const MOST: usize = 100;

#[derive(Default)]
pub(in crate::real) struct NameQueue {
    waiting: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    users: Vec<String>,
    /// A task is taking them.
    taken_care_of: bool,
}

/// Looks up the name of `uid`, unless it is known or was asked for.
pub(in crate::real) fn want<T: Transport + 'static>(live: &Arc<Live<T>>, uid: &str) {
    let (users, _) = live.names().take_missing([uid], []);
    if users.is_empty() {
        return;
    }
    let mut waiting = lock(&live.name_queue);
    waiting.users.extend(users);
    if std::mem::replace(&mut waiting.taken_care_of, true) {
        return;
    }
    drop(waiting);
    let live = live.clone();
    tokio::spawn(async move {
        tokio::time::sleep(GATHER).await;
        loop {
            let batch: Vec<String> = {
                let mut waiting = lock(&live.name_queue);
                if waiting.users.is_empty() {
                    waiting.taken_care_of = false;
                    return;
                }
                let n = waiting.users.len().min(MOST);
                waiting.users.drain(..n).collect()
            };
            look_up_users(&live, &batch).await;
        }
    });
}

fn lock(queue: &NameQueue) -> std::sync::MutexGuard<'_, Waiting> {
    queue.waiting.lock().unwrap_or_else(PoisonError::into_inner)
}
