//! What the server sends again (the queue is pulled again after a restart or a reconnect)
//! changes nothing outside the log: no second unread count or read receipt.

use super::*;

fn receive(s: &mut State, id: &str, ts: i64) -> Vec<Command> {
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming(id, "alice", ts, id),
    })
}

fn unread(s: &State) -> u32 {
    s.conversation(&conv("a")).unwrap().unread
}

#[test]
fn a_repeat_is_not_counted_or_reported_read_again() {
    let mut s = signed_in();
    assert!(receive(&mut s, "1", 300).is_empty());
    assert!(receive(&mut s, "1", 300).is_empty());
    assert_eq!(unread(&s), 1);
    s.open_conversation(&conv("a"));
    assert!(matches!(
        receive(&mut s, "2", 301)[..],
        [Command::MarkRead { .. }]
    ));
    assert!(receive(&mut s, "2", 301).is_empty());
    assert_eq!(unread(&s), 0);
}

#[test]
fn a_recall_before_or_after_its_message_applies() {
    let mut s = signed_in();
    let recall = |s: &mut State, id: &str| {
        s.apply(ClientEvent::MessageRecalled {
            conv: conv("a"),
            msg: MsgId::new(id),
        });
    };
    recall(&mut s, "1");
    recall(&mut s, "1");
    receive(&mut s, "1", 300);
    receive(&mut s, "2", 301);
    recall(&mut s, "2");
    // Both again.
    receive(&mut s, "2", 301);
    recall(&mut s, "2");
    assert_eq!(texts(&s, "a"), [RECALLED_TEXT, RECALLED_TEXT]);
    assert!(s.is_old_news(&conv("a"), &MsgId::new("1"), Timestamp(300)));
}

/// The cache keeps the newest messages only: an older one that comes again after a restart was
/// counted and announced before.
#[test]
fn a_repeat_older_than_a_full_cache_is_not_news() {
    let mut s = signed_in();
    for i in 0..100 {
        receive(&mut s, &i.to_string(), 300 + i);
    }
    let snapshot = s.snapshot(CACHED_MESSAGES).unwrap();
    let mut s = State::new();
    s.apply(ClientEvent::Restored(Box::new(snapshot)));
    let before = unread(&s);
    s.open_conversation(&conv("a"));
    s.close_conversation();
    let after_open = unread(&s);
    assert!(before > after_open);
    assert!(receive(&mut s, "0", 300).is_empty());
    assert_eq!(unread(&s), after_open);
    receive(&mut s, "100", 400);
    assert_eq!(unread(&s), after_open + 1);
}
