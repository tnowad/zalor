//! The log's unit and headless tests; their shared fixtures are here.

mod bubbles;
mod bursts;
mod gestures;
mod hostile;
mod rows;
mod scrolling;

use super::Highlight;
use super::LogAction;
use super::MessageLog;
use super::blocks::row_specs;
use super::blocks::row_specs_with;
use super::blocks::shows_status;
use super::blocks::stands_alone;
use super::hover::react_rect;
use super::layout::RowLayout;
use super::layout::Visual;
use super::layout::fit_picture;
use super::layout::layout_group;
use super::layout::layout_row;
use super::metrics::BODY_LINE;
use super::metrics::BODY_SIZE;
use super::metrics::BOTTOM_PAD;
use super::metrics::CAPTION_BOTTOM;
use super::metrics::CAPTION_TOP;
use super::metrics::COLLAPSE_OVER;
use super::metrics::COLLAPSED_LINES;
use super::metrics::FILE_CARD_WIDTH;
use super::metrics::GAP_BLOCK;
use super::metrics::GAP_OTHER_SENDER;
use super::metrics::GAP_SAME_SENDER;
use super::metrics::HEADER;
use super::metrics::NAME_GAP;
use super::metrics::NAME_LINE;
use super::metrics::REACT_SIZE;
use super::metrics::REACT_SPACE;
use super::metrics::STATUS_GAP;
use super::metrics::STATUS_HEIGHT;
use super::metrics::STICKER;
use super::metrics::separator;
use super::notice::MORE_BLOCK;
use super::notice::poll_event_text;
use super::notice::poll_question_text;
use super::paint::paint_row;
use super::rows::RowSpec;
use super::rows::Separator;
use super::rows::estimate_height;
use super::text::body_job;
use super::text::body_text;
use super::text::find_links;
use super::text::link_url;
use super::text::scale_text;
use crate::locale_fmt::size as human_size;
use crate::log_extras as extras;
use crate::message_parts::QUOTE_HEIGHT;
use crate::msg_select;
use crate::theme;
use chrono::NaiveDate;
use egui::Pos2;
use egui::Rect;
use egui::Vec2;
use egui::vec2;
use std::collections::HashSet;
use zalor_model::AttachmentKind;
use zalor_model::ConvId;
use zalor_model::DeliveryStatus;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::State;
use zalor_model::{Reactions, Timestamp, UserId};

fn msg(uid: u64, sender: &str, minutes: i64, outgoing: bool) -> Message {
    // Noon local time on a fixed day, so the minutes never cross midnight.
    let base = chrono::NaiveDate::from_ymd_opt(2026, 12, 1)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp_millis();
    Message {
        uid,
        local_id: None,
        server_id: Some(zalor_model::MsgId::new(format!("m{uid}"))),
        sender: UserId::new(sender),
        outgoing,
        ts: Timestamp(base + minutes * 60_000),
        body: MessageBody::Text(format!("message {uid}")),
        status: DeliveryStatus::Sent,
        reactions: Reactions::default(),
        rev: 0,
    }
}

fn specs(messages: &[Message], group: bool) -> Vec<RowSpec> {
    let refs: Vec<&Message> = messages.iter().collect();
    row_specs(&refs, group)
}

fn status_rows(messages: &[Message]) -> Vec<bool> {
    specs(messages, false).iter().map(|s| s.status).collect()
}

/// One message of every body type, for the render tests.
#[expect(clippy::too_many_lines, reason = "one literal per body type")]
pub(crate) fn every_body() -> Vec<Message> {
    use zalor_model::{
        Album, Attachment, CallOutcome, CallRecord, ContactCard, LinkPreview, Location, Mention,
        MentionKind, Poll, ReplyQuote, RichText, Sticker, StyleKind, TextStyle,
    };
    let photo = |i: u32| {
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: 800,
                height: 600,
            },
            url: Some(format!("https://cdn.test/{i}.jpg")),
            album: Some(Album {
                id: "al".into(),
                index: i,
                total: 3,
            }),
            ..Attachment::default()
        })
    };
    let bodies = vec![
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: 800,
                height: 600,
            },
            name: "a.jpg".into(),
            url: Some("https://cdn.test/a.jpg".into()),
            ..Attachment::default()
        }),
        MessageBody::Sticker(Sticker {
            id: 1,
            category: 2,
            url: None,
        }),
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: "báo cáo.pdf".into(),
            size: 3 * 1024 * 1024,
            url: Some("https://cdn.test/b.pdf".into()),
            ..Attachment::default()
        }),
        photo(0),
        photo(1),
        photo(2),
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Video {
                width: 1080,
                height: 1920,
            },
            name: "v.mp4".into(),
            url: Some("https://cdn.test/v".into()),
            thumb_url: Some("https://cdn.test/v.jpg".into()),
            duration_ms: 65_000,
            ..Attachment::default()
        }),
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Gif {
                width: 400,
                height: 300,
            },
            url: Some("https://cdn.test/g.gif".into()),
            ..Attachment::default()
        }),
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Voice,
            name: "voice.m4a".into(),
            url: Some("https://cdn.test/voice".into()),
            duration_ms: 4_000,
            ..Attachment::default()
        }),
        MessageBody::RichText(RichText {
            quick_replies: Vec::new(),
            text: "Chào @Lan, xem https://ví.dụ".into(),
            styles: vec![TextStyle {
                start: 0,
                len: 4,
                kind: StyleKind::Bold,
            }],
            mentions: vec![Mention {
                uid: "lan".into(),
                pos: 5,
                len: 4,
                kind: MentionKind::User,
            }],
            quote: Some(ReplyQuote {
                sender: Some(UserId::new("an")),
                msg: None,
                text: "[Photo]".into(),
                thumb_url: Some("https://cdn.test/q.jpg".into()),
            }),
            urgency: None,
        }),
        MessageBody::Link(LinkPreview {
            url: "https://example.vn/a".into(),
            title: "Tin mới".into(),
            description: "Mô tả".into(),
            thumb_url: Some("https://cdn.test/t.jpg".into()),
            site: "example.vn".into(),
            sticker_pack: None,
            text: String::new(),
        }),
        MessageBody::Contact(ContactCard {
            user_id: Some(UserId::new("77")),
            name: "Lan".into(),
            avatar_url: None,
            detail: "0900".into(),
        }),
        MessageBody::Location(Location {
            lat: "21.02".into(),
            lng: "105.85".into(),
            label: "Hồ Gươm".into(),
            ..Location::default()
        }),
        MessageBody::Poll(Poll {
            question: "Ăn gì?".into(),
            event: None,
            poll_id: Some(1),
        }),
        MessageBody::Poll(Poll {
            question: String::new(),
            event: Some("An voted".into()),
            poll_id: Some(1),
        }),
        MessageBody::Todo("Mua sữa".into()),
        MessageBody::Notice("Lan added An to the group".into()),
        MessageBody::Recalled,
        MessageBody::Unsupported {
            msg_type: "chat.zinstant".into(),
        },
        MessageBody::Call(CallRecord {
            outgoing: true,
            video: false,
            outcome: CallOutcome::Completed,
            duration_s: 30,
        }),
    ];
    bodies
        .into_iter()
        .enumerate()
        .map(|(i, body)| {
            let i = i as u64 + 1;
            let mut m = msg(i, "lan", i.cast_signed(), false);
            m.body = body;
            m
        })
        .collect()
}

/// Paints one notice in a pane `width` wide; returns the pill, the text's rect and the
/// row's rect, from the shapes actually drawn.
fn painted_notice(text: &str, width: f32) -> (Rect, Rect, Rect) {
    let mut m = msg(1, "lan", 0, false);
    m.body = MessageBody::Notice(text.into());
    let messages = [m];
    let specs = specs(&messages, true);
    let (state, conv) = (State::new(), ConvId::new("g"));
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    ctx.set_theme(egui::Theme::Dark);
    let fill = theme::palette_of(true).notice_bg;
    let mut rects = None;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let layout = layout_row(ui, &state, &messages[0], specs[0], width);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, layout.height()));
        paint_row(
            ui,
            &state,
            &conv,
            &[&messages[0]],
            specs[0],
            &layout,
            rect,
            &mut Vec::new(),
        );
        rects = Some((layout.height(), layout.bubble, rect));
    });
    out.textures_delta.clear();
    let (_, _, row) = rects.unwrap();
    let mut pill = None;
    let mut text_rect = None;
    for clipped in &out.shapes {
        match &clipped.shape {
            egui::Shape::Rect(r) if r.fill == fill => pill = Some(r.rect),
            egui::Shape::Text(t) => {
                text_rect = Some(t.galley.rect.translate(t.pos.to_vec2()));
            }
            _ => {}
        }
    }
    (pill.expect("a pill"), text_rect.expect("text"), row)
}

fn poll_event(uid: u64, poll: i64, minutes: i64) -> Message {
    let mut m = msg(uid, "lan", minutes, false);
    m.body = MessageBody::Poll(zalor_model::Poll {
        question: String::new(),
        event: Some("Lan voted in the poll: Lunch".into()),
        poll_id: Some(poll),
    });
    m
}

// ---- the log as a whole, headless ------------------------------------------------------

fn account() -> zalor_model::Account {
    zalor_model::Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }
}

fn incoming(i: i64, ts_base: i64) -> zalor_model::IncomingMessage {
    zalor_model::IncomingMessage {
        server_id: zalor_model::MsgId::new(format!("m{i}")),
        local_id: None,
        sender: UserId::new(if i % 3 == 0 { "me" } else { "lan" }),
        ts: Timestamp(ts_base + i * 60_000),
        body: MessageBody::Text(format!("message number {i} with some text to wrap around")),
        reactions: zalor_model::Reactions::default(),
    }
}

/// A state with conversations `a` and `b`, each with messages `from..to`.
fn chat_state(range: std::ops::Range<i64>) -> State {
    use zalor_model::{ClientEvent, ConversationKind};
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(account()));
    let conv = |id: &str| {
        zalor_model::Conversation::new(
            ConvId::new(id),
            ConversationKind::Group { member_count: 3 },
            id,
        )
    };
    state.apply(ClientEvent::ConversationsLoaded(vec![conv("a"), conv("b")]));
    for id in ["a", "b"] {
        state.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new(id),
            messages: range
                .clone()
                .map(|i| incoming(i, 1_700_000_000_000))
                .collect(),
            has_older: true,
        });
    }
    state
}

fn harness() -> egui::Context {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    ctx
}

fn frame(ctx: &egui::Context, log: &mut MessageLog, state: &State, conv: &str) -> Vec<LogAction> {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        ..Default::default()
    };
    let mut actions = Vec::new();
    let mut out = ctx.run_ui(raw, |ui| {
        actions = log.show(ui, state, &ConvId::new(conv));
    });
    out.textures_delta.clear();
    actions
}

/// One frame with `events`; the platform commands it produced.
fn frame_with(
    ctx: &egui::Context,
    log: &mut MessageLog,
    state: &State,
    events: Vec<egui::Event>,
) -> Vec<egui::output::OutputCommand> {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        log.show(ui, state, &ConvId::new("a"));
    });
    out.textures_delta.clear();
    out.platform_output.commands
}

fn pointer(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn text_state(text: &str) -> State {
    use zalor_model::{ClientEvent, ConversationKind};
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(account()));
    state.apply(ClientEvent::ConversationsLoaded(vec![
        zalor_model::Conversation::new(
            ConvId::new("a"),
            ConversationKind::Group { member_count: 3 },
            "a",
        ),
    ]));
    let mut m = incoming(1, 1_700_000_000_000);
    m.body = MessageBody::Text(text.into());
    state.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("a"),
        messages: vec![m],
        has_older: false,
    });
    state
}

// ---- divider, scroll button, sticky day, album caption ---------------------------------

/// A conversation `a` with `unread` unread messages, opened, with messages `range`
/// (every third one is the account's own).
fn unread_state(range: std::ops::Range<i64>, unread: u32) -> State {
    use zalor_model::{ClientEvent, ConversationKind};
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(account()));
    let mut c = zalor_model::Conversation::new(
        ConvId::new("a"),
        ConversationKind::Direct {
            peer: UserId::new("lan"),
        },
        "Lan",
    );
    c.unread = unread;
    state.apply(ClientEvent::ConversationsLoaded(vec![c]));
    state.open_conversation(&ConvId::new("a"));
    state.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("a"),
        messages: range.map(|i| incoming(i, 1_700_000_000_000)).collect(),
        has_older: false,
    });
    state
}

fn scroll_up(ctx: &egui::Context, log: &mut MessageLog, state: &State) {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        events: vec![
            egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 1500.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let conv = ConvId::new("a");
    let mut out = ctx.run_ui(raw, |ui| {
        log.show(ui, state, &conv);
    });
    out.textures_delta.clear();
    for _ in 0..60 {
        frame(ctx, log, state, "a");
    }
}

fn album_photo(uid: u64, caption: &str) -> Message {
    Message {
        uid,
        local_id: None,
        server_id: Some(zalor_model::MsgId::new(format!("p{uid}"))),
        sender: UserId::new("lan"),
        outgoing: false,
        ts: Timestamp(1_700_000_000_000 + i64::try_from(uid).unwrap()),
        body: MessageBody::Attachment(zalor_model::Attachment {
            kind: AttachmentKind::Image {
                width: 800,
                height: 600,
            },
            name: caption.into(),
            url: Some(format!("https://p.test/{uid}.jpg")),
            album: Some(zalor_model::Album {
                id: "alb".into(),
                index: u32::try_from(uid).unwrap(),
                total: 3,
            }),
            ..zalor_model::Attachment::default()
        }),
        status: DeliveryStatus::Sent,
        reactions: Reactions::default(),
        rev: 0,
    }
}

/// A row that panics while it is measured or painted says that it cannot be shown; the other
/// messages are shown, frame after frame.
#[test]
fn a_message_that_panics_when_drawn_is_replaced_by_a_line() {
    use super::guard::{PANIC_IN_LAYOUT, PANIC_IN_PAINT};
    for bad in [PANIC_IN_LAYOUT, PANIC_IN_PAINT] {
        let mut state = text_state("first");
        let mut broken = incoming(2, 1_700_000_000_000);
        broken.body = MessageBody::Text(bad.into());
        state.apply(zalor_model::ClientEvent::HistoryLoaded {
            conv: ConvId::new("a"),
            messages: vec![broken, incoming(3, 1_700_000_000_000)],
            has_older: false,
        });
        let ctx = harness();
        let mut log = MessageLog::default();
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                log.show(ui, &state, &ConvId::new("a"));
            });
            out.textures_delta.clear();
            let painted: Vec<String> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            let has = |wanted: &str| painted.iter().any(|t| t.contains(wanted));
            assert!(has(crate::i18n::t("msg.cannot_show")), "{bad}: {painted:?}");
            assert!(has("first") && has("number 3"), "{bad}: {painted:?}");
            assert!(!has(bad), "{bad}");
        }
    }
}

/// A received picture that declares more than is decoded, whatever its format, is a warning
/// tile that says its size; the chat opens and the other messages are shown.
#[test]
fn an_oversized_picture_is_a_tile_with_its_size() {
    for (name, bytes) in crate::picture::tests::bombs() {
        let mut state = text_state("first");
        let url = "https://cdn.test/bomb";
        let mut sent = incoming(2, 1_700_000_000_000);
        sent.body = MessageBody::Attachment(zalor_model::Attachment {
            kind: AttachmentKind::Gif {
                width: 200,
                height: 200,
            },
            url: Some(url.into()),
            thumb_url: Some(url.into()),
            ..zalor_model::Attachment::default()
        });
        state.apply(zalor_model::ClientEvent::HistoryLoaded {
            conv: ConvId::new("a"),
            messages: vec![sent],
            has_older: false,
        });
        assert!(state.request_media(url).is_some(), "{name}");
        state.apply(zalor_model::ClientEvent::MediaLoaded {
            url: url.into(),
            bytes,
        });
        let ctx = harness();
        let mut log = MessageLog::default();
        // The decoder is a thread of its own: draw until it has answered.
        let started = std::time::Instant::now();
        loop {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                log.show(ui, &state, &ConvId::new("a"));
            });
            out.textures_delta.clear();
            let size = crate::media::oversized(&ctx, url);
            let painted: Vec<String> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            if let Some((w, h)) = size
                && painted.contains(&format!("{w} \u{d7} {h}"))
            {
                assert!(painted.iter().any(|t| t.contains("first")), "{name}");
                break;
            }
            assert!(started.elapsed().as_secs() < 60, "{name}: {painted:?}");
            std::thread::yield_now();
        }
    }
}
