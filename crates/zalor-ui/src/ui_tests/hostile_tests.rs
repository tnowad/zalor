//! What arrives from others is drawn by the whole app: every kind of message, its strings and
//! numbers damaged and made huge, in the open chat, the chat list, the pinned bar and the info
//! panel. Fixed seed; `ZALOR_FUZZ_ROUNDS` runs it longer.

use std::sync::mpsc;

use crate::shell::PendingNotice;
use serde_json::Value;
use zalor_model::{
    Account, BankCard, CardAction, ClientEvent, ConvId, Conversation, ConversationKind,
    IncomingMessage, MessageBody, MsgId, Preview, Profile, QuickReply, Reactions, Template,
    TemplateButton, TemplateItem, TemplateKind, Timestamp, UserId, todo::Task, todo::TaskCard,
};

use super::perf_tests::Bench;
use crate::message_log::tests::every_body;
use crate::model::{ModelOptions, SharedModel};

struct Rand(u64);

impl Rand {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

const WORDS: &[&str] = &[
    "",
    " ",
    "0",
    "-1",
    "18446744073709551615",
    "1e308",
    "NaN",
    "chào",
    ":) /-heart :-((",
    "a\u{202e}b\u{2066}c\u{2069}",
    "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{1F1FB}\u{1F1F3}\u{1F3FD}",
    "#\u{FE0F}\u{20E3}",
    "\u{F0000}\u{F0001}",
    "\0\r\n\t",
    "http://",
    "https://a.test/é?q=%zz",
    "https://[::1]:x/",
    "tel:+",
    "zalor:greet",
    "@all",
    "%1$s {name} </>",
    "990101",
    "[Photo]",
    "data:,",
];

fn word(r: &mut Rand) -> String {
    let w = WORDS[r.below(WORDS.len())];
    match r.below(24) {
        0 => w.repeat(1 + r.below(3000)),
        1 => format!("{w}{}", "\u{301}".repeat(r.below(4000))),
        2 => format!("{w}{}{w}", "\n".repeat(r.below(3000))),
        3 => format!("{w}{}", "x".repeat(r.below(20_000))),
        _ => w.to_owned(),
    }
}

/// Damages the values of `v` in place; keys and shape mostly stay, so it still reads back.
fn damage(v: &mut Value, r: &mut Rand) {
    match v {
        Value::String(s) if r.below(3) == 0 => *s = word(r),
        Value::Number(_) if r.below(3) == 0 => {
            *v = match r.below(8) {
                0 => Value::from(u64::MAX),
                1 => Value::from(i64::MIN),
                2 => Value::from(i64::MAX),
                3 => Value::from(u32::MAX),
                4 => Value::from(-1),
                5 => Value::from(0),
                6 => Value::from(1.0e30),
                _ => Value::from(r.below(5000)),
            };
        }
        Value::Array(a) => {
            for item in a.iter_mut() {
                damage(item, r);
            }
            if let Some(first) = a.first().cloned()
                && r.below(6) == 0
            {
                a.resize(1 + r.below(200), first);
            }
        }
        Value::Object(o) => {
            for item in o.values_mut() {
                damage(item, r);
            }
        }
        _ => {}
    }
}

/// `body` with damaged values; the original when the damage no longer reads as a message.
fn damaged(body: &MessageBody, r: &mut Rand) -> MessageBody {
    for _ in 0..4 {
        let mut v = serde_json::to_value(body).unwrap();
        damage(&mut v, r);
        if let Ok(out) = serde_json::from_value(v) {
            return out;
        }
    }
    body.clone()
}

/// The kinds [`every_body`] leaves out.
fn cards() -> Vec<MessageBody> {
    let item = TemplateItem {
        title: "Tiêu đề".into(),
        description: "Mô tả".into(),
        thumb_url: Some("https://cdn.test/h.jpg".into()),
        url: Some("https://a.test/".into()),
        action: Some(CardAction::Send(vec!["/a".into()])),
    };
    let template = |kind| {
        MessageBody::Template(Box::new(Template {
            kind,
            header: Some(item.clone()),
            rows: vec![item.clone(), item.clone()],
            buttons: vec![TemplateButton {
                label: "Xem".into(),
                url: None,
                action: Some(CardAction::Call("0900".into())),
            }],
            avatar_url: Some("https://cdn.test/a.jpg".into()),
            preview: "Thẻ".into(),
            data_url: Some("https://card.example.com/x".into()),
            quick_replies: vec![QuickReply {
                title: "Có".into(),
                action: CardAction::Copy("a".into()),
            }],
        }))
    };
    vec![
        template(TemplateKind::OaList),
        template(TemplateKind::Ecard),
        template(TemplateKind::Widget),
        MessageBody::BankAccount(BankCard {
            bin: "970436".into(),
            bank_name: "Vietcombank".into(),
            account_number: "0123".into(),
            holder: "NGUYEN VAN A".into(),
        }),
        MessageBody::Task(Box::new(TaskCard {
            action: "todo.create".into(),
            task: Task {
                id: "1".into(),
                content: "Mua sữa".into(),
                due: Some(1_700_000_000_000),
                ..Task::default()
            },
            names: vec!["Lan".into()],
        })),
    ]
}

fn draw_round(seed: u64) {
    let mut r = Rand(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut bodies: Vec<MessageBody> = every_body().into_iter().map(|m| m.body).collect();
    bodies.extend(cards());
    let (tx, _commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    let conv = ConvId::new("g:0");
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("lan"),
            display_name: word(&mut r),
            avatar_url: None,
        }]));
        let chats = (0..12)
            .map(|i| {
                let kind = ConversationKind::Group {
                    member_count: u32::MAX,
                };
                let mut c = Conversation::new(ConvId::new(format!("g:{i}")), kind, word(&mut r));
                c.unread = u32::MAX;
                c.last_message = Some(Preview {
                    sender: UserId::new("lan"),
                    text: damaged(&bodies[r.below(bodies.len())], &mut r).preview_text(),
                    ts: Timestamp([0, -1, i64::MAX, i64::MIN, 1_700_000_000_000][r.below(5)]),
                });
                c
            })
            .collect();
        core.apply(ClientEvent::ConversationsLoaded(chats));
        let open = core.state_mut().open_conversation(&conv);
        core.dispatch_all(open);
        let start = r.below(bodies.len());
        let messages = (0..10)
            .map(|i| {
                let mut reactions = Reactions::default();
                if r.below(4) == 0 {
                    reactions.add(&word(&mut r), &UserId::new("lan"), u32::MAX);
                }
                IncomingMessage {
                    server_id: MsgId::new(format!("m{i}")),
                    local_id: None,
                    sender: UserId::new(if i % 3 == 0 { "me" } else { "lan" }),
                    ts: Timestamp(1_700_000_000_000 + i64::try_from(i).unwrap() * 60_000),
                    body: damaged(&bodies[(start + i) % bodies.len()], &mut r),
                    reactions,
                }
            })
            .collect();
        core.apply(ClientEvent::HistoryLoaded {
            conv,
            messages,
            has_older: false,
        });
    }
    let sizes = [egui::vec2(320.0, 568.0), egui::vec2(1280.0, 800.0)];
    let mut bench = Bench::new(model.clone(), sizes[r.below(2)]);
    bench.settle(3);
    // Then as it arrives while the app runs: notifications, the list's lines, reactions.
    for i in 0..6 {
        let conv = ConvId::new(format!("g:{}", r.below(4)));
        let msg = MsgId::new(format!("n{i}"));
        let body = damaged(&bodies[r.below(bodies.len())], &mut r);
        let mut core = model.lock();
        let message = IncomingMessage {
            server_id: msg.clone(),
            local_id: None,
            sender: UserId::new("lan"),
            ts: Timestamp([0, i64::MAX, i64::MIN, 1_800_000_000_000][r.below(4)]),
            body,
            reactions: Reactions::default(),
        };
        // What the desktop or phone notification of it would say.
        let notice = PendingNotice::check(core.state(), &conv, &message);
        core.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message,
        });
        if let Some(notice) = notice {
            let notice = notice.finish(core.state());
            assert!(!notice.preview.contains('\0'));
        }
        core.apply(ClientEvent::ReactionChanged {
            conv,
            msg,
            user: UserId::new("lan"),
            emoji: Some(word(&mut r)),
            action: None,
        });
    }
    bench.settle(3);
}

#[test]
fn damaged_messages_draw_everywhere() {
    let rounds = std::env::var("ZALOR_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6_u64);
    let skip = std::env::var("ZALOR_FUZZ_FROM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0_u64);
    for seed in skip..skip + rounds {
        if std::env::var_os("ZALOR_FUZZ_TRACE").is_some() {
            eprintln!("round {seed}");
        }
        draw_round(seed);
    }
}
