//! Link detection and the composer's link preview flow (PC `findFirstUrl`, `_checkInputLink`).

use crate::link_preview::{find_first_url, is_multi_url, url_with_protocol};
use crate::*;

fn conv() -> ConvId {
    ConvId::new("u:7")
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::E2eeListed {
        peers: true,
        groups: true,
    });
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv(),
        ConversationKind::Direct {
            peer: UserId::new("7"),
        },
        "Lan",
    )]));
    s
}

fn card(url: &str) -> OutLink {
    OutLink {
        href: url.into(),
        title: "Title".into(),
        desc: "Desc".into(),
        thumb: "https://t.test/x.jpg".into(),
        src: "a.vn".into(),
        media: "{}".into(),
        kind: 0,
    }
}

/// Types `text`, answers the fetch it asks for with a card, and returns the fetched URL.
fn preview(s: &mut State, text: &str) -> Option<String> {
    let Some(Command::Link(LinkCommand::Load { url, .. })) =
        s.link_text_changed(&conv(), text, false, false)
    else {
        return None;
    };
    s.apply(ClientEvent::Link(LinkEvent::Loaded {
        conv: conv(),
        url: url.clone(),
        link: Some(card(&url)),
    }));
    Some(url)
}

// ---- detection -------------------------------------------------------------------------------

#[test]
fn a_link_needs_a_space_after_it_unless_pasted() {
    assert_eq!(find_first_url("see https://a.vn/x", false), None);
    assert_eq!(
        find_first_url("see https://a.vn/x ", false).as_deref(),
        Some("https://a.vn/x")
    );
    assert_eq!(
        find_first_url("see https://a.vn/x\nnext", false).as_deref(),
        Some("https://a.vn/x")
    );
    assert_eq!(
        find_first_url("see https://a.vn/x", true).as_deref(),
        Some("https://a.vn/x")
    );
}

#[test]
fn what_counts_as_a_link() {
    // `www.` and bare popular domains count; unknown endings do not.
    assert_eq!(
        find_first_url("www.a.vn ", false).as_deref(),
        Some("www.a.vn")
    );
    assert_eq!(
        find_first_url("zalo.me/x ", false).as_deref(),
        Some("zalo.me/x")
    );
    assert_eq!(find_first_url("file.xyz ", false), None);
    assert_eq!(find_first_url("hello world ", false), None);
    // The scheme is case-insensitive; the link keeps the user's case.
    assert_eq!(
        find_first_url("HTTPS://A.vn/P ", false).as_deref(),
        Some("HTTPS://A.vn/P")
    );
    // Trailing punctuation is not part of the link; the next character then is not a space, so
    // an unterminated link ends the search (PC returns null there).
    assert_eq!(find_first_url("go https://a.vn/x, ok ", false), None);
    assert_eq!(
        find_first_url("go https://a.vn/x, ok ", true).as_deref(),
        Some("https://a.vn/x")
    );
    // Brackets: the closer of the open one is cut.
    assert_eq!(
        find_first_url("(https://a.vn/x) ", true).as_deref(),
        Some("https://a.vn/x")
    );
    // Not links: e-mail addresses and links right after an `@`.
    assert_eq!(find_first_url("me@a.vn ", false), None);
    assert_eq!(find_first_url("ab@https://a.vn/x ", false), None);
    // Under four characters PC does not look.
    assert_eq!(find_first_url("a.v", true), None);
    assert_eq!(find_first_url("a.vn", true).as_deref(), Some("a.vn"));
}

#[test]
fn several_links_are_detected() {
    assert!(is_multi_url("https://a.vn/1 and https://b.vn/2 "));
    // The same link twice counts twice (PC walks the text past each occurrence).
    assert!(is_multi_url("https://a.vn/1 twice https://a.vn/1"));
    assert!(!is_multi_url("only https://a.vn/1 "));
    assert!(!is_multi_url("none"));
}

#[test]
fn protocol_is_added_when_missing() {
    assert_eq!(url_with_protocol("a.vn/x"), "https://a.vn/x");
    assert_eq!(url_with_protocol("www.a.vn"), "https://www.a.vn");
    assert_eq!(url_with_protocol("http://a.vn"), "http://a.vn");
}

// ---- the flow --------------------------------------------------------------------------------

#[test]
fn typing_a_link_fetches_it_once() {
    let mut s = state();
    assert!(
        s.link_text_changed(&conv(), "hi https://a.vn/x", false, false)
            .is_none()
    );
    let c = s.link_text_changed(&conv(), "hi https://a.vn/x ", false, false);
    assert_eq!(
        c,
        Some(Command::Link(LinkCommand::Load {
            conv: conv(),
            url: "https://a.vn/x".into()
        }))
    );
    // More typing does not fetch the same link again.
    assert!(
        s.link_text_changed(&conv(), "hi https://a.vn/x  ", false, false)
            .is_none()
    );
    assert!(
        s.link_preview(&conv()).is_none(),
        "not shown before the answer"
    );
    s.apply(ClientEvent::Link(LinkEvent::Loaded {
        conv: conv(),
        url: "https://a.vn/x".into(),
        link: Some(card("https://a.vn/x")),
    }));
    assert_eq!(s.link_preview(&conv()).unwrap().title, "Title");
}

#[test]
fn a_paste_previews_a_link_at_the_end() {
    let mut s = state();
    assert!(matches!(
        s.link_text_changed(&conv(), "https://a.vn/x", true, false),
        Some(Command::Link(LinkCommand::Load { .. }))
    ));
}

#[test]
fn a_failed_fetch_leaves_plain_text() {
    let mut s = state();
    s.link_text_changed(&conv(), "https://a.vn/x ", false, false);
    s.apply(ClientEvent::Link(LinkEvent::Loaded {
        conv: conv(),
        url: "https://a.vn/x".into(),
        link: None,
    }));
    assert!(s.link_preview(&conv()).is_none());
    // The failed link is not retried on every keystroke.
    assert!(
        s.link_text_changed(&conv(), "https://a.vn/x  ", false, false)
            .is_none()
    );
    let cmds = s.send_with_link(
        &conv(),
        RichText::plain("https://a.vn/x  "),
        None,
        Timestamp(10),
    );
    assert!(
        matches!(cmds.as_slice(), [Command::SendText { .. }]),
        "{cmds:?}"
    );
}

#[test]
fn a_stale_answer_is_ignored() {
    let mut s = state();
    s.link_text_changed(&conv(), "https://a.vn/1 ", false, false);
    s.link_text_changed(&conv(), "https://b.vn/2 ", false, false);
    s.apply(ClientEvent::Link(LinkEvent::Loaded {
        conv: conv(),
        url: "https://a.vn/1".into(),
        link: Some(card("https://a.vn/1")),
    }));
    assert!(s.link_preview(&conv()).is_none());
}

#[test]
fn closing_the_card_keeps_it_closed() {
    let mut s = state();
    preview(&mut s, "https://a.vn/x ").unwrap();
    s.close_link_preview(&conv());
    assert!(s.link_preview(&conv()).is_none());
    assert!(
        s.link_text_changed(&conv(), "https://a.vn/x  more", false, false)
            .is_none()
    );
    // Sending then goes out as plain text.
    let cmds = s.send_with_link(
        &conv(),
        RichText::plain("https://a.vn/x  more"),
        None,
        Timestamp(10),
    );
    assert!(matches!(cmds.as_slice(), [Command::SendText { .. }]));
}

#[test]
fn several_or_huge_links_get_no_card() {
    let mut s = state();
    preview(&mut s, "https://a.vn/1 ").unwrap();
    assert!(
        s.link_text_changed(&conv(), "https://a.vn/1 https://b.vn/2 ", false, false)
            .is_none()
    );
    assert!(s.link_preview(&conv()).is_none());
    let long = format!("https://a.vn/{} ", "x".repeat(600));
    assert!(s.link_text_changed(&conv(), &long, false, false).is_none());
}

#[test]
fn a_reply_and_an_emptied_box_close_the_card() {
    let mut s = state();
    preview(&mut s, "https://a.vn/x ").unwrap();
    assert!(
        s.link_text_changed(&conv(), "https://a.vn/x ", false, true)
            .is_none()
    );
    assert!(s.link_preview(&conv()).is_none());
    preview(&mut s, "https://b.vn/x ").unwrap();
    s.link_text_changed(&conv(), "", false, false);
    assert!(s.link_preview(&conv()).is_none());
    // Cleared state forgets the last link: the same one is fetched again.
    assert!(
        s.link_text_changed(&conv(), "https://b.vn/x ", false, false)
            .is_some()
    );
}

#[test]
fn deleting_the_link_closes_the_card() {
    let mut s = state();
    preview(&mut s, "look https://a.vn/x ").unwrap();
    s.link_text_changed(&conv(), "look ", false, false);
    assert!(s.link_preview(&conv()).is_none());
}

#[test]
fn a_plain_send_with_a_card_is_one_link_message() {
    let mut s = state();
    preview(&mut s, "look https://a.vn/x ").unwrap();
    let cmds = s.send_with_link(
        &conv(),
        RichText::plain("look https://a.vn/x "),
        None,
        Timestamp(10),
    );
    let [
        Command::Link(LinkCommand::Send {
            text,
            link,
            local_id,
            ..
        }),
    ] = cmds.as_slice()
    else {
        panic!("one link message: {cmds:?}")
    };
    assert_eq!(text.text, "look https://a.vn/x ");
    assert_eq!(link.href, "https://a.vn/x");
    // The pending row shows the card.
    let shown = s.messages(&conv()).unwrap().last().unwrap().clone();
    assert!(matches!(&shown.body, MessageBody::Link(l) if l.title == "Title" && l.site == "a.vn"));
    assert_eq!(shown.local_id, Some(*local_id));
    // The card is spent.
    assert!(s.link_preview(&conv()).is_none());
}

#[test]
fn styled_text_goes_after_a_text_free_link_message() {
    let mut s = state();
    preview(&mut s, "bold https://a.vn/x ").unwrap();
    let text = RichText {
        text: "bold https://a.vn/x ".into(),
        styles: vec![TextStyle {
            start: 0,
            len: 4,
            kind: StyleKind::Bold,
        }],
        ..RichText::default()
    };
    let cmds = s.send_with_link(&conv(), text, None, Timestamp(10));
    let [
        Command::Link(LinkCommand::Send { text: carried, .. }),
        Command::SendRich { text: rich, .. },
    ] = cmds.as_slice()
    else {
        panic!("link then styled text: {cmds:?}")
    };
    assert!(carried.text.is_empty());
    assert_eq!(rich.text, "bold https://a.vn/x ");
}

#[test]
fn a_reply_never_carries_a_card() {
    let mut s = state();
    preview(&mut s, "https://a.vn/x ").unwrap();
    let quote = Quote {
        owner: UserId::new("7"),
        msg: MsgId::new("1"),
        cli_msg_id: 0,
        msg_type: 1,
        ts: Timestamp(1),
        text: "hello".into(),
        preview: "hello".into(),
        partial: None,
    };
    let cmds = s.send_with_link(
        &conv(),
        RichText::plain("https://a.vn/x "),
        Some(quote),
        Timestamp(10),
    );
    assert!(
        matches!(cmds.as_slice(), [Command::SendRich { .. }]),
        "{cmds:?}"
    );
}

#[test]
fn a_failed_link_message_is_retried_as_a_link_message() {
    let mut s = state();
    preview(&mut s, "https://a.vn/x ").unwrap();
    let cmds = s.send_with_link(
        &conv(),
        RichText::plain("https://a.vn/x "),
        None,
        Timestamp(10),
    );
    let [Command::Link(LinkCommand::Send { local_id, .. })] = cmds.as_slice() else {
        panic!("{cmds:?}")
    };
    s.apply(ClientEvent::SendFailed {
        conv: conv(),
        local_id: *local_id,
        reason: "net".into(),
    });
    let again = s.retry_send(&conv(), *local_id);
    assert!(
        matches!(again, Some(Command::Link(LinkCommand::Send { .. }))),
        "{again:?}"
    );
}

/// Zalo AI fetches the recording it is asked to write out: never for a chat that is, or may be,
/// end-to-end encrypted.
#[test]
fn a_voice_message_is_converted_only_where_the_chat_is_known_to_be_plain() {
    let url = "https://voice.test/a.aac";
    let mut s = state();
    s.apply(ClientEvent::E2eeListed {
        peers: false,
        groups: false,
    });
    assert!(s.request_voice_text(&conv(), url).is_none());
    assert!(s.voice_text(url).is_none());
    s.apply(ClientEvent::E2eeListed {
        peers: true,
        groups: true,
    });
    assert!(s.request_voice_text(&conv(), url).is_some());
}
