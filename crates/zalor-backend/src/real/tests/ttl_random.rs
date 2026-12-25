//! Random orders of send, cancel, delete, change of time, answer, reconnect and restart around
//! the wait for a disappearing time: nothing is sent twice or after it was taken back, each
//! chat keeps its order, and nothing waits for ever.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use zalo_client::api::vanish::{GetAutoDeleteConvers, UpdateAutoDeleteConvers};
use zalo_client::http::TransportError;
use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{LocalId, VanishCommand};

use super::outbox::{acks, offline, online, say};
use super::*;

const HOUR: i64 = 3_600_000;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// What the run has seen over every start of the app.
#[derive(Default)]
struct Run {
    /// Every text asked of the server, in order.
    sent: Vec<String>,
    /// How many of this start's requests are in `sent`.
    seen: usize,
    /// Texts taken back before they were asked of the server.
    taken_back: HashSet<String>,
}

impl Run {
    fn look(&mut self, h: &Harness) {
        let new = super::outbox::sent(h);
        self.sent.extend(new[self.seen..].iter().cloned());
        self.seen = new.len();
    }
}

/// Lets the app run for `ms`.
fn pump(h: &mut Harness, ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        let Ok(event) = h.events.recv_timeout(left) else {
            return;
        };
        h.seen.push(event.clone());
        for command in h.state.apply(event) {
            h.send(command);
        }
    }
}

/// The queued entries: id, chat, text and state.
fn queued(h: &Harness) -> Vec<(LocalId, ConvId, String, OutboxState)> {
    h.state
        .outbox()
        .iter()
        .filter_map(|e| {
            let text = e.editable.as_ref()?.0.text.clone();
            Some((e.id()?, e.conv.clone(), text, e.state.clone()))
        })
        .collect()
}

/// Lets the app run until nothing of `chat` waits to be sent by itself: the delete has then
/// reached the backend.
fn stopped(h: &mut Harness, chat: &ConvId) {
    let deadline = Instant::now() + WAIT;
    while queued(h).iter().any(|e| {
        e.1 == *chat
            && matches!(
                e.3,
                OutboxState::Waiting | OutboxState::Held | OutboxState::AskTime(_)
            )
    }) {
        assert!(
            Instant::now() < deadline,
            "a deleted chat's message still waits"
        );
        pump(h, 5);
    }
}

fn start(readable: &Arc<AtomicBool>, files: Vec<(String, Vec<u8>)>) -> Harness {
    let readable = readable.clone();
    offline(
        |root| {
            std::fs::write(root.join(SHORT_TTL_WAIT), b"").unwrap();
            super::vanish_send::write_cache(root, HOUR);
            std::fs::create_dir_all(root.join("outbox")).unwrap();
            for (name, bytes) in files {
                std::fs::write(root.join("outbox").join(name), bytes).unwrap();
            }
        },
        move |http| {
            acks(http);
            http.route(&url::<GetAutoDeleteConvers>(), move |_| {
                if readable.load(Ordering::SeqCst) {
                    Ok(reply(encrypted(&json!({"convers": []}))))
                } else {
                    Err(TransportError::Timeout)
                }
            });
            http.route(&url::<UpdateAutoDeleteConvers>(), |_| {
                Err(TransportError::Timeout)
            });
        },
    )
}

/// Quits the app as it is and starts it again over its files.
fn restart(mut h: Harness, readable: &Arc<AtomicBool>, run: &mut Run) -> Harness {
    let dir = std::mem::replace(&mut h.dir, TempDir::new("zalor-gone"));
    run.look(&h);
    let http = h.http.clone();
    drop(h);
    // What left while it was closing.
    let all: Vec<String> = http
        .requests()
        .iter()
        .filter(|r| r.url.path().contains("/sms"))
        .map(|r| params(r)["message"].as_str().unwrap().to_owned())
        .collect();
    run.sent
        .extend(all[run.seen.min(all.len())..].iter().cloned());
    run.seen = 0;
    let files = std::fs::read_dir(dir.path().join("outbox"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            (e.path().extension().is_some_and(|x| x == "json"))
                .then(|| (name, std::fs::read(e.path()).unwrap_or_default()))
        })
        .collect();
    start(readable, files)
}

#[allow(clippy::too_many_lines)] // one arm for each thing that can happen
fn one_run(seed: u64) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let readable = Arc::new(AtomicBool::new(false));
    let mut run = Run::default();
    let mut h = start(&readable, Vec::new());
    let mut conn = online(&mut h);
    let mut log = Vec::new();
    let mut next = 0;
    for _ in 0..30 {
        let chat = if rng.below(4) == 0 { g1() } else { u3() };
        match rng.below(12) {
            0..=3 => {
                if h.state.conversations().any(|c| c.id == chat) {
                    next += 1;
                    let group = if chat == g1() { "g" } else { "u" };
                    say(&mut h, &chat, &format!("{group}{next}"));
                    log.push(format!("say {group}{next}"));
                }
            }
            4 => {
                let entries = queued(&h);
                if !entries.is_empty() {
                    let (id, _, text, state) = entries[rng.below(entries.len())].clone();
                    if state != OutboxState::Sending {
                        h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
                        pump(&mut h, 30);
                        run.look(&h);
                        let gone = !queued(&h).iter().any(|e| e.0 == id);
                        if gone && !run.sent.contains(&text) {
                            log.push(format!("cancel {text}"));
                            run.taken_back.insert(text);
                        }
                    }
                }
            }
            5 => {
                if rng.below(3) == 0
                    && let Some(command) = h.state.delete_conversation(&chat)
                {
                    run.look(&h);
                    let waiting = queued(&h)
                        .into_iter()
                        .filter(|e| e.1 == chat && e.3 != OutboxState::Sending);
                    let waiting: Vec<String> = waiting.map(|e| e.2).collect();
                    h.send(command);
                    stopped(&mut h, &chat);
                    run.look(&h);
                    // The view was behind: what the backend had already picked to send when
                    // the delete reached it still goes. Only what it stopped is taken back.
                    for (_, _, text, state) in queued(&h) {
                        if matches!(state, OutboxState::Failed(_))
                            && waiting.contains(&text)
                            && !run.sent.contains(&text)
                        {
                            run.taken_back.insert(text);
                        }
                    }
                    log.push(format!("delete {chat}"));
                }
            }
            6 => {
                let ttl_ms = if rng.below(2) == 0 { HOUR } else { 0 };
                h.send(Command::Vanish(VanishCommand::Set { conv: chat, ttl_ms }));
                log.push(format!("change {ttl_ms}"));
            }
            7 => {
                let now = !readable.load(Ordering::SeqCst);
                readable.store(now, Ordering::SeqCst);
                log.push(format!("list readable {now}"));
            }
            8 => {
                let ttl = if rng.below(2) == 0 { HOUR } else { 0 };
                super::vanish_send::arrives(&mut h, &conn, ttl);
                log.push(format!("arrives {ttl}"));
            }
            9 => {
                let asks = queued(&h)
                    .into_iter()
                    .find(|e| matches!(e.3, OutboxState::AskTime(_)));
                if let Some((id, ..)) = asks
                    && let Some(command) = h.state.send_with_time(id, 0)
                {
                    h.send(command);
                    log.push("answer".to_owned());
                }
            }
            10 => {
                assert!(conn.close(1006, ""));
                conn = online_again(&mut h);
                log.push("reconnect".to_owned());
            }
            _ => {
                if rng.below(2) == 0 {
                    h = restart(h, &readable, &mut run);
                    conn = online(&mut h);
                    log.push("restart".to_owned());
                }
            }
        }
        pump(&mut h, if rng.below(3) == 0 { 0 } else { 15 });
        run.look(&h);
    }
    // The list can be read again: everything that was only waiting goes.
    readable.store(true, Ordering::SeqCst);
    assert!(conn.close(1006, ""));
    let _conn = online_again(&mut h);
    let deadline = Instant::now() + WAIT;
    loop {
        pump(&mut h, 50);
        run.look(&h);
        let stuck = queued(&h).into_iter().filter(|e| {
            matches!(
                e.3,
                OutboxState::Waiting
                    | OutboxState::Sending
                    | OutboxState::Deleting
                    | OutboxState::AskTime(_)
            )
        });
        let stuck: Vec<_> = stuck.map(|e| (e.2, e.3)).collect();
        if stuck.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "seed {seed}: stuck {stuck:?} after {log:#?}"
        );
    }
    let mut once = HashSet::new();
    let mut last = [0u32; 2];
    for text in &run.sent {
        assert!(
            once.insert(text),
            "seed {seed}: {text} twice after {log:#?}"
        );
        assert!(
            !run.taken_back.contains(text),
            "seed {seed}: {text} sent after it was taken back: {log:#?}"
        );
        let chat = usize::from(text.starts_with('g'));
        let n: u32 = text[1..].parse().unwrap();
        assert!(
            n > last[chat],
            "seed {seed}: {text} out of order after {log:#?}"
        );
        last[chat] = n;
    }
}

/// The connection after one was lost.
fn online_again(h: &mut Harness) -> ServerConn {
    pump(h, 1);
    let conn = h.accept();
    pump(h, 50);
    conn
}

#[test]
fn random_orders_never_send_twice_late_or_out_of_order() {
    for seed in 1..=12 {
        one_run(seed);
    }
}
