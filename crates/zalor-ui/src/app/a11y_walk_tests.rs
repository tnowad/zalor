//! A walk through the main screens as a screen reader and a keyboard meet them: everything
//! that can be reached has a name and a role, and messages and chat rows read as sentences.

use std::collections::BTreeSet;

use egui::accesskit::{Action, Role, TreeUpdate};
use zalor_model::{
    Attachment, AttachmentKind, ClientEvent, ContactCard, ConvId, IncomingMessage, LinkPreview,
    ListEvent, Location, MessageBody, MsgId, Reactions, Sticker, Timestamp, UserId,
};

use super::back::tests::{CONV, Screen, record};
use crate::dialogs::{Dialog, Page};
use crate::rail::Section;

const SIZES: [(f32, f32); 3] = [(1280.0, 800.0), (360.0, 800.0), (320.0, 568.0)];

/// What can take the keyboard or the reader's focus and has nothing to say for itself.
fn nameless(update: &TreeUpdate) -> Vec<String> {
    let has = |s: Option<&str>| s.is_some_and(|s| !s.trim().is_empty());
    let mut found = Vec::new();
    for (_, node) in &update.nodes {
        if !node.supports_action(Action::Focus) || node.is_hidden() {
            continue;
        }
        let field = matches!(
            node.role(),
            Role::TextInput | Role::MultilineTextInput | Role::SearchInput | Role::PasswordInput
        );
        // What is typed in a field is not its name.
        let named = has(node.label())
            || has(node.placeholder())
            || !field && has(node.value())
            || !node.labelled_by().is_empty();
        if !named || matches!(node.role(), Role::Unknown | Role::GenericContainer) {
            found.push(format!(
                "{:?} {:?} at {:?}",
                node.role(),
                node.label(),
                node.bounds()
            ));
        }
    }
    found
}

fn message(n: i64, sender: &str, body: MessageBody) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("a{n}")),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(1_700_000_100_000 + n * 1000),
        body,
        reactions: Reactions::default(),
    }
}

fn file(kind: AttachmentKind, name: &str) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind,
        name: name.into(),
        size: 2000,
        url: Some(format!("https://files.test/{name}")),
        ..Attachment::default()
    })
}

/// A chat with one message of each usual kind.
fn mixed(size: (f32, f32)) -> Screen {
    let mut s = Screen::new(size.0);
    s.size.y = size.1;
    s.ctx.enable_accesskit();
    s.rig
        .events
        .send(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    let mut liked = message(1, "lan", MessageBody::Text("Xin chào cả nhà".into()));
    liked.reactions.add("/-heart", &UserId::new("me"), 1);
    let picture = AttachmentKind::Image {
        width: 400,
        height: 300,
    };
    let bodies = [
        file(picture, "Biển Nha Trang"),
        file(AttachmentKind::File, "báo cáo.pdf"),
        file(AttachmentKind::Voice, ""),
        MessageBody::Sticker(Sticker {
            id: 1,
            category: 1,
            url: None,
        }),
        MessageBody::Link(LinkPreview {
            url: "https://example.test/a".into(),
            title: "Một bài viết".into(),
            ..LinkPreview::default()
        }),
        MessageBody::Contact(ContactCard {
            name: "Minh".into(),
            user_id: Some(UserId::new("minh")),
            ..ContactCard::default()
        }),
        MessageBody::Location(Location {
            label: "Chợ Bến Thành".into(),
            ..Location::default()
        }),
        MessageBody::Text("xem https://example.test/b".into()),
        MessageBody::Recalled,
    ];
    let mut messages = vec![liked];
    for (i, body) in (2i64..).zip(bodies) {
        messages.push(message(i, if i % 2 == 0 { "me" } else { "lan" }, body));
    }
    s.rig.events.send(ClientEvent::HistoryLoaded {
        conv: ConvId::new(CONV),
        messages,
        has_older: false,
    });
    s.settle();
    s
}

fn labels(update: &TreeUpdate) -> Vec<String> {
    update
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().or_else(|| n.value()).map(str::to_owned))
        .collect()
}

#[track_caller]
fn check(s: &mut Screen, what: &str, found: &mut BTreeSet<String>) {
    s.settle();
    for problem in nameless(&s.tree()) {
        found.insert(format!("{what}: {problem}"));
    }
}

#[test]
fn every_stop_on_the_main_screens_has_a_name_and_a_role() {
    let mut found = BTreeSet::new();
    for size in SIZES {
        let at = |what: &str| format!("{}x{} {what}", size.0, size.1);
        let mut s = mixed(size);
        check(&mut s, &at("chat list"), &mut found);
        s.open_chat();
        check(&mut s, &at("chat"), &mut found);
        s.rig.app.info_drawer = true;
        check(&mut s, &at("details"), &mut found);
        s.rig.app.info_drawer = false;
        s.rig.app.conversation.toggle_search();
        check(&mut s, &at("search in the chat"), &mut found);
        s.rig.app.conversation.close_search();
        let uid = s.message();
        crate::msg_select::begin(&s.ctx, CONV, uid);
        check(&mut s, &at("selecting"), &mut found);
        crate::msg_select::cancel(&s.ctx);
        record(&mut s);
        check(&mut s, &at("recording"), &mut found);
        s.rig.app.conversation.open_forward(ConvId::new(CONV), uid);
        check(&mut s, &at("forward"), &mut found);

        for page in [
            Page::General,
            Page::Notifications,
            Page::Privacy,
            Page::Shortcuts,
            Page::Calls,
            Page::Storage,
            Page::Sync,
            Page::Help,
            Page::About,
        ] {
            let mut s = mixed(size);
            s.rig.app.dialog = Some(Dialog::Settings(page));
            check(&mut s, &at(&format!("{page:?}")), &mut found);
        }
        for dialog in [Dialog::Shortcuts, Dialog::Account] {
            let mut s = mixed(size);
            s.rig.app.dialog = Some(dialog);
            check(&mut s, &at(&format!("{dialog:?}")), &mut found);
        }
        for section in [
            Section::Contacts,
            Section::Starred,
            Section::Cloud,
            Section::Todo,
        ] {
            let mut s = mixed(size);
            s.rig.app.section = section;
            check(&mut s, &at(&format!("{section:?}")), &mut found);
        }
        let mut s = mixed(size);
        s.rig.app.noti_open = true;
        check(&mut s, &at("notifications"), &mut found);
        let mut s = mixed(size);
        s.rig.app.toggle_palette();
        check(&mut s, &at("palette"), &mut found);
        // The composer's panels.
        for icon in [crate::icons::SMILEY, crate::icons::STICKER] {
            let mut s = mixed(size);
            s.open_chat();
            s.click(icon);
            check(&mut s, &at(&format!("panel {icon:?}")), &mut found);
        }
        let mut s = mixed(size);
        s.open_chat();
        let item = crate::image_viewer::ViewerItem {
            url: "https://p.test/a.png".into(),
            name: "a.png".into(),
            thumb_url: String::new(),
            origin: None,
        };
        crate::image_viewer::open(&s.ctx, vec![item.clone(), item], 0);
        check(&mut s, &at("picture"), &mut found);
    }
    assert!(
        found.is_empty(),
        "{} unnamed:\n{}",
        found.len(),
        found.into_iter().collect::<Vec<_>>().join("\n")
    );
}

/// The check above can fail: a button with nothing to read is found.
#[test]
fn a_stop_without_a_name_is_found() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    });
    out.textures_delta.clear();
    let update = out.platform_output.accesskit_update.expect("a tree");
    assert_eq!(nameless(&update).len(), 1);
}

#[test]
fn chat_rows_and_messages_read_as_sentences() {
    crate::i18n::with_lang(crate::i18n::Lang::En, || {
        let mut s = mixed((1280.0, 2400.0));
        s.open_chat();
        let said = labels(&s.tree());
        let has = |want: &[&str]| {
            assert!(
                said.iter().any(|l| want.iter().all(|w| l.contains(w))),
                "{want:?} in {said:#?}"
            );
        };
        // The row in the chat list.
        has(&["Nhóm, group", "Message recalled"]);
        // Who, what, and what happened to it.
        has(&["You, ", "Photo, Biển Nha Trang", "Sent"]);
        has(&["File, báo cáo.pdf"]);
        has(&["Voice message"]);
        has(&["Sticker"]);
        has(&["Location, Chợ Bến Thành"]);
        has(&["Contact card, Minh"]);
        has(&["Xin chào cả nhà", "1 reactions"]);
    });
}

/// A hidden chat and a locked window leave nothing behind for a screen reader.
#[test]
fn what_is_not_on_screen_is_not_in_the_tree() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    let secret = "xem https://example.test/b";
    assert!(labels(&s.tree()).iter().any(|l| l.contains(secret)));
    s.rig
        .events
        .send(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            CONV,
        )])));
    s.settle();
    s.settle();
    let after = labels(&s.tree());
    assert!(
        !after
            .iter()
            .any(|l| l.contains(secret) || l.contains("Nhóm")),
        "{after:#?}"
    );
}

/// Text in the smallest window that is cut at a side, or by an ellipsis.
fn cut_off(s: &Screen) -> Vec<String> {
    fn walk(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => {
                let at = t.galley.rect.translate(t.pos.to_vec2());
                let shown = at.intersect(clip);
                let sideways = shown.is_positive()
                    && (at.left() < clip.left() - 1.0 || at.right() > clip.right() + 1.0);
                if sideways || shown.is_positive() && t.galley.elided {
                    out.push(format!("{:?} {at:?} in {clip:?}", t.galley.text()));
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in s.painted() {
        walk(&c.shape, c.clip_rect, &mut out);
    }
    out
}

#[test]
fn the_largest_text_fits_the_smallest_window() {
    for lang in [crate::i18n::Lang::En, crate::i18n::Lang::Vi] {
        crate::i18n::with_lang(lang, || {
            let large = || {
                let mut s = mixed((320.0, 568.0));
                s.rig.app.app_prefs.chat.text_size = 3;
                s.settle();
                s
            };
            let mut found = BTreeSet::new();
            let mut look = |s: &mut Screen, what: &str| {
                s.settle();
                found.extend(cut_off(s).into_iter().map(|c| format!("{what}: {c}")));
            };
            let mut s = large();
            look(&mut s, "list");
            s.open_chat();
            look(&mut s, "chat");
            for page in [
                Page::General,
                Page::Notifications,
                Page::Privacy,
                Page::Shortcuts,
                Page::Calls,
                Page::Storage,
                Page::Sync,
                Page::Help,
                Page::About,
            ] {
                s.rig.app.dialog = Some(Dialog::Settings(page));
                look(&mut s, &format!("{page:?}"));
            }
            assert!(found.is_empty(), "{found:#?}");
        });
    }
}
