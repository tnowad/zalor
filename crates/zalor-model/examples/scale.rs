//! Times the model on a made-up large account:
//! `cargo run --release -p zalor-model --example scale [chats] [messages]`.
//! Nothing here is checked (times depend on the machine); the guards that count work are in
//! `state/scale_tests.rs` and `tests/allocations.rs`.

use std::time::Instant;

use zalor_model::{
    Account, ChatTab, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage,
    MessageBody, MsgId, Preview, Reactions, Snapshot, State, Timestamp, UserId,
};

fn timed<R>(what: &str, f: impl FnOnce() -> R) -> R {
    let start = Instant::now();
    let out = f();
    println!(
        "{what:<44} {:>10.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    out
}

fn conv_id(i: usize, groups: usize) -> ConvId {
    if i < groups {
        ConvId::new(format!("g:{i}"))
    } else {
        ConvId::new(format!("u:{i}"))
    }
}

fn chats(n: usize, groups: usize) -> Vec<Conversation> {
    (0..n)
        .map(|i| {
            let kind = if i < groups {
                ConversationKind::Group { member_count: 1000 }
            } else {
                ConversationKind::Direct {
                    peer: UserId::new(format!("{i}")),
                }
            };
            let mut c = Conversation::new(conv_id(i, groups), kind, format!("Chat số {i}"));
            c.last_activity = Timestamp(i64::try_from((i * 7919) % n).unwrap() * 1000);
            c.last_message = Some(Preview {
                sender: UserId::new("1"),
                text: "hẹn gặp lại".into(),
                ts: c.last_activity,
            });
            c.pin_ts = (i % 700 == 0).then_some(i64::try_from(i).unwrap());
            c.unread = u32::from(i % 11 == 0);
            c
        })
        .collect()
}

fn message(i: usize) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("{}", 1_000_000 + i)),
        local_id: None,
        sender: UserId::new(format!("{}", i % 1000)),
        ts: Timestamp(10_000_000 + i64::try_from(i).unwrap() * 10),
        body: MessageBody::Text("một tin nhắn thử, không có gì đặc biệt".into()),
        reactions: Reactions::default(),
    }
}

fn signed_in() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s
}

/// Resident memory, where the system says.
fn memory(what: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    if let Some(line) = status.lines().find(|l| l.starts_with("VmRSS:")) {
        println!(
            "{what:<44} {:>10}",
            line.trim_start_matches("VmRSS:").trim()
        );
    }
}

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse().unwrap());
    let n: usize = args.next().unwrap_or(5000);
    let messages: usize = args.next().unwrap_or(100_000);
    let groups = n / 10;
    let mut s = signed_in();
    let list = chats(n, groups);
    memory("memory before the chats");
    timed("load the chat list", || {
        s.apply(ClientEvent::ConversationsLoaded(list.clone()));
    });
    timed("the same list again", || {
        s.apply(ClientEvent::ConversationsLoaded(list));
    });
    timed(&format!("receive {messages} messages"), || {
        for i in 0..messages {
            // A fixed scatter over the chats; some come in runs to one chat.
            let chat = ((i / 3) * 2_654_435_761) % n;
            s.apply(ClientEvent::MessageReceived {
                conv: conv_id(chat, groups),
                message: message(i),
            });
        }
    });
    memory("memory with them held");
    let busy = conv_id(0, groups);
    timed("1000 messages to the chat already on top", || {
        for i in 0..1000 {
            s.apply(ClientEvent::MessageReceived {
                conv: busy.clone(),
                message: message(messages + i),
            });
        }
    });
    let open: Vec<ConvId> = (0..200).map(|i| conv_id(i * 17 % n, groups)).collect();
    timed("open 200 chats", || {
        for c in &open {
            let _ = s.open_conversation(c);
        }
    });
    timed("chat list x100", || {
        for _ in 0..100 {
            std::hint::black_box(s.chat_list(ChatTab::Focused).len());
        }
    });
    timed("unread counts x100", || {
        for _ in 0..100 {
            std::hint::black_box((
                s.total_unread(),
                s.unread_in(ChatTab::Focused),
                s.unread_in(ChatTab::Other),
                s.folder_unread(),
            ));
        }
    });
    timed("unread ids x100", || {
        for _ in 0..100 {
            std::hint::black_box(s.unread_conversations().len());
        }
    });
    timed("mark all read", || {
        for c in s.unread_conversations().iter() {
            std::hint::black_box(s.mark_conversation_read(c));
        }
    });
    let snapshot: Snapshot = timed("snapshot", || {
        s.snapshot(zalor_model::CACHED_MESSAGES).unwrap()
    });
    s.apply(ClientEvent::Vanish(
        zalor_model::vanish::VanishEvent::MessageTtls(vec![(MsgId::new("1000000"), 3_600_000)]),
    ));
    timed("disappearing: next due and sweep, x100", || {
        for _ in 0..100 {
            std::hint::black_box((s.next_vanish_ms(), s.sweep_vanished(0).len()));
        }
    });
    let mut cold = signed_in();
    timed("restore a snapshot (cold start)", || {
        cold.apply(ClientEvent::Restored(Box::new(snapshot)));
    });
}
