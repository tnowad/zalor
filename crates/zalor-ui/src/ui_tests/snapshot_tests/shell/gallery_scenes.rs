//! The gallery at phone and desktop sizes. With `ZALOR_SNAPSHOT_DIR` set the pictures are saved.

use zalor_model::gallery::{GalleryEvent, SimilarGroup, SimilarPicture};
use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, ConvId, Conversation, ConversationKind,
    IncomingMessage, MessageBody, MsgId, Profile, Reactions, Timestamp, UserId,
};

use super::{PICTURES, Shell, me, scenes};
use crate::i18n::{Lang, with_lang};
use crate::model::ModelCore;

fn attachment(kind: AttachmentKind, name: &str, url: String) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind,
        name: name.into(),
        size: 1_200_000,
        url: Some(url),
        thumb_url: None,
        full_url: None,
        duration_ms: 0,
        album: None,
        folder: false,
        urgency: None,
    })
}

fn colour(n: u32) -> [u8; 3] {
    let part = |k: u32| u8::try_from((n * k) % 200 + 30).unwrap_or(128);
    [part(47), part(89), part(131)]
}

fn setup(core: &mut ModelCore) {
    core.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    core.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("lan"),
        display_name: "Nguyễn Thị Lan".into(),
        avatar_url: None,
    }]));
    core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("g"),
        ConversationKind::Group { member_count: 3 },
        "Gia đình",
    )]));
    let now = chrono::Utc::now().timestamp_millis();
    let day = 86_400_000_i64;
    let send = |core: &mut ModelCore, n: u32, ts: i64, body: MessageBody| {
        core.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("g"),
            message: IncomingMessage {
                server_id: MsgId::new(format!("{n}")),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(ts),
                body,
                reactions: Reactions::default(),
            },
        });
    };
    for n in 0..60_u32 {
        let url = format!("https://photo.zdn.vn/{n}.png");
        let picture = scenes::png(96, 96, colour(n), colour(n + 7));
        PICTURES.with(|p| p.borrow_mut().insert(url.clone(), picture));
        let kind = AttachmentKind::Image {
            width: 96,
            height: 96,
        };
        // A few from this date last year, the rest spread over some months.
        let ts = match n {
            0..4 => now - 365 * day - i64::from(n),
            _ => now - i64::from(n) * 3 * day,
        };
        send(core, n, ts, attachment(kind, "", url));
    }
    let file = attachment(
        AttachmentKind::File,
        "Báo cáo quý 4 (bản cuối).pdf",
        "https://file.zdn.vn/f".into(),
    );
    send(core, 100, now - day, file);
    send(
        core,
        101,
        now - 2 * day,
        MessageBody::Text("https://example.com/bai-viet".into()),
    );
}

fn save(shell: &Shell, name: &str) {
    if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
        shell.canvas().save(&std::path::Path::new(&dir).join(name));
    }
}

#[test]
fn the_gallery_draws_at_every_size() {
    for size in [[320, 568], [360, 800], [800, 360], [1280, 800]] {
        let mut shell = Shell::build(setup, &[], size);
        shell.app.show_gallery();
        shell.settle();
        let [w, h] = size;
        save(&shell, &format!("gallery-{w}x{h}.png"));
        shell.click_text("Select");
        shell.frames(3);
        save(&shell, &format!("gallery-select-{w}x{h}.png"));
        shell.app.show_gallery_review();
        let picture = |n: u32| SimilarPicture {
            url: format!("https://photo.zdn.vn/{n}.png"),
            size: 1_200_000,
            width: 1920,
            height: 1080,
            preview_width: 16,
            preview_height: 9,
            preview: colour(3)
                .iter()
                .chain(&[255])
                .copied()
                .cycle()
                .take(16 * 9 * 4)
                .collect::<Vec<_>>()
                .into(),
        };
        // The answer is taken only when it was asked for.
        shell.model.lock().state_mut().find_similar_pictures();
        shell
            .model
            .lock()
            .apply(ClientEvent::Gallery(GalleryEvent::Similar {
                groups: vec![SimilarGroup {
                    exact: true,
                    pictures: vec![picture(10), picture(11), picture(12)],
                }],
                looked: 3,
            }));
        shell.frames(5);
        save(&shell, &format!("gallery-review-{w}x{h}.png"));
    }
}

/// The dialogs and the notice; in the dark theme, in Vietnamese and at twice the size (the
/// window then has half the points).
#[test]
fn the_gallery_dialogs_draw_in_every_variant() {
    let variants: [(&str, Lang, bool, usize); 4] = [
        ("en", Lang::En, false, 1),
        ("dark", Lang::En, true, 1),
        ("vi", Lang::Vi, false, 1),
        ("vi-200", Lang::Vi, false, 2),
    ];
    for (name, lang, dark, scale) in variants {
        for size in [[320, 568], [360, 800], [800, 600], [1280, 800]] {
            // Twice the size is not offered where it would leave less than a phone's width.
            if size[0] / scale < 320 {
                continue;
            }
            with_lang(lang, || {
                let [w, h] = size;
                let mut shell = Shell::build(setup, &[], [w / scale, h / scale]);
                shell.set_dark(dark);
                shell.app.show_gallery();
                shell.settle();
                let file = |what: &str| format!("gallery-{name}-{what}-{w}x{h}.png");
                save(&shell, &file("list"));
                shell.app.show_gallery_notice();
                shell.settle();
                save(&shell, &file("notice"));
                for dialog in ["forward", "delete", "remove", "memories"] {
                    shell.app.show_gallery_dialog(dialog);
                    shell.frames(40);
                    save(&shell, &file(dialog));
                }
            });
        }
    }
}
