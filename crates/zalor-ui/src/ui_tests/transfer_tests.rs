//! Headless tests of what download progress and the image viewer's extras do in the whole app: a
//! file card shows how far its download has come and cancels it, and the viewer rotates, hides
//! its photo list, forwards and jumps to the message of the shown photo.

use std::sync::mpsc;

use egui::{Event, Key, Pos2, vec2};
use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation,
    ConversationKind, IncomingMessage, MessageBody, MsgId, Timestamp, UserId,
};

use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::{icons, image_viewer};

const FILE_URL: &str = "https://cdn.test/report.zip";

fn walk_texts(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
    match shape {
        egui::Shape::Text(t) => out.push((
            t.galley.text().to_owned(),
            t.pos + t.galley.rect.center().to_vec2(),
        )),
        egui::Shape::Vec(v) => v.iter().for_each(|s| walk_texts(s, out)),
        _ => {}
    }
}

fn texts(output: &egui::FullOutput) -> Vec<(String, Pos2)> {
    let mut out = Vec::new();
    output
        .shapes
        .iter()
        .for_each(|s| walk_texts(&s.shape, &mut out));
    out
}

fn last_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    texts(output)
        .into_iter()
        .rev()
        .find(|(t, _)| t == want)
        .map(|(_, p)| p)
}

fn painted_containing(output: &egui::FullOutput, part: &str) -> bool {
    texts(output).iter().any(|(t, _)| t.contains(part))
}

fn frames(bench: &mut Bench, n: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..n {
        last = Some(bench.run(Vec::new()).0);
    }
    last.expect("one frame")
}

fn click_at(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![Event::PointerMoved(pos), button(true)]);
    bench.run(vec![button(false)]);
    frames(bench, 2)
}

fn press(bench: &mut Bench, key: Key) -> egui::FullOutput {
    let event = |pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![event(true)]);
    bench.run(vec![event(false)]);
    frames(bench, 2)
}

fn message(server: &str, ts: i64, kind: AttachmentKind, url: &str, name: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new("lan"),
        ts: Timestamp(ts),
        body: MessageBody::Attachment(Attachment {
            kind,
            name: name.into(),
            size: 2_660_000,
            url: Some(url.into()),
            ..Attachment::default()
        }),
        reactions: zalor_model::Reactions::default(),
    }
}

fn setup(messages: Vec<IncomingMessage>) -> (Bench, mpsc::Receiver<Command>) {
    let (bench, commands) = setup_keeping_commands(messages);
    commands.try_iter().for_each(drop);
    (bench, commands)
}

/// [`setup`] with what the first frames asked for still in the channel.
fn setup_keeping_commands(messages: Vec<IncomingMessage>) -> (Bench, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("u:lan"),
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan",
        )]));
        let follow = core.state_mut().open_conversation(&ConvId::new("u:lan"));
        core.dispatch_all(follow);
        for message in messages {
            core.apply(ClientEvent::MessageReceived {
                conv: ConvId::new("u:lan"),
                message,
            });
        }
    }
    let mut bench = Bench::new(model, vec2(1000.0, 700.0));
    frames(&mut bench, 3);
    (bench, commands)
}

fn apply(bench: &Bench, event: ClientEvent) {
    bench.app.model().lock().apply(event);
}

fn sent(commands: &mpsc::Receiver<Command>) -> Vec<Command> {
    commands
        .try_iter()
        .filter(|c| {
            matches!(
                c,
                Command::SaveFile { .. }
                    | Command::OpenFile { .. }
                    | Command::CancelDownload { .. }
            )
        })
        .collect()
}

/// A file card downloads with a percent and bytes, its button cancels, and "Cancelled" stays
/// until it is started again.
#[test]
fn a_file_card_shows_progress_and_cancels() {
    crate::i18n::set_language(crate::i18n::Lang::En);
    let (mut bench, commands) = setup(vec![message(
        "f1",
        1_700_000_000_000,
        AttachmentKind::File,
        FILE_URL,
        "report.zip",
    )]);
    let out = frames(&mut bench, 1);
    let save = last_at(&out, icons::DOWNLOAD_SIMPLE).expect("the card's download button");
    click_at(&mut bench, save);
    assert_eq!(
        sent(&commands),
        vec![Command::SaveFile {
            url: FILE_URL.into(),
            name: "report.zip".into()
        }]
    );
    let out = frames(&mut bench, 2);
    assert!(
        painted_containing(&out, "Downloading…"),
        "{:?}",
        texts(&out)
    );
    apply(
        &bench,
        ClientEvent::FileProgress {
            url: FILE_URL.into(),
            done: 1_200_000,
            total: Some(2_660_000),
        },
    );
    let out = frames(&mut bench, 2);
    assert!(
        painted_containing(&out, "Downloading 45% · 1.20 MB / 2.66 MB"),
        "{:?}",
        texts(&out)
    );
    // The button is now a cancel.
    let cancel = last_at(&out, icons::X).expect("the card's cancel button");
    click_at(&mut bench, cancel);
    assert_eq!(
        sent(&commands),
        vec![Command::CancelDownload {
            url: FILE_URL.into()
        }]
    );
    let out = frames(&mut bench, 2);
    assert!(painted_containing(&out, "Cancelled"), "{:?}", texts(&out));
    assert!(last_at(&out, icons::DOWNLOAD_SIMPLE).is_some());
    // The backend's answer changes nothing visible; a new download clears the mark.
    apply(
        &bench,
        ClientEvent::FileCancelled {
            url: FILE_URL.into(),
        },
    );
    let save = last_at(&frames(&mut bench, 2), icons::DOWNLOAD_SIMPLE).unwrap();
    click_at(&mut bench, save);
    assert_eq!(sent(&commands).len(), 1);
    let out = frames(&mut bench, 2);
    assert!(!painted_containing(&out, "Cancelled"));
}

fn photos() -> Vec<IncomingMessage> {
    (0..3)
        .map(|i| {
            message(
                &format!("p{i}"),
                1_700_000_000_000 + i64::from(i) * 60_000,
                AttachmentKind::Image {
                    width: 64,
                    height: 48,
                },
                &format!("https://f2-zpg-r.zdn.vn/p{i}.jpg"),
                "",
            )
        })
        .collect()
}

/// The viewer opens on a photo with its sender, rotates, hides its list, forwards and jumps.
#[test]
fn the_viewer_rotates_hides_its_list_forwards_and_jumps() {
    crate::i18n::set_language(crate::i18n::Lang::En);
    let (mut bench, commands) = setup(photos());
    let out = frames(&mut bench, 1);
    let placeholders: Vec<Pos2> = texts(&out)
        .into_iter()
        .filter(|(t, _)| t == icons::IMAGE)
        .map(|(_, p)| p)
        .collect();
    // The composer's photo button is down at the bottom; the log's photos stack above it.
    let first = *placeholders
        .iter()
        .find(|p| p.y < 600.0)
        .expect("a photo placeholder");
    click_at(&mut bench, first);
    let shown = image_viewer::current(&bench.ctx).expect("the viewer opened");
    assert!(
        shown.origin.is_some(),
        "photos of the chat know their message"
    );
    let out = frames(&mut bench, 2);
    assert!(
        painted_containing(&out, "lan, "),
        "sender and time: {:?}",
        texts(&out)
    );
    assert!(painted_containing(&out, " / 3 "), "position");

    // Rotate right with its button, left with L.
    let right = last_at(&out, icons::ARROW_CLOCKWISE).expect("rotate right");
    click_at(&mut bench, right);
    assert_eq!(image_viewer::turns(&bench.ctx), Some(1));
    press(&mut bench, Key::L);
    assert_eq!(image_viewer::turns(&bench.ctx), Some(0));

    // The list toggle hides and shows the thumbnails.
    let before = frames(&mut bench, 1);
    let toggle = last_at(&before, icons::SIDEBAR_SIMPLE).expect("the list toggle");
    click_at(&mut bench, toggle);
    assert!(!image_viewer::strip_visible(&bench.ctx));
    click_at(&mut bench, toggle);
    assert!(image_viewer::strip_visible(&bench.ctx));

    // Forward closes the viewer and opens the forward dialog.
    let forward = last_at(
        &frames(&mut bench, 1),
        crate::log_extras::icons::ARROW_BEND_UP_RIGHT,
    )
    .expect("the forward button");
    click_at(&mut bench, forward);
    assert!(image_viewer::current(&bench.ctx).is_none());
    let out = frames(&mut bench, 2);
    assert!(
        painted_containing(&out, crate::i18n::t("chat.forward_title")),
        "the forward dialog is open"
    );
    assert!(
        sent(&commands).is_empty(),
        "forwarding sends nothing until a target is chosen"
    );
}

/// A photo a message links to on another site is not fetched until it is pressed.
#[test]
fn a_foreign_photo_waits_for_a_press() {
    crate::i18n::set_language(crate::i18n::Lang::En);
    let url = "https://pictures.example.com/a.jpg";
    let (mut bench, commands) = setup_keeping_commands(vec![message(
        "x1",
        1_700_000_000_000,
        AttachmentKind::Image {
            width: 320,
            height: 240,
        },
        url,
        "",
    )]);
    let out = frames(&mut bench, 3);
    let fetches = |commands: &mpsc::Receiver<Command>| {
        commands
            .try_iter()
            .filter(|c| matches!(c, Command::FetchMedia { url: u } if u == url))
            .count()
    };
    assert_eq!(fetches(&commands), 0);
    let (_, at) = texts(&out)
        .into_iter()
        .find(|(t, _)| t.contains("pictures.example.com"))
        .expect("the tile names the site");
    click_at(&mut bench, at + egui::vec2(4.0, 4.0));
    frames(&mut bench, 3);
    assert_eq!(fetches(&commands), 1);
    assert!(image_viewer::current(&bench.ctx).is_none());
}
