use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use zalor_model::compose::{Mention, MentionKind, RichText};
use zalor_model::{
    Attachment, AttachmentKind, ConvId, IncomingMessage, MessageBody, MsgId, Reactions, ReplyQuote,
    Timestamp, UserId,
};

use super::*;

/// 2026-01-02 03:04:00 UTC.
const T0: i64 = 1_767_323_040_000;

#[derive(Default)]
struct Fake {
    messages: Vec<IncomingMessage>,
    names: HashMap<UserId, String>,
    files: HashMap<String, PathBuf>,
    passes: RefCell<u32>,
    locked: std::collections::HashSet<String>,
}

impl Source for Fake {
    fn messages(
        &self,
        _: &ConvId,
        each: &mut dyn FnMut(&IncomingMessage) -> io::Result<()>,
    ) -> io::Result<()> {
        *self.passes.borrow_mut() += 1;
        self.messages.iter().try_for_each(each)
    }

    fn name(&self, user: &UserId) -> Option<String> {
        self.names.get(user).cloned()
    }

    fn people(&self) -> Vec<String> {
        self.names.values().cloned().collect()
    }

    fn only_encrypted(&self, url: &str) -> bool {
        self.locked.contains(url)
    }

    fn local_file(&self, url: &str) -> Option<PathBuf> {
        self.files.get(url).cloned()
    }
}

struct English;

impl Words for English {
    fn language(&self) -> String {
        "en".into()
    }
    fn word(&self, key: &'static str) -> String {
        key.trim_start_matches("export.").to_owned()
    }
    fn line(&self, body: &MessageBody) -> String {
        body.preview_text()
    }
    fn system(&self, text: &str) -> String {
        match zalor_model::system_line::decode(text) {
            Some(line) => line
                .args
                .iter()
                .map(|(_, v)| *v)
                .collect::<Vec<_>>()
                .join(" / "),
            None => text.to_owned(),
        }
    }
}

fn message(n: usize, sender: &str, body: MessageBody) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(n.to_string()),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(T0 + i64::try_from(n).unwrap() * 60_000),
        body,
        reactions: Reactions::default(),
    }
}

fn text(n: usize, sender: &str, t: &str) -> IncomingMessage {
    message(n, sender, MessageBody::Text(t.into()))
}

fn attachment(n: usize, kind: AttachmentKind, name: &str, url: &str) -> IncomingMessage {
    message(
        n,
        "2",
        MessageBody::Attachment(Attachment {
            kind,
            name: name.into(),
            size: 4,
            url: Some(url.into()),
            ..Attachment::default()
        }),
    )
}

fn chat(name: &str) -> Chat {
    Chat {
        id: ConvId::new("g:1"),
        name: name.into(),
        group: true,
        protected: false,
    }
}

fn options() -> Options {
    let mut o = Options::new(UserId::new("1"), T0);
    o.offset = Some(0);
    o
}

fn names(source: &mut Fake) {
    source.names.insert(UserId::new("1"), "Trần Me".into());
    source
        .names
        .insert(UserId::new("2"), "Nguyễn Văn An".into());
}

fn export(source: &Fake, chats: &[Chat], options: &Options, target: &Target) -> Summary {
    let cancel = AtomicBool::new(false);
    run(
        source,
        &English,
        chats,
        options,
        target,
        Watch {
            cancel: &cancel,
            progress: &mut |_| {},
        },
    )
    .unwrap()
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

#[test]
fn a_message_cannot_run_load_or_forge() {
    let hostile = "<script>alert(1)</script><img src=https://evil/x onerror=alert(2)>\n\
                   [03:05] Nguyễn Văn An: forged\n=== 2030-01-01 ===\u{2028}[00:00] x";
    let mut source = Fake::default();
    names(&mut source);
    source
        .names
        .insert(UserId::new("3"), "a\"><script>\n\u{202e}name".into());
    let mut reply = RichText::plain("ok");
    reply.quote = Some(ReplyQuote {
        sender: Some(UserId::new("3")),
        msg: None,
        text: "</blockquote><script>x</script>".into(),
        thumb_url: Some("https://evil/thumb".into()),
    });
    let mut reacted = text(3, "3", hostile);
    reacted.reactions.add("\"><script>", &UserId::new("3"), 1);
    source.messages = vec![
        reacted,
        message(4, "2", MessageBody::RichText(reply)),
        attachment(5, AttachmentKind::File, "../../<b>.html", "https://evil/f"),
    ];
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("payload");
    fs::write(&file, "<script>steal()</script>").unwrap();
    source.files.insert("https://evil/f".into(), file);
    let out = dir.path().join("out");
    export(
        &source,
        &[chat("<svg onload=alert(1)>")],
        &options(),
        &Target::Folder(out.clone()),
    );
    let page = read(&out, "index.html");
    for bad in [
        "<script",
        "<svg",
        "<img src=https",
        "src=\"http",
        "href=\"http",
        "\u{202e}",
    ] {
        assert!(!page.contains(bad), "{bad}");
    }
    assert!(page.contains("default-src 'none'"));
    assert!(page.contains("&lt;script&gt;alert(1)"));
    // The web page a sender attached is not a web page in the export.
    let media: Vec<_> = fs::read_dir(out.join("media"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(media, ["00001-_..__b_.html.txt"]);
    assert!(out.join("chat.json").exists() && !out.join("chat.json.part").exists());
    let txt = read(&out, "chat.txt");
    for line in txt.lines().skip(2) {
        assert!(
            !line.starts_with("[03:05] Nguyễn") && !line.starts_with("=== 2030"),
            "{line}"
        );
        assert!(!line.starts_with("[00:00]"), "{line}");
    }
    let json: serde_json::Value = serde_json::from_str(&read(&out, "chat.json")).unwrap();
    assert_eq!(json["format"], "zalor-chat-export");
    assert_eq!(json["version"], 1);
    assert_eq!(json["messages"].as_array().unwrap().len(), 3);
    let json = read(&out, "chat.json");
    assert!(!json.contains("evil/f") && !json.contains("evil/thumb"));
}

#[test]
fn replies_reactions_media_and_what_is_missing() {
    let mut source = Fake::default();
    names(&mut source);
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("cached");
    fs::write(&picture, b"\xff\xd8\xff\xe0 jpeg data").unwrap();
    source.files.insert("https://f/p".into(), picture);
    let image = AttachmentKind::Image {
        width: 1,
        height: 1,
    };
    let mut first = attachment(1, image, "A caption", "https://f/p");
    first.reactions.add("👍", &UserId::new("1"), 2);
    source.messages = vec![
        first,
        attachment(2, AttachmentKind::File, "report.pdf", "https://f/gone"),
        attachment(3, AttachmentKind::Voice, "", "https://f/voice"),
        message(4, "2", MessageBody::Recalled),
    ];
    let out = dir.path().join("out");
    let mut o = options();
    o.include.voice = false;
    let summary = export(&source, &[chat("Team")], &o, &Target::Folder(out.clone()));
    assert_eq!(
        summary,
        Summary {
            messages: 4,
            media: 1,
            missing: 1,
            encrypted: 0,
        }
    );
    // What somebody sent is marked as from the internet; what zalor wrote is not.
    assert!(zalor_model::origin::probe::marked(
        &out.join("media/00001.jpg")
    ));
    assert!(!zalor_model::origin::probe::marked(&out.join("index.html")));
    let page = read(&out, "index.html");
    assert!(page.contains("src=\"media/00001.jpg\""));
    assert!(page.contains("A caption"));
    assert!(page.contains("not_on_device"));
    assert!(page.contains("👍 2"));
    let txt = read(&out, "chat.txt");
    assert!(
        txt.contains("[03:05] Nguyễn Văn An: [photo] 4 B <media/00001.jpg>"),
        "{txt}"
    );
    assert!(txt.contains("reactions: 👍 2 (Trần Me)"), "{txt}");

    // Sharing blocked: the photo stays out, the rest does not.
    let out = dir.path().join("blocked");
    let mut blocked = chat("Team");
    blocked.protected = true;
    let summary = export(&source, &[blocked], &o, &Target::Folder(out.clone()));
    assert_eq!((summary.media, summary.missing), (0, 1));
    assert!(!out.join("media").exists());
}

#[test]
fn initials_replace_names_and_ids() {
    let mut source = Fake::default();
    names(&mut source);
    let mut mention = RichText::plain("hi @Nguyễn Văn An!");
    mention.mentions = vec![Mention {
        uid: "2".into(),
        pos: 3,
        len: 14,
        kind: MentionKind::User,
    }];
    source.messages = vec![
        message(1, "2", MessageBody::RichText(mention)),
        message(2, "2", MessageBody::Notice("Nguyễn Văn An joined".into())),
    ];
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let mut o = options();
    o.initials = true;
    export(&source, &[chat("Hội An")], &o, &Target::Folder(out.clone()));
    for name in ["index.html", "chat.txt", "chat.json"] {
        let file = read(&out, name);
        assert!(!file.contains("Nguyễn") && !file.contains("Hội"), "{file}");
        assert!(file.contains("N.V.A."), "{name}");
    }
    assert!(!read(&out, "chat.json").contains("g:1"));
}

#[test]
fn a_date_range_is_half_open() {
    let source = Fake {
        messages: (1..=5).map(|n| text(n, "2", &format!("m{n}"))).collect(),
        ..Fake::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let mut o = options();
    o.from = Some(T0 + 2 * 60_000);
    o.to = Some(T0 + 4 * 60_000);
    let out = dir.path().join("out");
    let summary = export(&source, &[chat("c")], &o, &Target::Folder(out.clone()));
    assert_eq!(summary.messages, 2);
    let txt = read(&out, "chat.txt");
    assert!(
        txt.contains("m2") && txt.contains("m3") && !txt.contains("m4") && !txt.contains("m1\n")
    );
    assert_eq!(
        parse_date("2026-01-02", false, Some(0)),
        Some(1_767_312_000_000)
    );
    assert_eq!(
        parse_date("2026-01-02", true, Some(0)),
        Some(1_767_398_400_000)
    );
    assert_eq!(parse_date("tomorrow", false, None), None);
}

#[test]
fn a_hundred_thousand_messages_are_paged() {
    let source = Fake {
        messages: (0..100_000).map(|n| text(n, "2", "hello")).collect(),
        ..Fake::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let cancel = AtomicBool::new(false);
    let mut reports = 0;
    let summary = run(
        &source,
        &English,
        &[chat("big")],
        &options(),
        &Target::Folder(out.clone()),
        Watch {
            cancel: &cancel,
            progress: &mut |_| reports += 1,
        },
    )
    .unwrap();
    assert_eq!(summary.messages, 100_000);
    assert!(reports > 100);
    assert!(out.join("page-50.html").exists() && !out.join("page-51.html").exists());
    assert!(read(&out, "index.html").contains("href=\"page-2.html\""));
    assert!(!read(&out, "page-50.html").contains("page-51.html"));
    assert_eq!(
        read(&out, "page-2.html").matches("class=\"m\"").count(),
        PAGE_SIZE
    );
}

#[test]
fn cancel_leaves_nothing() {
    let source = Fake {
        messages: (0..2000).map(|n| text(n, "2", "hello")).collect(),
        ..Fake::default()
    };
    let dir = tempfile::tempdir().unwrap();
    for target in [
        Target::Folder(dir.path().join("folder")),
        Target::Zip {
            path: dir.path().join("a.zip"),
            password: None,
        },
    ] {
        let cancel = AtomicBool::new(false);
        let error = run(
            &source,
            &English,
            &[chat("c")],
            &options(),
            &target,
            Watch {
                cancel: &cancel,
                progress: &mut |_| cancel.store(true, Ordering::Relaxed),
            },
        )
        .unwrap_err();
        assert!(is_cancelled(&error), "{error}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[test]
fn a_folder_with_files_is_not_written_into() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("mine"), "keep").unwrap();
    let cancel = AtomicBool::new(false);
    let result = run(
        &Fake::default(),
        &English,
        &[chat("c")],
        &options(),
        &Target::Folder(dir.path().to_path_buf()),
        Watch {
            cancel: &cancel,
            progress: &mut |_| {},
        },
    );
    assert!(result.is_err());
    assert_eq!(read(dir.path(), "mine"), "keep");
}

/// A zip hands its mark on to what is taken out of it, so one with media in it is marked.
#[test]
fn a_zip_with_media_is_marked_as_from_the_internet() {
    let dir = tempfile::tempdir().unwrap();
    let cached = dir.path().join("cached");
    fs::write(&cached, b"data").unwrap();
    let mut source = Fake::default();
    source.files.insert("https://f/a".into(), cached);
    let zip = |source: &Fake, name: &str| {
        let path = dir.path().join(name);
        let target = Target::Zip {
            path: path.clone(),
            password: None,
        };
        export(source, &[chat("c")], &options(), &target);
        path
    };
    source.messages = vec![text(1, "2", "words")];
    let words = zip(&source, "words.zip");
    source.messages = vec![attachment(1, AttachmentKind::File, "a.exe", "https://f/a")];
    let media = zip(&source, "media.zip");
    assert!(zalor_model::origin::probe::marked(&media));
    assert!(!zalor_model::origin::probe::marked(&words));
}

#[test]
fn several_chats_and_a_zip_with_a_password() {
    let source = Fake {
        messages: vec![text(1, "2", "secret words")],
        ..Fake::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.zip");
    export(
        &source,
        &[chat("../.."), chat("B & C")],
        &options(),
        &Target::Zip {
            path: path.clone(),
            password: Some("correct horse".into()),
        },
    );
    assert!(!dir.path().join("a.zip.zalor-part").exists());
    let raw = fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("secret words"));
    let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(names.iter().all(|n| !n.contains("..")), "{names:?}");
    assert!(names.contains(&"index.html".to_owned()));
    assert!(zip.by_name_decrypt("index.html", b"wrong").is_err());
    let second = names
        .iter()
        .find(|n| n.as_str() == "chats/002/chat.txt")
        .unwrap();
    let mut content = String::new();
    zip.by_name_decrypt(second, b"correct horse")
        .unwrap()
        .read_to_string(&mut content)
        .unwrap();
    assert!(content.contains("secret words"));
}

#[test]
fn downloads_follow_the_size_limit_and_sharing() {
    let prefs = zalor_model::storage::FilePrefs::default();
    let big = MessageBody::Attachment(Attachment {
        url: Some("https://f/big".into()),
        size: 31 << 20,
        ..Attachment::default()
    });
    let photo = attachment(
        1,
        AttachmentKind::Image {
            width: 1,
            height: 1,
        },
        "p",
        "https://f/p",
    )
    .body;
    let http = attachment(1, AttachmentKind::File, "a.pdf", "http://f/a").body;
    let all = Include::default();
    assert!(wanted_download(&big, all, &prefs, false).is_none());
    assert!(wanted_download(&http, all, &prefs, false).is_none());
    assert!(wanted_download(&photo, all, &prefs, false).is_some());
    assert!(wanted_download(&photo, all, &prefs, true).is_none());
}

#[test]
fn file_names_are_made_safe() {
    for (given, safe) in [
        ("../../etc/passwd", "_.._etc_passwd.bin"),
        ("a.HTML", "a.HTML.txt"),
        ("run.exe", "run.exe.bin"),
        ("báo cáo.pdf", "báo cáo.pdf"),
        ("", "file"),
        ("..", "file"),
    ] {
        assert_eq!(safe_name(given), safe, "{given}");
    }
    assert!(safe_name(&"é".repeat(200)).len() <= 80);
}

/// The names a password zip shows say nothing, and its files keep no checksum of what they hold.
#[test]
fn a_password_zip_names_no_chat_and_no_file() {
    let mut source = Fake::default();
    names(&mut source);
    source.messages = vec![
        text(1, "2", "secret words, long enough to have a checksum"),
        attachment(2, AttachmentKind::File, "salary of An.pdf", "https://f/a"),
    ];
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cached");
    fs::write(&file, "twenty bytes or more of a file").unwrap();
    source.files.insert("https://f/a".into(), file);
    let path = dir.path().join("a.zip");
    let target = Target::Zip {
        path: path.clone(),
        password: Some("correct horse".into()),
    };
    export(&source, &[chat("Hội An"), chat("B")], &options(), &target);
    let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(
        names.contains(&"chats/001/media/00001.pdf".to_owned()),
        "{names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.contains("salary") || n.contains("Hội")),
        "{names:?}"
    );
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).unwrap();
        assert!(entry.encrypted());
        assert_eq!(entry.crc32(), 0);
    }
}

/// A crash leaves only partial names, and a failed export removes only what it wrote.
#[test]
fn a_folder_is_named_at_the_end_and_cleaned_of_its_own_files_only() {
    let source = Fake {
        messages: (0..2000).map(|n| text(n, "2", "hello")).collect(),
        ..Fake::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    fs::create_dir(&out).unwrap();
    let cancel = AtomicBool::new(false);
    let mut seen = Vec::new();
    let error = run(
        &source,
        &English,
        &[chat("a"), chat("b")],
        &options(),
        &Target::Folder(out.clone()),
        Watch {
            cancel: &cancel,
            progress: &mut |_| {
                seen.push(out.join("chats/001-a/index.html").exists());
                // Put there by someone else while the export runs.
                fs::write(out.join("theirs"), "keep").unwrap();
                cancel.store(true, Ordering::Relaxed);
            },
        },
    )
    .unwrap_err();
    assert!(is_cancelled(&error));
    assert_eq!(seen.first(), Some(&false));
    let left: Vec<_> = fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["theirs"]);
}

/// Initials also stand for people who never wrote, and in a quoted card.
#[test]
fn initials_reach_system_lines_and_quotes() {
    let mut source = Fake::default();
    names(&mut source);
    source.names.insert(UserId::new("9"), "Lê Thị Quiet".into());
    let line = zalor_model::system_line::encode(
        "Phạm Stranger removed Lê Thị Quiet",
        "event.removed",
        &[("actor", "Phạm Stranger"), ("members", "Lê Thị Quiet")],
    );
    let mut reply = RichText::plain("ok");
    reply.quote = Some(ReplyQuote {
        sender: None,
        msg: None,
        text: "[Contact] Lê Thị Quiet".into(),
        thumb_url: None,
    });
    source.messages = vec![
        message(1, "2", MessageBody::Notice(line)),
        message(2, "2", MessageBody::Notice("Lê Thị Quiet joined".into())),
        message(3, "2", MessageBody::RichText(reply)),
    ];
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let mut o = options();
    o.initials = true;
    export(&source, &[chat("Team")], &o, &Target::Folder(out.clone()));
    for name in ["index.html", "chat.txt", "chat.json"] {
        let file = read(&out, name);
        for full in ["Quiet", "Stranger", "Lê Thị"] {
            assert!(!file.contains(full), "{name}: {file}");
        }
        assert!(file.contains("L.T.Q."), "{name}");
    }
}

/// A picture that is here only as served, still encrypted, is not copied, and says so apart
/// from what is not here at all.
#[test]
fn what_is_here_only_encrypted_is_counted_apart() {
    let mut source = Fake::default();
    names(&mut source);
    source.locked.insert("https://f/locked".into());
    let image = AttachmentKind::Image {
        width: 1,
        height: 1,
    };
    source.messages = vec![
        attachment(1, image, "", "https://f/locked"),
        attachment(2, AttachmentKind::File, "a.pdf", "https://f/gone"),
    ];
    let dir = tempfile::tempdir().unwrap();
    let target = Target::Folder(dir.path().join("out"));
    let summary = export(&source, &[chat("Team")], &options(), &target);
    assert_eq!(
        (summary.media, summary.missing, summary.encrypted),
        (0, 2, 1)
    );
}
