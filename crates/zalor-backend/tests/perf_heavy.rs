//! A heavy account on generated data, measured without a window, a GPU or a network: 2 000
//! chats (every third a group of 500), 10 000 people, a cache with the messages of 1 000 chats,
//! one history of 50 000 messages and many pictures.
//!
//! `cargo test -p zalor-backend --release --test perf_heavy -- --ignored --nocapture`
//! prints the figures. Allocation counts repeat from run to run; wall times do not, so compare
//! medians of several runs made in one session.
#![allow(unsafe_code)] // the counting allocator

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use zalor_backend::cache;
use zalor_backend::cache::history::{History, Limits};
use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation,
    ConversationKind, HistoryOp, IncomingMessage, ListEvent, MessageBody, MsgId, Preview, Profile,
    Timestamp, UserId,
};
use zalor_ui::{ModelOptions, SharedModel, UiApp};

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);

// SAFETY: forwards to the system allocator; the counters do not touch the memory.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(layout.size() as u64, Relaxed);
        LIVE.fetch_add(layout.size() as u64, Relaxed);
        // SAFETY: the caller's contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as u64, Relaxed);
        // SAFETY: the caller's contract.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const CHATS: usize = 2_000;
const PEOPLE: usize = 10_000;
const CACHED_CHATS: usize = 1_000;
const PER_CHAT: usize = 68;
const HISTORY: usize = 50_000;

/// Runs `f` once and prints its wall time and what it allocated.
fn measure<R>(label: &str, f: impl FnOnce() -> R) -> R {
    let (allocs, bytes) = (ALLOCS.load(Relaxed), BYTES.load(Relaxed));
    let start = Instant::now();
    let out = f();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "PERF {label}: {ms:.3} ms, {} allocations, {} KiB allocated",
        ALLOCS.load(Relaxed) - allocs,
        (BYTES.load(Relaxed) - bytes) / 1024
    );
    out
}

fn chat_id(i: usize) -> ConvId {
    ConvId::new(format!(
        "{}:{i}",
        if i.is_multiple_of(3) { "g" } else { "u" }
    ))
}

fn message(n: usize, ts: i64) -> IncomingMessage {
    let body = match n % 20 {
        7 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: 1200,
                height: 900,
            },
            name: format!("photo-{n}.jpg"),
            size: 200_000,
            url: Some(format!("https://photo.invalid/{n}.jpg")),
            ..Attachment::default()
        }),
        _ => MessageBody::Text(format!(
            "Tin nhắn số {n}: Tiếng Việt có dấu, một đoạn văn bản đủ dài để xuống dòng."
        )),
    };
    IncomingMessage {
        server_id: MsgId::new(format!("m{n}")),
        local_id: None,
        sender: UserId::new(format!("u{}", n % 7 + 1)),
        ts: Timestamp(ts),
        body,
        reactions: zalor_model::Reactions::default(),
    }
}

/// The time of the newest message of chat `i`: chat 0 is the newest.
fn tip(i: usize) -> i64 {
    1_700_000_000_000 - i64::try_from(i).unwrap() * 3_600_000
}

fn model() -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel();
    let options = ModelOptions {
        auto_start_login: false,
        ..ModelOptions::default()
    };
    (SharedModel::new(Box::new(tx), &options), rx)
}

/// The heavy account, built the way events would build it, and saved as its chat cache.
fn write_cache(dir: &std::path::Path) -> PathBuf {
    let (model, _commands) = model();
    let mut core = model.lock();
    let state = core.state_mut();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    // As after a finished start: without it the restored chats are withheld.
    state.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    state.apply(ClientEvent::ProfilesLoaded(
        (0..PEOPLE)
            .map(|i| Profile {
                user_id: UserId::new(format!("u{i}")),
                display_name: format!("Người dùng số {i} Nguyễn"),
                avatar_url: Some(format!("https://ava.invalid/{i}.jpg")),
            })
            .collect(),
    ));
    state.apply(ClientEvent::ConversationsLoaded(
        (0..CHATS)
            .map(|i| {
                let kind = if i.is_multiple_of(3) {
                    ConversationKind::Group { member_count: 500 }
                } else {
                    ConversationKind::Direct {
                        peer: UserId::new(format!("u{i}")),
                    }
                };
                let mut c =
                    Conversation::new(chat_id(i), kind, format!("Cuộc trò chuyện {i} Gia Đình"));
                c.unread = u32::try_from(i % 7).unwrap();
                c.avatar_url = Some(format!("https://ava.invalid/c{i}.jpg"));
                c.last_activity = Timestamp(tip(i));
                c.last_message = Some(Preview {
                    sender: UserId::new("u1"),
                    text: format!("tin nhắn cuối cùng {i}"),
                    ts: Timestamp(tip(i)),
                });
                c
            })
            .collect(),
    ));
    for i in 0..CACHED_CHATS {
        state.apply(ClientEvent::HistoryLoaded {
            conv: chat_id(i),
            messages: (0..PER_CHAT)
                .map(|n| {
                    let back = i64::try_from(PER_CHAT - 1 - n).unwrap() * 1_000;
                    message(i * PER_CHAT + n, tip(i) - back)
                })
                .collect(),
            has_older: true,
        });
    }
    let snapshot = state.snapshot(PER_CHAT).unwrap();
    let path = cache::path_for(dir, "me").unwrap();
    cache::save(&path, &snapshot).unwrap();
    path
}

fn print_size(dir: &std::path::Path) {
    let all = files(dir);
    eprintln!(
        "PERF chat cache: {} KiB in {} files",
        all.values().map(|(_, len)| len).sum::<u64>() / 1024,
        all.len()
    );
}

/// One write of the background saver after one new message: what it allocates, and the longest
/// another thread (the UI) waits for the model meanwhile.
fn saver_write(model: &SharedModel, dir: &std::path::Path) {
    let live = LIVE.load(Relaxed);
    let saver =
        cache::CacheSaver::spawn(model.clone(), dir.to_owned(), Some("me".to_owned())).unwrap();
    // Its first write copies everything, as after a start; the first of all also starts the
    // message history with what is cached.
    let flush = saver.flusher();
    measure("cache saver: first write (starts the history)", || {
        flush.flush(Duration::from_secs(120));
    });
    eprintln!(
        "PERF memory: {} KiB held by the cache saver",
        LIVE.load(Relaxed).saturating_sub(live) / 1024
    );
    model.lock().apply(ClientEvent::MessageReceived {
        conv: chat_id(5),
        message: message(3_000_000, tip(0) + 100_000),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let probe = {
        let (model, stop) = (model.clone(), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut longest = Duration::ZERO;
            while !stop.load(Relaxed) {
                let start = Instant::now();
                drop(model.lock());
                longest = longest.max(start.elapsed());
                std::thread::sleep(Duration::from_micros(50));
            }
            longest
        })
    };
    std::thread::sleep(Duration::from_millis(20));
    // `finish` makes the saver write what changed, then stop.
    measure("cache saver: one write after one message", || {
        saver.finish();
    });
    stop.store(true, Relaxed);
    eprintln!(
        "PERF cache saver: the model was out of reach for {:.3} ms at most",
        probe.join().unwrap().as_secs_f64() * 1000.0
    );
}

/// The files of the cache, by path, with what tells a rewritten one apart and its size.
fn files(dir: &std::path::Path) -> std::collections::HashMap<PathBuf, (u64, u64)> {
    let mut found = std::collections::HashMap::new();
    let mut dirs = vec![dir.join("chat-cache")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                dirs.push(entry.path());
            } else {
                // Every write is a new file renamed over the old one.
                #[cfg(unix)]
                let id = std::os::unix::fs::MetadataExt::ino(&meta)
                    ^ u64::try_from(std::os::unix::fs::MetadataExt::mtime_nsec(&meta)).unwrap();
                #[cfg(not(unix))]
                let id = 0;
                found.insert(entry.path(), (id, meta.len()));
            }
        }
    }
    found
}

/// Runs `f`, has the saver write, and prints what it wrote.
fn written(label: &str, dir: &std::path::Path, saver: &cache::CacheFlush, f: impl FnOnce()) {
    let before = files(dir);
    f();
    let start = Instant::now();
    saver.flush(Duration::from_secs(60));
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let after = files(dir);
    let changed: Vec<u64> = after
        .iter()
        .filter(|(path, now)| before.get(*path) != Some(*now))
        .map(|(_, (_, len))| *len)
        .collect();
    eprintln!(
        "PERF written, {label}: {} bytes in {} file(s), {} removed, {ms:.3} ms",
        changed.iter().sum::<u64>(),
        changed.len(),
        before.keys().filter(|p| !after.contains_key(*p)).count()
    );
}

/// What the saver writes while `model` gets messages.
fn saver_writes(model: &SharedModel, dir: &std::path::Path) {
    let saver =
        cache::CacheSaver::spawn(model.clone(), dir.to_owned(), Some("me".to_owned())).unwrap();
    let flush = saver.flusher();
    written("first look after a start", dir, &flush, || {});
    let receive = |n: usize, chat: usize| {
        let ts = tip(0) + 200_000 + i64::try_from(n).unwrap();
        model
            .lock()
            .state_mut()
            .apply(ClientEvent::MessageReceived {
                conv: chat_id(chat),
                message: message(3_000_000 + n, ts),
            });
    };
    written("one message", dir, &flush, || receive(1, 5));
    written("one message to a chat without a file", dir, &flush, || {
        receive(2, CACHED_CHATS + 5);
    });
    written("1000 messages in one chat", dir, &flush, || {
        (0..1_000).for_each(|n| receive(100 + n, 5));
    });
    written("1000 messages over 200 chats", dir, &flush, || {
        (0..1_000).for_each(|n| receive(2_000 + n, n * 37 % 200));
    });
    written("ten idle minutes (300 looks)", dir, &flush, || {
        (0..300).for_each(|_| flush.flush(Duration::from_secs(60)));
    });
    saver.finish();
}

/// Drops the cache files' contents from the page cache (names and inodes stay in memory).
fn evict(dir: &std::path::Path) {
    for path in files(dir).keys() {
        let mut input = std::ffi::OsString::from("if=");
        input.push(path);
        let done = std::process::Command::new("dd")
            .arg(input)
            .args(["iflag=nocache", "count=0", "status=none"])
            .status();
        assert!(done.is_ok_and(|s| s.success()), "dd cannot evict");
    }
}

/// Start-up with the cache's contents out of the page cache (on Linux: `iflag=nocache` is GNU
/// dd's), and in it.
fn cold_and_warm(dir: &std::path::Path) {
    for round in 0..3 {
        for (kind, cold) in [("cold", true), ("warm", false)] {
            if cold && !cfg!(target_os = "linux") {
                continue;
            }
            if cold {
                // What was just written has to be on the disk to be dropped.
                assert!(std::process::Command::new("sync").status().is_ok());
                evict(dir);
            }
            let (model, _commands) = model();
            measure(&format!("start-up {round}: restore, {kind}"), || {
                cache::restore(&model, dir).unwrap()
            });
        }
    }
}

struct Frames {
    ctx: egui::Context,
    app: UiApp,
    size: egui::Vec2,
    time: f64,
}

impl Frames {
    fn new(model: SharedModel, size: egui::Vec2) -> Self {
        let ctx = egui::Context::default();
        zalor_ui::fonts::install(&ctx);
        zalor_ui::theme::apply(&ctx);
        Self {
            ctx,
            app: UiApp::new(model),
            size,
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.time),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| self.app.draw(ui));
        output.textures_delta.clear();
    }

    /// The median wall time and allocation count of `n` frames.
    fn median(&mut self, label: &str, n: usize, events: impl Fn(usize) -> Vec<egui::Event>) {
        let mut times = Vec::new();
        let mut allocs = Vec::new();
        for i in 0..n {
            let events = events(i);
            let before = ALLOCS.load(Relaxed);
            let start = Instant::now();
            self.frame(events);
            times.push(start.elapsed());
            allocs.push(ALLOCS.load(Relaxed) - before);
        }
        times.sort_unstable();
        allocs.sort_unstable();
        eprintln!(
            "PERF {label}: {:.3} ms, {} allocations (median of {n} frames)",
            times[n / 2].as_secs_f64() * 1000.0,
            allocs[n / 2]
        );
    }
}

fn wheel(delta: f32, at: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, delta),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
#[ignore = "a measurement; run with --release --ignored --nocapture"]
fn perf_heavy_account() {
    let dir = std::env::temp_dir().join(format!("zalor-perf-heavy-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    let path = write_cache(&dir);
    print_size(&dir);
    cold_and_warm(&dir);

    // ---- start-up -------------------------------------------------------------------------
    let live = LIVE.load(Relaxed);
    let (model, _commands) = model();
    measure("start-up: restore the cache", || {
        cache::restore(&model, &dir).unwrap()
    });
    eprintln!(
        "PERF memory: {} KiB held by the restored model",
        (LIVE.load(Relaxed) - live) / 1024
    );
    let size = egui::vec2(1280.0, 800.0);
    let mut frames = Frames::new(model.clone(), size);
    measure("start-up: first frame", || frames.frame(Vec::new()));
    for _ in 0..20 {
        frames.frame(Vec::new());
    }
    frames.median("idle frame, chat list", 31, |_| Vec::new());
    let list = egui::pos2(150.0, 400.0);
    frames.median("scrolling frame, chat list", 31, |i| {
        wheel(if i % 2 == 0 { -400.0 } else { 350.0 }, list)
    });

    // ---- opening a chat -------------------------------------------------------------------
    let conv = chat_id(3);
    measure("open a chat and draw it", || {
        {
            let mut core = model.lock();
            let commands = core.state_mut().open_conversation(&conv);
            core.dispatch_all(commands);
        }
        frames.frame(Vec::new());
    });
    for _ in 0..300 {
        frames.frame(Vec::new());
    }
    frames.median("idle frame, open chat", 31, |_| Vec::new());

    // ---- a burst --------------------------------------------------------------------------
    measure("burst: apply 1000 messages over 200 chats", || {
        for n in 0..1_000 {
            let ts = tip(0) + 1_000 + i64::try_from(n).unwrap();
            model.lock().apply(ClientEvent::MessageReceived {
                conv: chat_id(n * 37 % 200),
                message: message(1_000_000 + n, ts),
            });
        }
    });
    frames.median("frame after the burst", 5, |_| Vec::new());

    measure("burst: 1000 messages into the model state alone", || {
        for n in 0..1_000 {
            let ts = tip(0) + 5_000 + i64::try_from(n).unwrap();
            model
                .lock()
                .state_mut()
                .apply(ClientEvent::MessageReceived {
                    conv: chat_id(n * 37 % 200),
                    message: message(1_100_000 + n, ts),
                });
        }
    });

    measure("status(), the first after a change", || {
        model.lock().status()
    });
    measure("status(), which the UI asks for on every frame", || {
        model.lock().status()
    });

    // ---- search ---------------------------------------------------------------------------
    for query in ["nguyen", "so 1234", "khong co gi"] {
        let core = model.lock();
        measure(&format!("search {query:?}"), || {
            zalor_model::search::search(core.state(), query)
        });
    }

    // ---- the chat cache -------------------------------------------------------------------
    let snapshot = measure("cache: snapshot (holds the model lock)", || {
        model.lock().state().snapshot(PER_CHAT).unwrap()
    });
    measure("cache: write the whole folder", || {
        cache::save(&path, &snapshot).unwrap();
    });
    print_size(&dir);
    drop(snapshot);

    saver_write(&model, &dir);
    saver_writes(&model, &dir);

    // ---- a long history -------------------------------------------------------------------
    let big = chat_id(1);
    let history: Vec<IncomingMessage> = (0..HISTORY)
        .map(|n| message(2_000_000 + n, 1_000_000 + i64::try_from(n).unwrap()))
        .collect();
    measure("history: apply 50 000 messages", || {
        model.lock().apply(ClientEvent::HistoryLoaded {
            conv: big.clone(),
            messages: history,
            has_older: true,
        });
    });
    message_history(&dir);
    std::fs::remove_dir_all(dir).unwrap();
}

const STORED: usize = 100_000;

/// The message history on the device with 100 000 messages in one chat, and scrolling up
/// through it (docs/history.md).
#[allow(clippy::too_many_lines)] // One measurement after the other.
fn message_history(dir: &std::path::Path) {
    let history = History::open(dir, "history").unwrap();
    let conv = chat_id(1);
    let put = |n: usize| HistoryOp::Put {
        conv: conv.clone(),
        message: {
            let mut m = message(n, 1_000_000 + i64::try_from(n).unwrap());
            m.server_id = MsgId::new(format!("{}", 1_000_000 + n));
            Box::new(m)
        },
        ttl: 0,
        plain: false,
    };
    let ops: Vec<HistoryOp> = (0..STORED).map(put).collect();
    measure("stored history: first write of 100 000", || {
        history.apply(&ops).unwrap();
    });
    eprintln!("PERF stored history: {} KiB on disk", history.size() / 1024);
    measure("stored history: one new message (synced)", || {
        history.apply(&[put(STORED)]).unwrap();
    });
    measure("stored history: newest page", || {
        history.page(&conv, None, 50, 0).unwrap()
    });
    let middle = MsgId::new(format!("{}", 1_000_000 + STORED / 2));
    measure("stored history: a page from the middle", || {
        history.page(&conv, Some(&middle), 50, 0).unwrap()
    });
    measure("stored history: recall an old message", || {
        history
            .apply(&[HistoryOp::Recall {
                conv: conv.clone(),
                msg: MsgId::new("1000100"),
            }])
            .unwrap();
    });
    measure("stored history: search all of it", || {
        let mut found = 0;
        let _ = history
            .scan(0, |_, m, _| {
                found += usize::from(matches!(&m.body, MessageBody::Text(t) if t.contains("so 1")));
            })
            .unwrap();
        found
    });
    measure("stored history: start-up check of the limits", || {
        let _ = history.enforce(Limits::default(), 0).unwrap();
    });

    // Scrolled up to the oldest message: the window holds them all.
    let (model, _commands) = model();
    model
        .lock()
        .state_mut()
        .apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
    {
        let mut core = model.lock();
        let state = core.state_mut();
        state.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("u1"),
            },
            "Trò chuyện dài",
        )]));
        drop(state.open_conversation(&conv));
    }
    let mut frames = Frames::new(model.clone(), egui::vec2(1280.0, 800.0));
    frames.frame(Vec::new());
    let mut before = None;
    let mut loaded = 0;
    let live = || LIVE.load(Relaxed) / (1024 * 1024);
    let held_before = live();
    measure(
        "scroll up: page 100 000 messages into the window, 500 at a time",
        || {
            loop {
                let page = history.page(&conv, before.as_ref(), 500, 0).unwrap();
                before = page.messages.first().map(|m| m.server_id.clone());
                loaded += page.messages.len();
                let has_older = page.has_older;
                model.lock().apply(ClientEvent::LocalHistoryLoaded {
                    conv: conv.clone(),
                    messages: page.messages,
                    has_older,
                });
                if !has_older {
                    break;
                }
            }
        },
    );
    assert_eq!(loaded, STORED + 1);
    for _ in 0..30 {
        frames.frame(Vec::new());
    }
    let chat = egui::pos2(800.0, 400.0);
    frames.median("idle frame, 100 000 messages loaded", 31, |_| Vec::new());
    frames.median("scrolling up, 100 000 messages loaded", 31, |_| {
        wheel(400.0, chat)
    });
    let held = live();
    // Another chat is opened: the window goes back to its usual size.
    let other = chat_id(2);
    {
        let mut core = model.lock();
        let state = core.state_mut();
        state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            other.clone(),
            ConversationKind::Direct {
                peer: UserId::new("u2"),
            },
            "Khác",
        )]));
        drop(state.open_conversation(&other));
    }
    for _ in 0..3 {
        frames.frame(Vec::new());
    }
    eprintln!(
        "PERF memory: {held_before} MiB before, {held} MiB with 100 000 loaded, {} MiB after leaving",
        live()
    );
}
