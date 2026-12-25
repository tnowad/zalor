//! The pictures of the README and the guide (docs/screenshots). Everything in them is invented:
//! no real people, phone numbers, photos or Zalo artwork.
//!
//! `scripts/screenshots.sh` makes them all again.

use super::*;
use crate::i18n::{Lang, with_lang};

const DESKTOP: [usize; 2] = [1280, 800];
const PHONE: [usize; 2] = [360, 740];

/// The made-up words of one language.
struct Words {
    me: &'static str,
    friends: [&'static str; 2],
    group: &'static str,
    /// (name, group, unread, preview, minutes ago)
    chats: [(&'static str, bool, u32, &'static str, i64); 7],
    talk: [&'static str; 5],
    file: &'static str,
}

const VI: Words = Words {
    me: "Bạn Thử",
    friends: ["Mận", "Tùng"],
    group: "Nhóm leo núi cuối tuần",
    chats: [
        ("Chị Mận", false, 2, "Mai mình gặp nhau lúc 7 giờ nhé", 12),
        (
            "Lớp tiếng Anh tối thứ Năm",
            true,
            5,
            "Tuần này học phòng 204",
            48,
        ),
        (
            "Anh Tùng sửa xe",
            false,
            0,
            "Xe xong rồi, chiều qua lấy nhé",
            3 * 60,
        ),
        (
            "Tổ dân phố số 3",
            true,
            0,
            "Lịch họp đã dán ở bảng tin",
            5 * 60,
        ),
        (
            "Góc đổi sách",
            true,
            1,
            "Ai còn cuốn truyện thiếu nhi không?",
            9 * 60,
        ),
        ("Cô Sen", false, 0, "Cảm ơn em nhiều!", 27 * 60),
        ("Bếp nhà mình", true, 0, "Tối nay ăn canh chua", 50 * 60),
    ],
    talk: [
        "Chủ nhật này đi đường rừng phía bắc nhé, khoảng 8 km.",
        "Hôm trước mình chụp được ở đỉnh đồi nè",
        "Đẹp quá! Mình đi được.",
        "Mình mang nước cho cả nhóm.",
        "Nhớ mang áo mưa, buổi chiều có thể mưa.",
    ],
    file: "lich-trinh-chu-nhat.pdf",
};

const EN: Words = Words {
    me: "Test Person",
    friends: ["Maple", "Rowan"],
    group: "Weekend hiking club",
    chats: [
        ("Maple", false, 2, "See you tomorrow at seven", 12),
        (
            "Thursday evening Spanish",
            true,
            5,
            "We're in room 204 this week",
            48,
        ),
        ("Rowan bike repair", false, 0, "Your bike is ready", 3 * 60),
        (
            "Elm Street neighbours",
            true,
            0,
            "Meeting notes are on the board",
            5 * 60,
        ),
        (
            "Book swap corner",
            true,
            1,
            "Anyone have a children's book?",
            9 * 60,
        ),
        ("Ms Aster", false, 0, "Thank you so much!", 27 * 60),
        ("Home kitchen", true, 0, "Soup tonight", 50 * 60),
    ],
    talk: [
        "Let's take the north forest trail on Sunday, about 8 km.",
        "I took this from the top of the hill last time",
        "Beautiful! Count me in.",
        "I'll bring water for everyone.",
        "Bring a raincoat, it may rain in the afternoon.",
    ],
    file: "sunday-plan.pdf",
};

const PICTURE: &str = "https://cdn.test/hills.png";

/// A drawn landscape: sky, sun and two hills.
fn hills() -> Vec<u8> {
    let (w, h) = (320_u32, 200_u32);
    let picture = image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let far = 0.55 + 0.12 * (fx * 7.0).sin();
        let near = 0.72 + 0.10 * (fx * 4.0 + 2.0).sin();
        let sun = (fx - 0.78).powi(2) * 2.56 + (fy - 0.22).powi(2) < 0.008;
        image::Rgb(if fy > near {
            [52, 112, 78]
        } else if fy > far {
            [96, 150, 120]
        } else if sun {
            [255, 214, 110]
        } else {
            [150 + (fy * 120.0) as u8, 200 + (fy * 60.0) as u8, 240]
        })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode the picture");
    out.into_inner()
}

#[expect(
    clippy::too_many_lines,
    reason = "one literal per sample chat and message"
)]
fn setup(core: &mut ModelCore, words: &Words, opened: bool) {
    core.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: words.me.into(),
        phone: None,
        avatar_url: None,
    }));
    core.apply(ClientEvent::Connection(
        zalor_model::ConnectionState::Online,
    ));
    core.apply(ClientEvent::ProfilesLoaded(
        words
            .friends
            .iter()
            .enumerate()
            .map(|(i, name)| Profile {
                user_id: UserId::new(format!("f{i}")),
                display_name: (*name).into(),
                avatar_url: None,
            })
            .collect(),
    ));
    let now = chrono::Local::now().timestamp_millis();
    let chat = |id: String, name: &str, group: bool, unread, sender: &str, text: &str, ago| {
        let kind = if group {
            ConversationKind::Group { member_count: 6 }
        } else {
            ConversationKind::Direct {
                peer: UserId::new(id.clone()),
            }
        };
        let mut c = Conversation::new(ConvId::new(id), kind, name);
        c.unread = unread;
        c.last_activity = Timestamp(now - ago * 60_000);
        c.last_message = Some(Preview {
            sender: UserId::new(sender),
            text: text.to_owned(),
            ts: c.last_activity,
        });
        if group {
            c.top_members = words
                .friends
                .iter()
                .map(|n| TopMember {
                    user_id: UserId::new(*n),
                    name: (*n).into(),
                    avatar_url: None,
                })
                .collect();
        }
        c
    };
    let mut list = vec![chat(
        "g:0".into(),
        words.group,
        true,
        0,
        "f1",
        words.talk[4],
        2,
    )];
    list.extend(
        words
            .chats
            .iter()
            .enumerate()
            .map(|(i, &(name, group, unread, text, ago))| {
                chat(format!("c:{i}"), name, group, unread, "f0", text, ago)
            }),
    );
    core.apply(ClientEvent::ConversationsLoaded(list));
    if !opened {
        return;
    }
    open(core, "g:0");
    let text = |t: &str| MessageBody::Text(t.into());
    let at = |ago: i64| Timestamp(now - ago * 60_000);
    let mut liked = msg(3, "me", at(6), text(words.talk[2]));
    liked.reactions.add("\u{2764}", &UserId::new("f0"), 1);
    liked.reactions.add("\u{1F44D}", &UserId::new("f1"), 1);
    core.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("g:0"),
        messages: vec![
            msg(1, "f1", at(11), text(words.talk[0])),
            msg(2, "f0", at(9), photo(PICTURE, 320, 200)),
            msg(6, "f0", at(8), text(words.talk[1])),
            liked,
            msg(4, "me", at(5), file(words.file, 184_000)),
            msg(
                5,
                "f1",
                at(2),
                MessageBody::RichText(zalor_model::RichText {
                    text: words.talk[4].into(),
                    quote: Some(zalor_model::ReplyQuote {
                        sender: Some(me()),
                        msg: Some(MsgId::new("s3")),
                        text: words.talk[2].into(),
                        thumb_url: None,
                    }),
                    ..zalor_model::RichText::default()
                }),
            ),
        ],
        has_older: false,
    });
}

fn photo(url: &str, width: u32, height: u32) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind: AttachmentKind::Image { width, height },
        url: Some(url.into()),
        full_url: Some(url.into()),
        ..Attachment::default()
    })
}

/// Writes the canvas as a PNG, compressed as far as the format goes.
fn write(canvas: &Canvas, path: &std::path::Path) {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let [w, h] = canvas.size;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let c = canvas.pixel(x, y);
            rgb.extend([c.r(), c.g(), c.b()]);
        }
    }
    let file = std::fs::File::create(path).expect("create the picture");
    PngEncoder::new_with_quality(file, CompressionType::Best, FilterType::Adaptive)
        .write_image(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8)
        .expect("write the picture");
}

#[test]
#[ignore = "writes docs/screenshots; run scripts/screenshots.sh"]
fn readme_screenshots() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/screenshots");
    std::fs::create_dir_all(&dir).expect("the screenshot folder");
    PICTURES.with(|p| p.borrow_mut().insert(PICTURE.into(), hills()));
    // (file, language, dark, size, a chat is open)
    let shots = [
        ("desktop-light-vi", Lang::Vi, false, DESKTOP, true),
        ("desktop-dark-en", Lang::En, true, DESKTOP, true),
        ("phone-chats-light-vi", Lang::Vi, false, PHONE, false),
        ("phone-chat-dark-vi", Lang::Vi, true, PHONE, true),
        ("phone-chats-dark-en", Lang::En, true, PHONE, false),
        ("phone-chat-light-en", Lang::En, false, PHONE, true),
    ];
    for (name, lang, dark, size, opened) in shots {
        with_lang(lang, || {
            let words = match lang {
                Lang::Vi => &VI,
                Lang::En => &EN,
            };
            let mut shell = Shell::build(|core| setup(core, words, opened), &[], size);
            // A fresh window whose settings have the "sync recent messages" banner off.
            shell.app =
                UiApp::new(shell.model.clone()).with_app_prefs(crate::app_prefs::AppPrefs {
                    sync_suggest: false,
                    ..Default::default()
                });
            shell.set_dark(dark);
            shell.settle();
            // Let the floating day label fade.
            shell.idle(5.0);
            write(&shell.canvas(), &dir.join(format!("{name}.png")));
        });
    }
}
