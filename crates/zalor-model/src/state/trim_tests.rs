use super::KEPT;
use crate::domain::{
    Account, Conversation, ConversationKind, IncomingMessage, MessageBody, Preview,
};
use crate::event::ClientEvent;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::reactions::Reactions;
use crate::state::State;

const CHATS: usize = 200;

fn conv(i: usize) -> ConvId {
    ConvId::new(format!("u:{i}"))
}

fn message(n: usize, sender: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("{n}")),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(1_000_000 + i64::try_from(n).unwrap()),
        body: MessageBody::Text("hi".into()),
        reactions: Reactions::default(),
    }
}

fn signed_in(history: bool) -> State {
    let mut s = State::new();
    if history {
        s.keep_history();
    }
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let chats = (0..CHATS)
        .map(|i| {
            let kind = ConversationKind::Direct {
                peer: UserId::new(format!("{i}")),
            };
            let mut c = Conversation::new(conv(i), kind, "chat");
            c.last_message = Some(Preview {
                sender: UserId::new("an"),
                text: "hi".into(),
                ts: Timestamp(1),
            });
            c
        })
        .collect();
    s.apply(ClientEvent::ConversationsLoaded(chats));
    s
}

/// Receives `message`; the history writes it at once.
fn receive(s: &mut State, chat: usize, message: IncomingMessage) {
    s.apply(ClientEvent::MessageReceived {
        conv: conv(chat),
        message,
    });
    s.take_history_ops();
    s.history_written(s.history_mark());
}

/// Opens `chat` and answers the history request that makes.
fn open(s: &mut State, chat: usize) {
    s.open_conversation(&conv(chat));
    s.apply(ClientEvent::LocalHistoryLoaded {
        conv: conv(chat),
        messages: Vec::new(),
        has_older: false,
    });
}

fn held(s: &State) -> usize {
    s.windows.values().map(crate::MessageWindow::len).sum()
}

#[test]
fn an_idle_chat_keeps_the_newest_and_the_unread_ones() {
    let mut s = signed_in(true);
    for n in 0..300 {
        receive(&mut s, 0, message(n, "an"));
        receive(&mut s, 1, message(1000 + n, "me"));
    }
    assert_eq!(s.trim_idle_chats(), 232);
    // All of chat 0 is unread: the divider needs them. Chat 1 is our own.
    assert_eq!(s.messages(&conv(0)).unwrap().len(), 300);
    let window = s.messages(&conv(1)).unwrap();
    assert_eq!(window.len(), KEPT);
    assert!(window.has_older());
    assert_eq!(window.oldest_server_id(), Some(&MsgId::new("1232")));
}

#[test]
fn without_a_history_on_the_device_nothing_goes() {
    let mut s = signed_in(false);
    for n in 0..300 {
        receive(&mut s, 1, message(n, "me"));
    }
    assert_eq!(s.trim_idle_chats(), 0);
    assert_eq!(held(&s), 300);
}

#[test]
fn a_chat_opened_lately_waits_for_the_next_pass() {
    let mut s = signed_in(true);
    for n in 0..300 {
        receive(&mut s, 1, message(n, "me"));
    }
    open(&mut s, 1);
    assert_eq!(s.trim_idle_chats(), 0, "open");
    s.close_conversation();
    assert_eq!(s.trim_idle_chats(), 0, "open until just now");
    assert_eq!(s.trim_idle_chats(), 300 - KEPT);
}

#[test]
fn what_went_is_not_news_again_and_comes_back_from_history() {
    let mut s = signed_in(true);
    for n in 0..300 {
        receive(&mut s, 1, message(n, "an"));
    }
    s.mark_conversation_read(&conv(1));
    s.trim_idle_chats();
    let id = MsgId::new("5");
    assert!(s.is_old_news(&conv(1), &id, Timestamp(1_000_005)));
    receive(&mut s, 1, message(5, "an"));
    assert_eq!(s.conversation(&conv(1)).unwrap().unread, 0);
    assert_eq!(held(&s), KEPT);
    // Late, but never seen: news, though older than what was kept.
    let mut late = message(10_000, "an");
    late.ts = Timestamp(1_000_002);
    receive(&mut s, 1, late);
    assert_eq!(s.conversation(&conv(1)).unwrap().unread, 1);
    s.apply(ClientEvent::LocalHistoryLoaded {
        conv: conv(1),
        messages: (0..10).map(|n| message(n, "an")).collect(),
        has_older: false,
    });
    assert!(s.messages(&conv(1)).unwrap().by_server_id(&id).is_some());
    assert_eq!(s.conversation(&conv(1)).unwrap().unread, 1);
}

#[test]
fn what_exists_only_here_or_is_looked_for_stays() {
    let mut s = signed_in(true);
    receive(&mut s, 1, message(0, "me"));
    let sent = s.send_text(&conv(1), "not yet", Timestamp(1_000_001));
    assert!(sent.is_some());
    for n in 2..300 {
        receive(&mut s, 1, message(n, "me"));
    }
    s.trim_idle_chats();
    // Everything from the pending one on.
    assert_eq!(held(&s), 299);
}

/// A model that trims all day says what one that never does says.
#[test]
fn trimming_changes_nothing_that_is_seen() {
    let (mut s, mut plain) = (signed_in(true), signed_in(true));
    let mut r = 7u64;
    let mut below = |n: usize| {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        usize::try_from(r % n as u64).unwrap()
    };
    let mut sent = 0;
    for step in 0..40_000 {
        // A few busy chats, so that they are trimmed again and again.
        let chat = below(8);
        match below(20) {
            0 => {
                open(&mut s, chat);
                open(&mut plain, chat);
            }
            4 => {
                s.mark_conversation_read(&conv(chat));
                plain.mark_conversation_read(&conv(chat));
            }
            1 => {
                s.close_conversation();
                plain.close_conversation();
            }
            // The server sends something again.
            2 if sent > 0 => {
                let n = sent - 1 - below(sent.min(400));
                let again = || message(n, "an");
                receive(&mut s, chat, again());
                receive(&mut plain, chat, again());
                // A chat that never had it takes it as new in both.
            }
            3 if below(40) == 0 => {
                s.trim_idle_chats();
            }
            _ => {
                let sender = if below(5) == 0 { "me" } else { "an" };
                receive(&mut s, chat, message(sent, sender));
                receive(&mut plain, chat, message(sent, sender));
                sent += 1;
            }
        }
        let seen = |s: &State| {
            let c = s.conversation(&conv(chat)).unwrap();
            let order: Vec<ConvId> = s.conversations().take(8).map(|c| c.id.clone()).collect();
            (c.unread, c.last_message.clone(), s.total_unread(), order)
        };
        assert!(seen(&s) == seen(&plain), "step {step}");
    }
    assert!(held(&s) < held(&plain) / 2, "{} {}", held(&s), held(&plain));
}

/// A made-up day: 2,000 messages an hour to 200 chats, a chat opened now and then, a pass
/// every half hour. What is held stays where the first hours put it.
#[test]
fn a_day_of_messages_stays_within_its_limit() {
    let mut s = signed_in(true);
    let (mut n, mut most) = (0, 0);
    for half_hour in 0..48 {
        open(&mut s, half_hour % CHATS);
        s.close_conversation();
        for _ in 0..1000 {
            receive(&mut s, (n / 5 * 7919) % CHATS, message(n, "me"));
            n += 1;
        }
        s.trim_idle_chats();
        most = most.max(held(&s));
    }
    assert_eq!(n, 48_000);
    assert!(most <= CHATS * KEPT + 1000, "{most} messages held");
}

#[test]
fn only_what_is_on_the_disk_goes() {
    let mut s = signed_in(true);
    for n in 0..100 {
        receive(&mut s, 1, message(n, "me"));
    }
    // The writer is behind, or its writes fail.
    for n in 100..300 {
        s.apply(ClientEvent::MessageReceived {
            conv: conv(1),
            message: message(n, "me"),
        });
    }
    assert_eq!(s.trim_idle_chats(), 100);
    assert_eq!(s.trim_idle_chats(), 0);
    s.history_written(s.history_mark());
    assert_eq!(s.trim_idle_chats(), 200 - KEPT);
}

#[test]
fn what_the_log_lost_never_goes() {
    let mut s = signed_in(true);
    for n in 0..300 {
        s.apply(ClientEvent::MessageReceived {
            conv: conv(1),
            message: message(n, "me"),
        });
    }
    s.take_history_ops();
    s.history_lost();
    receive(&mut s, 1, message(300, "me"));
    assert_eq!(s.trim_idle_chats(), 0);
}

fn call(n: usize) -> IncomingMessage {
    let mut m = message(n, "an");
    m.body = MessageBody::Call(crate::CallRecord {
        outgoing: false,
        video: false,
        outcome: crate::CallOutcome::Missed,
        duration_s: 0,
    });
    m
}

/// One chat with a call near its start and 300 messages after it, all read.
fn a_chat_with_an_old_call(s: &mut State) {
    receive(s, 1, call(0));
    for n in 1..300 {
        receive(s, 1, message(n, "an"));
    }
    s.mark_conversation_read(&conv(1));
}

#[test]
fn the_call_history_keeps_trimmed_calls_and_only_those_lines() {
    let mut s = signed_in(true);
    a_chat_with_an_old_call(&mut s);
    let before = s.call_log();
    assert_eq!(s.trim_idle_chats(), 300 - KEPT);
    assert_eq!(s.call_log(), before);
    // Read back, it is not listed twice.
    open(&mut s, 1);
    s.apply(ClientEvent::LocalHistoryLoaded {
        conv: conv(1),
        messages: vec![call(0)],
        has_older: true,
    });
    assert_eq!(s.call_log(), before);
    s.close_conversation();
    s.trim_idle_chats();
    s.trim_idle_chats();
    s.apply(ClientEvent::MessageRecalled {
        conv: conv(1),
        msg: MsgId::new("0"),
    });
    assert!(s.call_log().is_empty());
}

#[test]
fn a_snoozed_message_and_my_documents_stay() {
    let mut s = signed_in(true);
    for chat in [1, 2] {
        for n in 0..300 {
            receive(&mut s, chat, message(chat * 1000 + n, "me"));
        }
    }
    assert!(s.snooze_message(&conv(1), &MsgId::new("1000"), Timestamp(i64::MAX)));
    s.conversations.get_mut(&conv(2)).unwrap().special = crate::SpecialChat::MyCloud;
    assert_eq!(s.trim_idle_chats(), 0);
}

/// Catching up takes as many messages, lines of the group not counted, as are unread.
#[test]
fn lines_of_the_group_do_not_push_unread_messages_out() {
    let mut s = signed_in(true);
    for n in 0..300 {
        receive(&mut s, 1, message(n, "an"));
        let mut line = message(1000 + n, "an");
        line.ts = Timestamp(1_000_000 + i64::try_from(n).unwrap());
        line.body = MessageBody::Notice("joined".into());
        receive(&mut s, 1, line);
    }
    s.mark_conversation_read(&conv(1));
    for n in 300..400 {
        receive(&mut s, 1, message(2000 + n, "an"));
        let mut line = message(3000 + n, "an");
        line.ts = Timestamp(1_003_000 + i64::try_from(n).unwrap());
        line.body = MessageBody::Notice("joined".into());
        receive(&mut s, 1, line);
    }
    let unread = usize::try_from(s.conversation(&conv(1)).unwrap().unread).unwrap();
    s.trim_idle_chats();
    let window = s.messages(&conv(1)).unwrap();
    let arrived = window.iter().filter(|m| !m.body.is_notice()).count();
    assert!(arrived >= unread, "{arrived} {unread}");
}

/// Opening a trimmed chat asks this device for what was let go, so that what reads the open
/// chat (gallery, search, forwarding) has what it had.
#[test]
fn opening_a_trimmed_chat_reads_it_back() {
    let mut s = signed_in(true);
    for n in 0..300 {
        receive(&mut s, 1, message(n, "me"));
    }
    s.trim_idle_chats();
    let commands = s.open_conversation(&conv(1));
    assert!(commands.iter().any(|c| matches!(c,
        crate::Command::LoadTrimmedHistory { down_to, .. } if *down_to == Timestamp(1_000_000))));
}

#[test]
fn a_reaction_to_a_trimmed_own_message_is_told_once_and_a_collected_one_stays() {
    let mut s = signed_in(true);
    let an = UserId::new("an");
    for n in 0..300 {
        receive(&mut s, 1, message(n, "me"));
        receive(&mut s, 2, message(1000 + n, "me"));
    }
    assert!(s.organize(|o| o.collections.create("keep").is_some()));
    let id = s.organizer().collections.all()[0].id;
    let uid = s.messages(&conv(2)).unwrap().iter().next().unwrap().uid;
    assert!(s.collect_message(id, &conv(2), uid, Timestamp(2_000_000)));
    assert_eq!(s.trim_idle_chats(), 300 - KEPT);
    let msg = MsgId::new("5");
    assert!(s.trimmed_reaction_is_news(&conv(1), &msg, &an, "/-heart"));
    s.apply(ClientEvent::ReactionChanged {
        conv: conv(1),
        msg: msg.clone(),
        user: an.clone(),
        emoji: Some("/-heart".into()),
        action: None,
    });
    assert!(!s.trimmed_reaction_is_news(&conv(1), &msg, &an, "/-heart"));
}
