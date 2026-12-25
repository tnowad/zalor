//! What one frame costs with 2,000 chats, for slow devices.
//!
//! The reports are read as instruction counts, which do not depend on how busy the machine is:
//! `valgrind --tool=callgrind --collect-atstart=no --toggle-collect='*slow_tests::measured*'
//! --dump-after='*slow_tests::measured*' <test binary> --ignored --exact <name>`, with one dump
//! per measured step, in the order the names are printed.

use std::sync::mpsc;
use std::time::Instant;

use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation,
    ConversationKind, IncomingMessage, MessageBody, MsgId, Preview, Profile, Timestamp, UserId,
};

use super::perf_tests::Bench;
use crate::model::{ModelOptions, SharedModel};

const CHATS: usize = 2000;

fn conv(i: usize) -> ConvId {
    ConvId::new(format!("{}:{i}", if i % 4 == 0 { "g" } else { "u" }))
}

fn message(i: usize, pictures: bool) -> IncomingMessage {
    let body = if pictures && i % 2 == 0 {
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: 1200,
                height: 900,
            },
            name: format!("photo-{i}.jpg"),
            size: 200_000,
            url: Some(format!("https://photo.zdn.vn/{i}.jpg")),
            ..Attachment::default()
        })
    } else if i % 3 == 0 {
        MessageBody::Text(format!(
            "Tin nhắn dài số {i}: Tiếng Việt có dấu ổ ạ ữ, một đoạn văn bản đủ dài để phải \
             xuống dòng trong bong bóng tin nhắn khi cửa sổ hẹp. Thêm vài chữ nữa cho chắc."
        ))
    } else {
        MessageBody::Text(format!("Tin nhắn {i} ổ ạ ữ"))
    };
    let n = i64::try_from(i).unwrap();
    IncomingMessage {
        server_id: MsgId::new(format!("{}", 1_000_000 + i)),
        local_id: None,
        sender: UserId::new(if i % 3 == 0 { "me" } else { "u1" }),
        ts: Timestamp(1_700_000_000_000 + n * 120_000),
        body,
        reactions: zalor_model::Reactions::default(),
    }
}

fn model() -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let options = ModelOptions {
        auto_start_login: false,
        ..ModelOptions::default()
    };
    let model = SharedModel::new(Box::new(tx), &options);
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ProfilesLoaded(
            (0..5000)
                .map(|i| Profile {
                    user_id: UserId::new(format!("u{i}")),
                    display_name: format!("Người dùng số {i} Nguyễn"),
                    avatar_url: Some(format!("https://ava.zdn.vn/{i}.jpg")),
                })
                .collect(),
        ));
        core.apply(ClientEvent::ConversationsLoaded(
            (0..CHATS)
                .map(|i| {
                    let kind = if i % 4 == 0 {
                        ConversationKind::Group { member_count: 100 }
                    } else {
                        ConversationKind::Direct {
                            peer: UserId::new(format!("u{i}")),
                        }
                    };
                    let mut c = Conversation::new(conv(i), kind, format!("Chat số {i} Gia Đình"));
                    c.unread = u32::from(i % 7 == 0);
                    c.avatar_url = Some(format!("https://ava.zdn.vn/{i}.jpg"));
                    c.last_activity =
                        Timestamp(1_700_000_000_000 - i64::try_from(i).unwrap() * 1000);
                    c.last_message = Some(Preview {
                        sender: UserId::new("u1"),
                        text: format!("tin nhắn cuối cùng {i} 😀"),
                        ts: c.last_activity,
                    });
                    c
                })
                .collect(),
        ));
        for i in 1..30 {
            core.apply(ClientEvent::HistoryLoaded {
                conv: conv(i),
                messages: (0..200).map(|n| message(i * 1000 + n, i == 1)).collect(),
                has_older: true,
            });
        }
    }
    (model, commands)
}

/// What `callgrind` counts.
#[inline(never)]
fn measured<R>(f: impl FnOnce() -> R) -> R {
    std::hint::black_box(f())
}

struct Slow {
    bench: Bench,
    commands: mpsc::Receiver<Command>,
    jpeg: Vec<u8>,
}

impl Slow {
    fn new(size: egui::Vec2) -> Self {
        let (model, commands) = model();
        let pixels = image::RgbImage::from_fn(640, 480, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8])
        });
        let mut jpeg = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        Self {
            // Before the first frame: the fonts and the theme.
            bench: measured(|| Bench::new(model, size)),
            commands,
            jpeg: jpeg.into_inner(),
        }
    }

    /// Answers what the frames asked to be fetched.
    fn serve(&mut self) {
        let model = self.bench.app.model().clone();
        let mut core = model.lock();
        while let Ok(command) = self.commands.try_recv() {
            if let Command::FetchMedia { url } = command {
                core.apply(ClientEvent::MediaLoaded {
                    url,
                    bytes: self.jpeg.clone().into(),
                });
            }
        }
    }

    /// One measured frame: layout and tessellation, what the UI thread does.
    fn step(&mut self, name: &str, events: Vec<egui::Event>) {
        self.serve();
        let start = Instant::now();
        measured(|| {
            let (output, _) = self.bench.run(events);
            let shapes = self.bench.ctx.tessellate(output.shapes, 1.0);
            std::hint::black_box(shapes);
        });
        eprintln!(
            "slow step {name}: {:.2} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }

    /// Unmeasured frames, with time for the decoders.
    fn rest(&mut self, frames: usize) {
        for _ in 0..frames {
            self.serve();
            self.bench.run(Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
    }

    fn open(&mut self, i: usize) {
        let model = self.bench.app.model().clone();
        let mut core = model.lock();
        let open = core.state_mut().open_conversation(&conv(i));
        core.dispatch_all(open);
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
#[ignore = "a report for callgrind"]
fn slow_phone() {
    run(egui::vec2(360.0, 760.0));
}

#[test]
#[ignore = "a report for callgrind"]
fn slow_laptop() {
    run(egui::vec2(1366.0, 768.0));
}

fn run(size: egui::Vec2) {
    let mut slow = Slow::new(size);
    if std::env::var_os("ZALOR_SLOW_LIGHT").is_some() {
        crate::look::set_light(&slow.bench.ctx);
    }
    slow.step("first frame", Vec::new());
    slow.step("second frame", Vec::new());
    slow.rest(20);
    slow.step("idle list", Vec::new());
    let middle = egui::pos2(150.0, size.y / 2.0);
    for n in 0..4 {
        slow.step(&format!("list scroll {n}"), wheel(-600.0, middle));
    }
    // Open the chat with pictures.
    slow.open(1);
    slow.step("open chat", Vec::new());
    slow.step("open chat, next", Vec::new());
    slow.rest(30);
    let at = egui::pos2(size.x * 0.6, size.y / 2.0);
    for n in 0..10 {
        slow.step(&format!("picture scroll {n}"), wheel(500.0, at));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    slow.rest(20);
    for n in 0..4 {
        slow.step(&format!("typing {n}"), vec![egui::Event::Text("a".into())]);
    }
    for n in 2..6 {
        slow.open(n);
        slow.step(&format!("switch to {n}"), Vec::new());
        slow.step(&format!("switch to {n}, next"), Vec::new());
        slow.rest(5);
    }
}
