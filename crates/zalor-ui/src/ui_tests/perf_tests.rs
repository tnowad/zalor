//! Headless frame-time benchmarks: a [`UiApp`] over a large state (500 conversations, 10 000
//! messages in the open one, 500 profiles), drawn at several window widths without a window or
//! GPU. The thresholds are generous (debug builds, shared CI runners); they catch regressions
//! back to per-frame work that grows with the history, not small slowdowns.
//!
//! `cargo test -p zalor-ui --release perf_ -- --include-ignored --nocapture` prints the numbers.
//! The big-state test is `#[ignore]`d so a plain `cargo test` stays fast.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation,
    ConversationKind, IncomingMessage, MessageBody, MsgId, Preview, Profile, Timestamp, UserId,
};

use crate::app::UiApp;
use crate::model::{ModelOptions, SharedModel};

pub(crate) const CHATS: usize = 500;
pub(crate) const MESSAGES: usize = 10_000;

/// The open conversation of [`big_model`].
pub(crate) fn big_conv() -> ConvId {
    ConvId::new("g:0")
}

fn message(i: usize) -> IncomingMessage {
    let sender = match i % 5 {
        0 | 3 => "me".to_owned(),
        n => format!("u{n}"),
    };
    let body = match i % 50 {
        7 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: 1200,
                height: 900,
            },
            name: format!("photo-{i}.jpg"),
            size: 200_000,
            url: None,
            ..Attachment::default()
        }),
        13 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: format!("báo cáo {i}.pdf"),
            size: 3_000_000,
            url: None,
            ..Attachment::default()
        }),
        21 => MessageBody::Text(format!("xem https://example.com/{i} và www.zalor.test/{i}")),
        n if n % 3 == 0 => MessageBody::Text(format!(
            "Tin nhắn dài số {i}: Tiếng Việt có dấu ổ ạ ữ, một đoạn văn bản đủ dài để phải \
             xuống dòng trong bong bóng tin nhắn khi cửa sổ hẹp. Thêm vài chữ nữa cho chắc."
        )),
        _ => MessageBody::Text(format!("Tin nhắn {i} ổ ạ ữ")),
    };
    let i = i64::try_from(i).unwrap_or(i64::MAX);
    IncomingMessage {
        server_id: MsgId::new(format!("m{i}")),
        local_id: None,
        sender: UserId::new(sender),
        // Two minutes apart: runs, time separators and day separators all occur.
        ts: Timestamp(1_700_000_000_000 + i * 120_000),
        body,
        reactions: zalor_model::Reactions::default(),
    }
}

/// A signed-in model with [`CHATS`] conversations and [`MESSAGES`] messages in [`big_conv`],
/// which is open.
pub(crate) fn big_model() -> (SharedModel, mpsc::Receiver<Command>) {
    model_with(MESSAGES)
}

/// [`big_model`] with `messages` messages in the open conversation.
pub(crate) fn model_with(messages: usize) -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ProfilesLoaded(
            (0..CHATS)
                .map(|i| Profile {
                    user_id: UserId::new(format!("u{i}")),
                    display_name: format!("Người dùng số {i} Nguyễn"),
                    avatar_url: None,
                })
                .collect(),
        ));
        core.apply(ClientEvent::ConversationsLoaded(
            (0..CHATS)
                .map(|i| {
                    let kind = if i % 3 == 0 {
                        ConversationKind::Group { member_count: 12 }
                    } else {
                        ConversationKind::Direct {
                            peer: UserId::new(format!("u{i}")),
                        }
                    };
                    let mut c = Conversation::new(
                        ConvId::new(format!("{}:{i}", if i % 3 == 0 { "g" } else { "u" })),
                        kind,
                        format!("Cuộc trò chuyện {i} Gia Đình"),
                    );
                    c.unread = u32::try_from(i % 7).unwrap_or(0);
                    c.last_message = Some(Preview {
                        sender: UserId::new("u1"),
                        text: format!("tin nhắn cuối cùng {i}"),
                        ts: Timestamp(1_700_000_000_000 - i64::try_from(i).unwrap_or(0) * 60_000),
                    });
                    c
                })
                .collect(),
        ));
        let conv = big_conv();
        let open = core.state_mut().open_conversation(&conv);
        core.dispatch_all(open);
        core.apply(ClientEvent::HistoryLoaded {
            conv,
            messages: (0..messages).map(message).collect(),
            has_older: true,
        });
    }
    (model, commands)
}

/// Runs frames of a [`UiApp`] headless at a window size.
pub(crate) struct Bench {
    pub ctx: egui::Context,
    pub app: UiApp,
    pub size: egui::Vec2,
    time: f64,
}

impl Bench {
    pub fn new(model: SharedModel, size: egui::Vec2) -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        Self {
            ctx,
            app: UiApp::new(model),
            size,
            time: 0.0,
        }
    }

    /// One frame; returns its output and how long the whole egui pass took.
    pub fn run(&mut self, events: Vec<egui::Event>) -> (egui::FullOutput, Duration) {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.time),
            ..Default::default()
        };
        let start = Instant::now();
        let mut output = self.ctx.run_ui(input, |ui| self.app.draw(ui));
        let took = start.elapsed();
        // No renderer here; the fork asserts that texture deltas are consumed.
        output.textures_delta.clear();
        (output, took)
    }

    /// One frame; returns how long the whole egui pass took.
    pub fn frame(&mut self, events: Vec<egui::Event>) -> Duration {
        self.run(events).1
    }

    /// The window's size.
    pub fn size(&self) -> egui::Vec2 {
        self.size
    }

    /// Frames until the log has measured every row (it repaints until then), at most `max`.
    pub fn settle(&mut self, max: usize) {
        for _ in 0..max {
            let (output, _) = self.run(Vec::new());
            if !repaint_requested(&output) {
                return;
            }
        }
    }

    /// The median of `n` frames.
    pub fn median(
        &mut self,
        n: usize,
        mut events: impl FnMut(usize) -> Vec<egui::Event>,
    ) -> Duration {
        let mut times: Vec<Duration> = (0..n).map(|i| self.frame(events(i))).collect();
        times.sort_unstable();
        times[n / 2]
    }
}

/// Whether a frame asked for another one right away.
pub(crate) fn repaint_requested(output: &egui::FullOutput) -> bool {
    output
        .viewport_output
        .values()
        .any(|v| v.repaint_delay < Duration::from_secs(1))
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Generous limits: debug builds are 10-30× slower than release.
fn limit(release_ms: u64) -> Duration {
    Duration::from_millis(if cfg!(debug_assertions) {
        release_ms * 25
    } else {
        release_ms
    })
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
#[ignore = "~160 s in a debug build; run with `cargo test -p zalor-ui --release perf_ -- --include-ignored` (CI runs it with --ignored)"]
fn perf_frame_times_with_a_big_state() {
    let mut failures = Vec::new();
    for (label, size) in [
        ("wide 1920x1080", egui::vec2(1920.0, 1080.0)),
        ("medium 1000x700", egui::vec2(1000.0, 700.0)),
        ("narrow 480x800", egui::vec2(480.0, 800.0)),
    ] {
        let (model, _commands) = big_model();
        let mut bench = Bench::new(model, size);
        let first = bench.frame(Vec::new());
        // While rows are measured in the background, frames take up to the budget more.
        let measuring = bench.median(9, |_| Vec::new());
        bench.settle(10_000);
        let idle = bench.median(30, |_| Vec::new());
        let center = egui::pos2(size.x * 0.75, size.y / 2.0);
        let scrolling = bench.median(30, |i| {
            wheel(if i % 2 == 0 { 400.0 } else { -350.0 }, center)
        });
        // A new message rebuilds the per-row data once.
        let mut incoming = Vec::new();
        for n in 0..5 {
            bench
                .app
                .model()
                .lock()
                .apply(ClientEvent::MessageReceived {
                    conv: big_conv(),
                    message: message(MESSAGES + n),
                });
            incoming.push(bench.frame(Vec::new()));
        }
        incoming.sort_unstable();
        let incoming = incoming[2];
        eprintln!(
            "perf {label}: first frame {:.2} ms, measuring frame {:.2} ms, idle frame {:.3} ms, \
             scrolling frame {:.3} ms, new-message frame {:.3} ms",
            ms(first),
            ms(measuring),
            ms(idle),
            ms(scrolling),
            ms(incoming)
        );
        if incoming > limit(15) {
            failures.push(format!("{label}: new-message frame took {incoming:?}"));
        }
        if measuring > limit(12) {
            failures.push(format!("{label}: measuring frame took {measuring:?}"));
        }
        if idle > limit(8) {
            failures.push(format!("{label}: idle frame took {idle:?}"));
        }
        if scrolling > limit(12) {
            failures.push(format!("{label}: scrolling frame took {scrolling:?}"));
        }
        if first > limit(250) {
            failures.push(format!("{label}: first frame took {first:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Once the log has measured its rows, an idle window asks for no frames: repaints come only
/// from events.
#[test]
fn perf_idle_window_does_not_repaint() {
    let (model, _commands) = model_with(1_000);
    let mut bench = Bench::new(model, egui::vec2(1280.0, 800.0));
    // Debug builds measure only a few rows per frame: a shorter history settles sooner.
    bench.settle(5_000);
    for _ in 0..3 {
        let (output, _) = bench.run(Vec::new());
        assert!(
            !repaint_requested(&output),
            "an idle frame asked for another: {:?}",
            output
                .viewport_output
                .values()
                .map(|v| v.repaint_delay)
                .collect::<Vec<_>>()
        );
    }
}
