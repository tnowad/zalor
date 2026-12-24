//! Blocks, separators, statuses and folded polls.

use super::*;

#[test]
fn clusters_show_the_time_once_at_their_end() {
    let messages = [
        msg(1, "lan", 0, false),
        msg(2, "lan", 1, false),
        msg(3, "lan", 3, false),
        // Another sender: new block.
        msg(4, "an", 4, false),
        // The same sender ten minutes later: still the same block (the break is 30 min).
        msg(5, "an", 14, false),
        msg(6, "me", 15, true),
        msg(7, "me", 16, true),
    ];
    let s = specs(&messages, true);
    let time: Vec<bool> = s.iter().map(|s| s.time).collect();
    assert_eq!(time, [false, false, true, false, true, false, true]);
    let new_run: Vec<bool> = s.iter().map(|s| s.new_run).collect();
    assert_eq!(new_run, [true, false, false, true, false, true, false]);
    // Names (groups) and avatars only on the first incoming row of a block.
    let sender: Vec<bool> = s.iter().map(|s| s.sender).collect();
    assert_eq!(sender, [true, false, false, true, false, false, false]);
    let avatar: Vec<bool> = s.iter().map(|s| s.avatar).collect();
    assert_eq!(avatar, sender);
    // No names in 1-1 chats, but avatars all the same.
    let direct = specs(&messages, false);
    assert!(direct.iter().all(|s| !s.sender));
    assert!(direct[0].avatar);
    // The first row gets a day separator, nothing else does.
    assert!(matches!(s[0].separator, Some(Separator::Day(_))));
    assert!(s[1..].iter().all(|s| s.separator.is_none()));
}

/// The space under a row: 4 px before the same sender, 8 px before another, 16 px around a
/// system line, none before a separator or after the newest row.
#[test]
fn rows_are_spaced_by_their_neighbours() {
    let mut messages = vec![
        msg(1, "lan", 0, false),
        msg(2, "lan", 1, false),
        msg(3, "an", 2, false),
        msg(4, "an", 3, false),
        msg(5, "me", 4, true),
        msg(6, "me", 40, true),
    ];
    messages[3].body = MessageBody::Notice("An renamed the group".into());
    let gaps: Vec<u8> = specs(&messages, true).iter().map(|s| s.gap).collect();
    assert_eq!(
        gaps,
        [
            GAP_SAME_SENDER,
            GAP_OTHER_SENDER,
            GAP_BLOCK,
            GAP_BLOCK,
            0,
            0
        ]
    );
}

#[test]
fn long_pauses_get_a_time_separator() {
    let messages = [
        msg(1, "lan", 0, false),
        msg(2, "lan", 29, false),
        msg(3, "lan", 61, false),
    ];
    let s = specs(&messages, false);
    assert!(
        s[1].separator.is_none() && !s[1].new_run,
        "29 min: same block"
    );
    assert!(matches!(s[2].separator, Some(Separator::Time(_))));
    assert!(s[2].new_run && s[2].avatar);
    assert!(s[1].time && !s[0].time);
}

#[test]
fn status_only_when_nothing_follows_the_own_message() {
    // `shouldShowMessageStatus`: sent, received and seen show on the last item of the list
    // only, so an incoming message after the own one hides it.
    let mut messages = vec![
        msg(1, "me", 0, true),
        msg(2, "me", 1, true),
        msg(3, "lan", 2, false),
    ];
    assert_eq!(status_rows(&messages), [false, false, false]);
    messages.pop();
    assert_eq!(status_rows(&messages), [false, true]);
    // A system line after it hides it too.
    let mut notice = msg(3, "lan", 2, false);
    notice.body = MessageBody::Notice("Lan joined".into());
    messages.push(notice);
    assert_eq!(status_rows(&messages), [false, false, false]);
    // The status is in the height key, so the pill moving re-measures both rows.
    let a = specs(&messages[..1], false)[0].key(&messages[0], 500.0, 0);
    let b = RowSpec {
        status: false,
        ..specs(&messages[..1], false)[0]
    }
    .key(&messages[0], 500.0, 0);
    assert_ne!(a, b);
}

#[test]
fn sending_status_ends_each_run_and_failed_shows_everywhere() {
    let sending = |uid, outgoing| {
        let mut m = msg(uid, "me", i64::try_from(uid).unwrap(), outgoing);
        m.status = DeliveryStatus::Pending;
        m
    };
    // Two sending messages then an incoming one: "Sending" on the second only (the first's
    // next is an own message in the same state), and on any sending one before a reply.
    let mut messages = vec![sending(1, true), sending(2, true), msg(3, "lan", 2, false)];
    assert_eq!(status_rows(&messages), [false, true, false]);
    // A sent message before a sending one shows nothing (the next is mine, and it is sent).
    messages = vec![msg(1, "me", 0, true), sending(2, true)];
    assert_eq!(status_rows(&messages), [false, true]);
    // Sending, then the same-status own message, then a different one.
    messages = vec![sending(1, true), msg(2, "me", 1, true)];
    assert_eq!(status_rows(&messages), [true, true]);
    // Failed messages show their status wherever they are.
    let mut failed = msg(1, "me", 0, true);
    failed.status = DeliveryStatus::Failed {
        reason: "offline".into(),
    };
    messages = vec![failed, msg(2, "lan", 1, false), msg(3, "me", 2, true)];
    assert_eq!(status_rows(&messages), [true, false, true]);
}

#[test]
fn no_status_for_incoming_recalled_or_call_messages() {
    let last = |m: Message| shows_status(&m, None);
    assert!(last(msg(1, "me", 0, true)));
    assert!(!last(msg(1, "lan", 0, false)));
    let mut recalled = msg(1, "me", 0, true);
    recalled.body = MessageBody::Recalled;
    assert!(!last(recalled));
    // Even a failed one that was recalled.
    let mut recalled = msg(1, "me", 0, true);
    recalled.body = MessageBody::Recalled;
    recalled.status = DeliveryStatus::Failed { reason: "x".into() };
    assert!(!last(recalled));
}

#[test]
fn pictures_fit_their_box_and_keep_their_ratio() {
    assert_eq!(fit_picture(1600, 1200, 320.0), vec2(320.0, 240.0));
    assert_eq!(fit_picture(600, 1200, 320.0), vec2(160.0, 320.0));
    assert_eq!(
        fit_picture(100, 50, 320.0),
        vec2(100.0, 50.0),
        "not enlarged"
    );
    assert_eq!(
        fit_picture(4000, 10, 320.0),
        vec2(320.0, 48.0),
        "a minimum height"
    );
    assert_eq!(fit_picture(0, 0, 320.0), vec2(320.0, 240.0));
}

/// More than two notices of one poll in a row fold into the last, which gets the "View more"
/// pill; the pill shows them again (Zalo PC `getContinuosPollInfoSection`).
#[test]
fn poll_notices_of_one_poll_fold_into_the_last() {
    let mut messages = vec![
        msg(1, "an", 0, false),
        poll_event(2, 7, 1),
        poll_event(3, 7, 2),
        poll_event(4, 7, 3),
        // Another poll, then a message: no run longer than one.
        poll_event(5, 8, 4),
        msg(6, "an", 5, false),
        // Two of the same poll a day later: a run of two stays as it is.
        poll_event(7, 7, 24 * 60),
        poll_event(8, 7, 24 * 60 + 1),
        // Three more, a time separator among them: still one run, only the last shows.
        poll_event(9, 9, 24 * 60 + 2),
        poll_event(10, 9, 24 * 60 + 40),
        poll_event(11, 9, 24 * 60 + 41),
    ];
    let refs: Vec<&Message> = messages.iter().collect();
    let folded = row_specs_with(&refs, true, None, &HashSet::new());
    let hidden: Vec<bool> = folded.iter().map(|s| s.hidden).collect();
    assert_eq!(
        hidden,
        [
            false, true, true, false, false, false, false, false, true, true, false
        ]
    );
    let more: Vec<bool> = folded.iter().map(|s| s.more).collect();
    assert_eq!(
        more,
        [
            false, false, false, true, false, false, false, false, false, false, true
        ]
    );
    assert!(
        folded[8].separator.is_none() && folded[9].separator.is_none(),
        "hidden rows draw no separator"
    );

    // Expanded: every notice shows, no pill; the run stays open when it grows.
    let open: HashSet<u64> = [4, 11].into();
    let shown = row_specs_with(&refs, true, None, &open);
    assert!(shown.iter().all(|s| !s.hidden && !s.more));
    let grown = [messages.as_slice(), &[poll_event(12, 9, 24 * 60 + 42)]].concat();
    let refs: Vec<&Message> = grown.iter().collect();
    let shown = row_specs_with(&refs, true, None, &open);
    assert!(shown.iter().all(|s| !s.hidden && !s.more));

    // Notices without a poll id are never folded.
    for m in &mut messages {
        if let MessageBody::Poll(p) = &mut m.body {
            p.poll_id = None;
        }
    }
    let refs: Vec<&Message> = messages.iter().collect();
    assert!(
        row_specs_with(&refs, true, None, &HashSet::new())
            .iter()
            .all(|s| !s.hidden && !s.more && s.card.is_none())
    );
}

/// The card of a poll goes under its newest message, wherever the notices of other polls
/// and chat messages sit (Zalo PC `isShowPollCard`).
#[test]
fn the_poll_card_is_under_the_newest_message_of_the_poll() {
    let messages = [
        poll_event(1, 7, 0),
        poll_event(2, 8, 1),
        msg(3, "an", 2, false),
        poll_event(4, 7, 3),
        poll_event(5, 8, 4),
        poll_event(6, 7, 5),
    ];
    let refs: Vec<&Message> = messages.iter().collect();
    let specs = row_specs_with(&refs, true, None, &HashSet::new());
    let cards: Vec<Option<i64>> = specs.iter().map(|s| s.card).collect();
    assert_eq!(cards, [None, None, None, None, Some(8), Some(7)]);
}

#[test]
fn a_folded_row_has_the_pill_in_its_height_and_the_hidden_ones_none() {
    let messages = [
        poll_event(1, 7, 0),
        poll_event(2, 7, 1),
        poll_event(3, 7, 2),
    ];
    let refs: Vec<&Message> = messages.iter().collect();
    let folded = row_specs_with(&refs, true, None, &HashSet::new());
    let plain = RowSpec {
        more: false,
        ..folded[2]
    };
    assert!(
        (estimate_height(&messages[2], folded[2], 800.0)
            - estimate_height(&messages[2], plain, 800.0)
            - MORE_BLOCK)
            .abs()
            < 0.01
    );
    assert_ne!(
        folded[2].key(&messages[2], 800.0, 0),
        plain.key(&messages[2], 800.0, 0)
    );
    assert!(estimate_height(&messages[0], folded[0], 800.0).abs() < 0.01);
}

/// A created poll that names its board poll stands alone in the middle of the log: no
/// avatar, no name, no time. One without an id is an ordinary bubble.
#[test]
fn a_poll_card_stands_alone() {
    let mut card = msg(1, "lan", 0, false);
    card.body = MessageBody::Poll(zalor_model::Poll {
        question: "Lunch?".into(),
        event: None,
        poll_id: Some(7),
    });
    let mut plain = card.clone();
    plain.uid = 2;
    plain.body = MessageBody::Poll(zalor_model::Poll {
        question: "Lunch?".into(),
        event: None,
        poll_id: None,
    });
    let s = specs(&[card.clone(), plain.clone()], true);
    assert!(!s[0].avatar && !s[0].sender && !s[0].time);
    assert!(s[1].avatar && s[1].sender && s[1].time);
    assert!(s[1].new_run, "the card ends the block before the bubble");
    assert!(stands_alone(&card.body) && !stands_alone(&plain.body));
}
