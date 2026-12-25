//! Frame times with a large account: 5000 chats, 500 of them groups.
//!
//! `cargo test -p zalor-ui --release scale_ -- --include-ignored --nocapture` prints them.
//! Nothing is judged here, since times depend on the machine.

use std::sync::mpsc;
use std::time::Instant;

use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage,
    MessageBody, MsgId, Preview, Profile, Timestamp, UserId,
};

use super::perf_tests::Bench;
use crate::model::{ModelOptions, SharedModel};

const CHATS: usize = 5000;
const GROUPS: usize = 500;
const PEOPLE: usize = 100_000;

fn conv(i: usize) -> ConvId {
    ConvId::new(format!("{}:{i}", if i < GROUPS { "g" } else { "u" }))
}

fn message(i: usize) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("{}", 1_000_000 + i)),
        local_id: None,
        sender: UserId::new(format!("{}", i % 1000)),
        ts: Timestamp(1_700_000_000_000 + i64::try_from(i).unwrap() * 1000),
        body: MessageBody::Text(format!("Tin nhắn thử số {i} ổ ạ ữ")),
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
            (0..PEOPLE)
                .map(|i| Profile {
                    user_id: UserId::new(format!("{i}")),
                    display_name: format!("Người dùng số {i} Nguyễn"),
                    avatar_url: None,
                })
                .collect(),
        ));
        core.apply(ClientEvent::ConversationsLoaded(
            (0..CHATS)
                .map(|i| {
                    let kind = if i < GROUPS {
                        ConversationKind::Group { member_count: 1000 }
                    } else {
                        ConversationKind::Direct {
                            peer: UserId::new(format!("{i}")),
                        }
                    };
                    let mut c = Conversation::new(conv(i), kind, format!("Chat số {i} Gia Đình"));
                    c.unread = u32::from(i % 7 == 0);
                    c.last_activity = Timestamp(1_600_000_000_000 + (i as i64 * 7919) % 5000);
                    c.last_message = Some(Preview {
                        sender: UserId::new("1"),
                        text: format!("tin nhắn cuối cùng {i}"),
                        ts: c.last_activity,
                    });
                    c
                })
                .collect(),
        ));
        let open = core.state_mut().open_conversation(&conv(0));
        core.dispatch_all(open);
        core.apply(ClientEvent::HistoryLoaded {
            conv: conv(0),
            messages: (0..500).map(message).collect(),
            has_older: true,
        });
    }
    (model, commands)
}

fn report(what: &str, took: std::time::Duration) {
    eprintln!("scale {what:<32} {:>9.3} ms", took.as_secs_f64() * 1000.0);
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
#[ignore = "a report for a release build"]
fn scale_frames() {
    for (label, size) in [
        ("desktop 1280x800", egui::vec2(1280.0, 800.0)),
        ("phone 360x800", egui::vec2(360.0, 800.0)),
    ] {
        eprintln!("scale --- {label}");
        let (model, _commands) = model();
        let mut bench = Bench::new(model, size);
        report("first frame", bench.frame(Vec::new()));
        bench.settle(2_000);
        report("idle frame", bench.median(60, |_| Vec::new()));
        let at = egui::pos2(150.0, size.y / 2.0);
        let scroll = bench.median(60, |i| wheel(if i % 2 == 0 { 400.0 } else { -350.0 }, at));
        report("scrolling frame", scroll);
        report(
            "typing frame",
            bench.median(40, |_| vec![egui::Event::Text("a".into())]),
        );
        let mut times = Vec::new();
        for n in 0..21 {
            let chat = conv((n * 911) % CHATS);
            let model = bench.app.model().clone();
            model
                .lock()
                .apply(ClientEvent::MessageReceived {
                    conv: chat,
                    message: message(10_000 + n),
                });
            times.push(bench.frame(Vec::new()));
        }
        times.sort_unstable();
        report("new message frame", times[10]);
        let mut times = Vec::new();
        for n in 0..21 {
            let start = Instant::now();
            {
                let model = bench.app.model().clone();
                let mut core = model.lock();
                let open = core.state_mut().open_conversation(&conv(1000 + n));
                core.dispatch_all(open);
            }
            bench.frame(Vec::new());
            times.push(start.elapsed());
        }
        times.sort_unstable();
        report("switching chat", times[10]);
        let start = Instant::now();
        for _ in 0..100 {
            std::hint::black_box(bench.app.model().lock().status());
        }
        report("status() x100, unchanged", start.elapsed());
    }
}
