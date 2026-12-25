use zalor_model::{
    Account, CachedMessages, MessageBody, MsgId, Profile, SNAPSHOT_VERSION, Timestamp,
};

use super::*;
use crate::cli::{HistoryArgs, OutputArgs, RangeArgs};

fn message(id: &str, sender: &str, ts: i64, text: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(ts),
        body: MessageBody::Text(text.into()),
        reactions: zalor_model::Reactions::default(),
    }
}

fn snapshot(hidden: Option<Vec<ConvId>>) -> Snapshot {
    let conversation = |id: &str, name: &str| {
        zalor_model::Conversation::new(
            ConvId::new(id),
            zalor_model::ConversationKind::Direct {
                peer: UserId::new(&id[2..]),
            },
            name,
        )
    };
    Snapshot {
        version: SNAPSHOT_VERSION,
        account: Account {
            user_id: UserId::new("100"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        },
        profiles: vec![Profile {
            user_id: UserId::new("2"),
            display_name: "An".into(),
            avatar_url: None,
        }],
        conversations: vec![conversation("u:2", "An"), conversation("u:3", "Secret")],
        messages: vec![CachedMessages {
            conv: ConvId::new("u:2"),
            messages: vec![
                message("1", "2", 1_000, "hello"),
                message("2", "100", 2_000, "Chào bạn"),
                message("3", "2", 3_000, "gone"),
            ],
        }],
        mentions: Vec::new(),
        unencrypted: Vec::new(),
        unshown: Vec::new(),
        organizer: zalor_model::organizer::Organizer::default(),
        arrangement: zalor_model::organizer::arrange::Arrangement::default(),
        segments: zalor_model::segments::SegmentLog::default(),
        starred: Vec::new(),
        notices: zalor_model::notices::Saved::default(),
        vanish: zalor_model::vanish::VanishSnapshot {
            conversations: Vec::new(),
            messages: vec![(MsgId::new("3"), 1)],
        },
        hidden,
    }
}

fn local(hidden: Option<Vec<ConvId>>) -> Local {
    let dir = std::env::temp_dir().join("zalor-cli-no-such-directory");
    Local::from_parts("100".into(), dir, Some(snapshot(hidden)))
}

fn exit_code(error: &anyhow::Error) -> u8 {
    crate::exit::describe(error).1
}

#[test]
fn hidden_chats_stay_out_without_the_pin() {
    let l = local(Some(vec![ConvId::new("u:3")]));
    let chats: Vec<String> = l.chats().unwrap().into_iter().map(|c| c.name).collect();
    assert_eq!(chats, ["An"]);
    assert_eq!(exit_code(&l.chat(false, "3").err().unwrap()), 7);
    assert!(l.chat(false, "2").is_ok());

    // Nothing says which chats are hidden: none is shown.
    let l = local(None);
    assert_eq!(exit_code(&l.chats().err().unwrap()), 7);
    assert_eq!(exit_code(&l.chat(false, "2").err().unwrap()), 7);
}

#[test]
fn history_is_filtered_and_disappearing_messages_stay_out() {
    let l = local(Some(Vec::new()));
    let all = l.history(&ConvId::new("u:2"));
    assert_eq!(all.len(), 2);
    let mut args = HistoryArgs {
        group: None,
        user: Some("2".into()),
        limit: 50,
        before: None,
        contains: Some("chao".into()),
        sender: None,
        range: RangeArgs::default(),
        access: AccessArgs::default(),
        out: OutputArgs::default(),
    };
    let chosen = crate::read::choose(&all, &args).unwrap();
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0].server_id.as_str(), "2");
    args.contains = None;
    args.before = Some("2".into());
    assert_eq!(
        crate::read::choose(&all, &args).unwrap()[0]
            .server_id
            .as_str(),
        "1"
    );
    args.before = Some("9".into());
    assert_eq!(exit_code(&crate::read::choose(&all, &args).unwrap_err()), 5);
}

#[test]
fn the_export_reads_the_same_messages() {
    let l = local(Some(Vec::new()));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let chat = l.chat(false, "2").unwrap();
    let mut options = zalor_export::Options::new(UserId::new("100"), 0);
    options.offset = Some(0);
    let summary = zalor_export::run(
        &l,
        &zalor_ui::export_ui::UiWords(zalor_ui::Lang::Vi),
        &[chat],
        &options,
        &zalor_export::Target::Folder(out.clone()),
        zalor_export::Watch {
            cancel: &std::sync::atomic::AtomicBool::new(false),
            progress: &mut |_| {},
        },
    )
    .unwrap();
    assert_eq!(summary.messages, 2);
    let text = std::fs::read_to_string(out.join("chat.txt")).unwrap();
    assert!(
        text.contains("] An: hello") && text.contains("Chào bạn"),
        "{text}"
    );
    assert!(!text.contains("gone"));
    let page = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(page.contains("<html lang=\"vi\">"));
}

#[test]
fn a_chat_that_blocks_sharing_is_protected_once_zalo_has_said() {
    let mut l = local(Some(Vec::new()));
    assert!(!l.blocking_known());
    l.blocked = Some([ConvId::new("u:2")].into_iter().collect());
    assert!(l.chat(false, "2").unwrap().protected);
    assert!(!l.chat(false, "3").unwrap().protected);
}

#[test]
fn the_chat_list_shows_no_disappearing_message() {
    let preview = |ts: i64| {
        Some(zalor_model::Preview {
            sender: UserId::new("2"),
            text: "secret".into(),
            ts: Timestamp(ts),
        })
    };
    // (the preview's time, the chat has disappearing messages on, shown)
    for (ts, chat_timed, shown) in [
        // Message 3 disappears, message 2 does not.
        (3_000, false, false),
        (2_000, false, true),
        (2_000, true, true),
        // One the cache does not hold.
        (9_000, false, true),
        (9_000, true, false),
    ] {
        let mut s = snapshot(Some(Vec::new()));
        s.conversations[0].last_message = preview(ts);
        if chat_timed {
            s.vanish.conversations = vec![(ConvId::new("u:2"), 1)];
        }
        let dir = std::env::temp_dir().join("zalor-cli-no-such-directory");
        let local = Local::from_parts("100".into(), dir, Some(s));
        let rows = crate::read::device_chats(&local).unwrap();
        let shows = rows.iter().any(|r| r.last_message.contains("secret"));
        assert_eq!(shows, shown, "{ts} {chat_timed}");
    }
}

/// What only the message history keeps (no cache, no synced copy) is listed and exported.
#[test]
fn messages_only_in_the_history_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let conv = ConvId::new("u:7");
    let mut kept = message("4", "7", 4_000, "only in the history");
    kept.ts = Timestamp(
        i64::try_from(
            std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap(),
    );
    zalor_backend::cache::history::History::open(dir.path(), "100")
        .unwrap()
        .apply(&[zalor_model::HistoryOp::Put {
            conv: conv.clone(),
            message: Box::new(kept),
            ttl: 0,
            plain: false,
        }])
        .unwrap();
    // The app has stored that no chat is hidden; without that the CLI shows none.
    let cached = snapshot(Some(Vec::new()));
    let local = Local::from_parts("100".into(), dir.path().into(), Some(cached));
    assert!(local.chats().unwrap().iter().any(|c| c.conv == conv));
    let mut seen = Vec::new();
    Source::messages(&local, &conv, &mut |m| {
        seen.push(m.server_id.clone());
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, [MsgId::new("4")]);
}
