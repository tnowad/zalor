use super::*;
use crate::compose::{Mention, MentionKind, RichText};
use crate::content::ReplyQuote;
use crate::reactions::Reactions;
use crate::vanish::{DAY_MS, HOUR_MS};
use crate::*;

const NOW: i64 = 1_800_000_000_000;

fn id(s: &str) -> ConvId {
    ConvId::new(s)
}

fn nobody(_: &ConvId) -> bool {
    false
}

fn login() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s
}

fn chat(conv: &str) -> Conversation {
    let kind = if conv.starts_with('g') {
        ConversationKind::Group { member_count: 9 }
    } else {
        ConversationKind::Direct {
            peer: UserId::new(conv),
        }
    };
    Conversation::new(id(conv), kind, conv)
}

fn state(chats: &[&str]) -> State {
    let mut s = login();
    s.apply(ClientEvent::ConversationsLoaded(
        chats.iter().map(|c| chat(c)).collect(),
    ));
    s
}

fn say(s: &mut State, conv: &str, msg: &str, sender: &str, ts: i64, body: MessageBody) {
    s.apply(ClientEvent::MessageReceived {
        conv: id(conv),
        message: IncomingMessage {
            server_id: MsgId::new(msg),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(ts),
            body,
            reactions: Reactions::default(),
        },
    });
}

fn text(t: &str) -> MessageBody {
    MessageBody::Text(t.into())
}

fn mentions_me() -> MessageBody {
    MessageBody::RichText(RichText {
        text: "@Me xem".into(),
        mentions: vec![Mention {
            uid: "me".into(),
            pos: 0,
            len: 3,
            kind: MentionKind::User,
        }],
        ..RichText::default()
    })
}

fn page(s: &State, muted: &dyn Fn(&ConvId) -> bool) -> Vec<(CatchUpWhy, String)> {
    s.catch_up(Timestamp(NOW), 0, muted)
        .into_iter()
        .map(|i| {
            let conv = i.conv.map_or_else(String::new, |c| c.as_str().to_owned());
            (i.why, conv)
        })
        .collect()
}

fn line(why: CatchUpWhy, conv: &str) -> (CatchUpWhy, String) {
    (why, conv.to_owned())
}

/// A mention, a reply, a question, a missed call and a busy group.
fn busy() -> State {
    let mut s = state(&["g1", "g2", "g3", "anna", "bao"]);
    let t = NOW - HOUR_MS;
    say(&mut s, "g1", "1", "x", t, mentions_me());
    let reply = MessageBody::RichText(RichText {
        text: "yes".into(),
        quote: Some(ReplyQuote {
            sender: Some(UserId::new("me")),
            msg: None,
            text: "?".into(),
            thumb_url: None,
        }),
        ..RichText::default()
    });
    say(&mut s, "g2", "2", "x", t + 1, reply);
    say(&mut s, "anna", "3", "anna", t + 2, text("Mai đi không"));
    let call = MessageBody::Call(CallRecord {
        outgoing: false,
        video: false,
        outcome: CallOutcome::Missed,
        duration_s: 0,
    });
    say(&mut s, "bao", "4", "bao", t + 3, call);
    say(&mut s, "g3", "5", "x", t + 4, text("chào"));
    say(&mut s, "g3", "6", "y", t + 5, text("https://zalor.test/a"));
    s
}

#[test]
fn what_matters_comes_first_and_says_why() {
    let s = busy();
    assert_eq!(
        page(&s, &nobody),
        [
            line(CatchUpWhy::Mention, "g1"),
            line(CatchUpWhy::Reply, "g2"),
            line(CatchUpWhy::Question, "anna"),
            line(CatchUpWhy::MissedCall, "bao"),
            line(CatchUpWhy::Busy, "g3"),
        ]
    );
    let group = s.catch_up(Timestamp(NOW), 0, &nobody).pop().unwrap();
    assert_eq!((group.count, group.tally.links), (2, 1));
    let summary = s.catch_up_summary(Timestamp(NOW), 0, &nobody);
    assert_eq!(
        (
            summary.mentions,
            summary.questions,
            summary.calls,
            summary.chats
        ),
        (2, 1, 1, 5)
    );
}

#[test]
fn a_muted_chat_tells_only_of_what_is_for_the_account() {
    let s = busy();
    assert_eq!(
        page(&s, &|_| true),
        [
            line(CatchUpWhy::Mention, "g1"),
            line(CatchUpWhy::Reply, "g2"),
            line(CatchUpWhy::MissedCall, "bao"),
        ]
    );
    let waiting = s.waiting(Timestamp(NOW), &|_| true);
    assert!(waiting.mine.is_empty() && waiting.theirs.is_empty());
}

#[test]
fn hidden_archived_and_snoozed_chats_are_in_none_of_it() {
    let mut s = busy();
    s.count_use(&id("anna"), Timestamp(NOW));
    s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![
        id("anna"),
        id("g1"),
    ])));
    s.set_archived(&id("g2"), true);
    s.snooze_chat(&id("g3"), Timestamp(NOW + DAY_MS));
    assert_eq!(page(&s, &nobody), [line(CatchUpWhy::MissedCall, "bao")]);
    assert!(s.waiting(Timestamp(NOW), &nobody).mine.is_empty());
    assert!(s.suggested_chats(Timestamp(NOW), 5).is_empty());
}

#[test]
fn reading_on_the_page_tells_the_sender_only_when_asked_to() {
    for send_seen in [false, true] {
        let mut s = busy();
        s.set_send_seen_on_catch_up(send_seen);
        let item = s.catch_up(Timestamp(NOW), 0, &nobody).remove(0);
        let before = s.mark_catch_up(&item.key, item.stamp);
        assert!(!page(&s, &nobody).contains(&line(CatchUpWhy::Mention, "g1")));
        // Undo.
        s.restore_catch_up_mark(&item.key, before);
        assert!(page(&s, &nobody).contains(&line(CatchUpWhy::Mention, "g1")));
        s.mark_catch_up(&item.key, item.stamp);
        let commands = s.read_from_catch_up(&id("g1"), item.stamp);
        assert_eq!(s.conversation(&id("g1")).unwrap().unread, 0);
        assert_eq!(
            matches!(commands[..], [Command::MarkRead { .. }]),
            send_seen,
            "{commands:?}"
        );
        assert_eq!(commands.len(), 1);
    }
}

/// With the switch on and nothing of the chat loaded there is no receipt to send: the unread
/// mark must still go to the server, or the chat comes back unread.
#[test]
fn reading_a_chat_with_nothing_loaded_still_clears_its_mark() {
    let mut s = state(&["anna"]);
    s.set_send_seen_on_catch_up(true);
    s.mark_unread(&id("anna"), true);
    let stamp = s.conversation(&id("anna")).unwrap().last_activity.millis();
    let commands = s.read_from_catch_up(&id("anna"), stamp);
    assert!(
        matches!(
            commands[..],
            [Command::List(ListCommand::MarkUnread { unread: false, .. })]
        ),
        "{commands:?}"
    );
}

#[test]
fn the_daily_summary_waits_for_the_chats() {
    let mut s = login();
    assert_eq!(s.take_daily_summary(10, Timestamp(NOW), 0, &nobody), None);
    assert_eq!(s.catch_up_data().summary_day, 0, "the day is not used up");
}

#[test]
fn what_arrives_after_the_mark_stays_unread_and_comes_back() {
    let mut s = busy();
    let item = s.catch_up(Timestamp(NOW), 0, &nobody).remove(0);
    s.mark_catch_up(&item.key, item.stamp);
    say(&mut s, "g1", "9", "x", NOW, text("nữa"));
    assert!(s.read_from_catch_up(&id("g1"), item.stamp).is_empty());
    assert_eq!(s.conversation(&id("g1")).unwrap().unread, 2);
    assert!(page(&s, &nobody).iter().any(|(_, c)| c == "g1"));
}

#[test]
fn open_questions_in_both_directions_until_answered_or_dismissed() {
    let mut s = state(&["anna", "bao", "g1"]);
    say(&mut s, "anna", "1", "anna", NOW - 2, text("rảnh ko?"));
    say(&mut s, "bao", "2", "me", NOW - 1, text("Are you coming?"));
    // A question to the whole group is nobody's.
    say(&mut s, "g1", "3", "x", NOW, text("ai đi không?"));
    let w = s.waiting(Timestamp(NOW), &nobody);
    assert_eq!(w.mine.len(), 1);
    assert_eq!(w.mine[0].conv, id("anna"));
    assert_eq!(w.theirs.len(), 1);
    assert_eq!(w.theirs[0].conv, id("bao"));
    s.mark_catch_up(&waiting_key(&id("bao")), w.theirs[0].ts.millis());
    assert!(s.waiting(Timestamp(NOW), &nobody).theirs.is_empty());
    s.send_text(&id("anna"), "có", Timestamp(NOW));
    assert!(s.waiting(Timestamp(NOW), &nobody).mine.is_empty());
}

#[test]
fn questions_are_told_by_how_they_end() {
    use catch_up_rules::is_question;
    for yes in [
        "đi không",
        "Xong chưa.",
        "really? 😀",
        "a\nb？",
        "ăn gì nhỉ",
    ] {
        assert!(is_question(yes), "{yes}");
    }
    for no in ["ko", "không", "done", "https://a.test/?", "không đâu", ""] {
        assert!(!is_question(no), "{no}");
    }
}

#[test]
fn a_disappeared_message_leaves_nothing_behind() {
    let mut s = state(&["anna"]);
    say(
        &mut s,
        "anna",
        "1",
        "anna",
        NOW - HOUR_MS * 2,
        text("bí mật?"),
    );
    s.apply(ClientEvent::Vanish(vanish::VanishEvent::MessageTtls(vec![
        (MsgId::new("1"), HOUR_MS),
    ])));
    s.sweep_vanished(NOW);
    assert!(
        s.catch_up(Timestamp(NOW), 0, &nobody)
            .iter()
            .all(|i| !i.text.contains("bí mật"))
    );
    assert!(s.waiting(Timestamp(NOW), &nobody).mine.is_empty());
}

#[test]
fn signing_out_forgets_the_marks_and_the_counting() {
    let mut s = busy();
    s.count_use(&id("anna"), Timestamp(NOW));
    s.mark_catch_up("c:g1", NOW);
    s.set_send_seen_on_catch_up(true);
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert_eq!(
        *s.catch_up_data(),
        organizer::catchup::CatchUpData::default()
    );
    assert!(page(&s, &nobody).is_empty());
    assert!(s.suggested_chats(Timestamp(NOW), 5).is_empty());
    assert_eq!(s.take_daily_summary(1, Timestamp(NOW), 0, &nobody), None);
}

#[test]
fn the_daily_summary_is_given_once_a_day() {
    let mut s = busy();
    let first = s.take_daily_summary(10, Timestamp(NOW), 0, &nobody);
    assert_eq!(first.map(|x| x.chats), Some(5));
    assert_eq!(s.take_daily_summary(10, Timestamp(NOW), 0, &nobody), None);
    assert!(
        s.take_daily_summary(11, Timestamp(NOW), 0, &nobody)
            .is_some()
    );
}

#[test]
fn chats_are_suggested_by_own_use_and_can_be_forgotten() {
    let mut s = state(&["anna", "bao", "cuc"]);
    for n in 0..3 {
        s.send_text(&id("bao"), "x", Timestamp(NOW + n));
    }
    s.send_text(&id("anna"), "x", Timestamp(NOW));
    assert_eq!(
        s.suggested_chats(Timestamp(NOW), 5),
        [id("bao"), id("anna")]
    );
    // A month later one new message outweighs three old ones.
    let later = NOW + 40 * DAY_MS;
    s.send_text(&id("anna"), "x", Timestamp(later));
    assert_eq!(s.suggested_chats(Timestamp(later), 1), [id("anna")]);
    s.clear_suggestions();
    assert!(s.suggested_chats(Timestamp(later), 5).is_empty());
    s.set_suggestions(false);
    s.send_text(&id("bao"), "x", Timestamp(later + 1));
    assert!(s.catch_up_data().used.is_empty());
}

#[test]
fn the_digest_tells_who_wrote_and_what_there_is_to_jump_to() {
    let mut s = state(&["g1"]);
    say(&mut s, "g1", "0", "me", NOW - DAY_MS, text("hi"));
    s.apply(ClientEvent::HistoryLoaded {
        conv: id("g1"),
        messages: Vec::new(),
        has_older: false,
    });
    say(&mut s, "g1", "1", "x", NOW - HOUR_MS * 9, mentions_me());
    say(
        &mut s,
        "g1",
        "2",
        "y",
        NOW - HOUR_MS,
        text("xem http://a.test/1 nhé"),
    );
    let file = MessageBody::Attachment(Attachment {
        kind: AttachmentKind::File,
        name: "a.pdf".into(),
        ..Attachment::default()
    });
    say(&mut s, "g1", "3", "y", NOW, file);
    s.open_conversation(&id("g1"));
    let d = s.away_digest(&id("g1"), Timestamp(NOW)).unwrap();
    assert!(d.long);
    assert_eq!((d.count, d.mentions.len(), d.replies.len()), (3, 1, 0));
    assert_eq!(d.links[0].1, "http://a.test/1");
    assert_eq!(d.files[0].1, "a.pdf");
    assert_eq!(d.writers[0], (UserId::new("y"), 2));
}

#[test]
#[ignore = "a measurement: run with --release -- --ignored --nocapture"]
fn perf_five_thousand_chats() {
    use std::time::Instant;
    let names: Vec<String> = (0..5000).map(|n| format!("g{n}")).collect();
    let mut s = state(&names.iter().map(String::as_str).collect::<Vec<_>>());
    for (n, name) in names.iter().enumerate() {
        for m in 0..20 {
            let ts = NOW - HOUR_MS + i64::try_from(n * 20 + m).unwrap();
            say(
                &mut s,
                name,
                &format!("{n}-{m}"),
                "x",
                ts,
                text("tin nhắn?"),
            );
        }
    }
    let start = Instant::now();
    let lines = s.catch_up(Timestamp(NOW), 0, &nobody).len();
    let page_time = start.elapsed();
    let start = Instant::now();
    let _ = s.waiting(Timestamp(NOW), &nobody);
    println!(
        "{lines} lines in {page_time:?}, waiting in {:?}",
        start.elapsed()
    );
    assert_eq!(lines, 5000);
}
