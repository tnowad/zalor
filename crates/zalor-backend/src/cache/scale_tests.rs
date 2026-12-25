//! The chat cache of a large account: saving it, saving one new message and reading it back at
//! start-up.
//!
//! `ZALOR_SCALE_DIR=<folder on a real disk> cargo test -p zalor-backend --release
//! scale_cache -- --ignored --nocapture` prints the times.

use std::path::PathBuf;
use std::time::Instant;

use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage,
    ListEvent, MessageBody, MsgId, Profile, Reactions, Timestamp, UserId,
};
use zalor_ui::{CommandSink, ModelOptions, SharedModel};

use super::writer::Writer;

struct Nowhere;

impl CommandSink for Nowhere {
    fn send(&self, _: Command) -> bool {
        true
    }
}

fn model() -> SharedModel {
    let options = ModelOptions {
        auto_start_login: false,
        ..ModelOptions::default()
    };
    SharedModel::new(Box::new(Nowhere), &options)
}

fn timed<R>(what: &str, f: impl FnOnce() -> R) -> R {
    let start = Instant::now();
    let out = f();
    eprintln!(
        "scale {what:<40} {:>10.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    out
}

fn receive(model: &SharedModel, chat: usize, n: usize) {
    model
        .lock()
        .state_mut()
        .apply(ClientEvent::MessageReceived {
            conv: ConvId::new(format!("u:{chat}")),
            message: IncomingMessage {
                server_id: MsgId::new(format!("{n}")),
                local_id: None,
                sender: UserId::new(format!("{chat}")),
                ts: Timestamp(1_700_000_000_000 + i64::try_from(n).unwrap()),
                body: MessageBody::Text("một tin nhắn thử, không có gì đặc biệt".to_owned()),
                reactions: Reactions::default(),
            },
        });
}

#[test]
#[ignore = "writes a large cache; for a release build"]
fn scale_cache() {
    let dir = PathBuf::from(std::env::var_os("ZALOR_SCALE_DIR").expect("ZALOR_SCALE_DIR"));
    // With `ZALOR_SCALE_SEALED=1` everything is sealed, under a made-up key.
    if std::env::var_os("ZALOR_SCALE_SEALED").is_some() {
        let key = zalo_client::at_rest::DataKey::new([7; 32]);
        zalo_client::at_rest::set_key(&dir, "scale", Some(key));
    }
    let first = model();
    {
        let mut core = first.lock();
        let s = core.state_mut();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("scale"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        s.apply(ClientEvent::ProfilesLoaded(
            (0..100_000)
                .map(|i| Profile {
                    user_id: UserId::new(format!("{i}")),
                    display_name: format!("Người dùng số {i} Nguyễn"),
                    avatar_url: None,
                })
                .collect(),
        ));
        s.apply(ClientEvent::ConversationsLoaded(
            (0..5000)
                .map(|i| {
                    let kind = ConversationKind::Direct {
                        peer: UserId::new(format!("{i}")),
                    };
                    let id = ConvId::new(format!("u:{i}"));
                    let mut c = Conversation::new(id, kind, format!("Chat số {i}"));
                    c.last_activity = Timestamp(i64::from(i));
                    c
                })
                .collect(),
        ));
    }
    for n in 0..100_000 {
        receive(&first, n % 5000, n);
    }
    let mut writer = Writer::new(None);
    timed("save everything", || writer.tick(&first, &dir));
    receive(&first, 7, 200_000);
    timed("save one new message", || writer.tick(&first, &dir));
    timed("nothing changed", || writer.tick(&first, &dir));
    let second = model();
    let restored = timed("cold start: read and apply the cache", || {
        super::restore(&second, &dir)
    });
    assert!(restored.is_some());
}

/// Start-up with 2,000 chats that all have cached messages, as on a phone in use for long.
#[test]
#[ignore = "writes a large cache; for a release build"]
fn slow_cold_start() {
    let dir = PathBuf::from(std::env::var_os("ZALOR_SCALE_DIR").expect("ZALOR_SCALE_DIR"));
    if !dir.join("cache").exists() {
        let first = model();
        {
            let mut core = first.lock();
            let s = core.state_mut();
            s.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("scale"),
                display_name: "Me".into(),
                phone: None,
                avatar_url: None,
            }));
            s.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
            s.apply(ClientEvent::ProfilesLoaded(
                (0..5_000)
                    .map(|i| Profile {
                        user_id: UserId::new(format!("{i}")),
                        display_name: format!("Người dùng số {i} Nguyễn"),
                        avatar_url: None,
                    })
                    .collect(),
            ));
            s.apply(ClientEvent::ConversationsLoaded(
                (0..2000)
                    .map(|i| {
                        let kind = ConversationKind::Direct {
                            peer: UserId::new(format!("{i}")),
                        };
                        let id = ConvId::new(format!("u:{i}"));
                        let mut c = Conversation::new(id, kind, format!("Chat số {i}"));
                        c.last_activity = Timestamp(i64::from(i));
                        c
                    })
                    .collect(),
            ));
        }
        for n in 0..2000 * 68 {
            receive(&first, n % 2000, n);
        }
        Writer::new(None).tick(&first, &dir);
    }
    let second = model();
    let restored = timed("cold start: read and apply the cache", || {
        measured(|| super::restore(&second, &dir))
    });
    assert!(restored.is_some());
}

/// What `callgrind --toggle-collect=*measured*` counts.
#[inline(never)]
fn measured<R>(f: impl FnOnce() -> R) -> R {
    std::hint::black_box(f())
}
