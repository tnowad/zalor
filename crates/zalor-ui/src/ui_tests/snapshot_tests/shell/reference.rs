//! The three reference screens and their made-up data.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

/// A 96 px avatar picture: a diagonal gradient with a head and shoulders silhouette.
pub(super) fn avatar_png(seed: usize) -> Vec<u8> {
    const HUES: [([u8; 3], [u8; 3]); 8] = [
        ([245, 190, 90], [200, 110, 40]),
        ([110, 170, 230], [40, 90, 170]),
        ([150, 200, 140], [50, 120, 80]),
        ([235, 140, 150], [170, 60, 90]),
        ([190, 160, 230], [100, 70, 170]),
        ([120, 120, 130], [50, 55, 70]),
        ([240, 220, 150], [190, 150, 70]),
        ([130, 210, 210], [40, 130, 150]),
    ];
    let (a, b) = HUES[seed % HUES.len()];
    let img = image::RgbaImage::from_fn(96, 96, |x, y| {
        let t = (x + y) as f32 / 190.0;
        let mix = |i: usize| (f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t) as u8;
        let (fx, fy) = (x as f32 - 48.0, y as f32);
        let head = fx * fx + (fy - 38.0) * (fy - 38.0) < 15.0 * 15.0;
        let body = (fx / 34.0).powi(2) + ((fy - 98.0) / 34.0).powi(2) < 1.0;
        if head || body {
            image::Rgba([245, 236, 228, 255])
        } else {
            image::Rgba([mix(0), mix(1), mix(2), 255])
        }
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("encode a PNG");
    out.into_inner()
}

pub(super) fn avatar_url(n: usize) -> String {
    let url = format!("https://cdn.test/avatar{n}.png");
    PICTURES.with(|p| {
        p.borrow_mut()
            .entry(url.clone())
            .or_insert_with(|| avatar_png(n));
    });
    url
}

pub(super) fn person(id: &str, name: &str, pic: usize) -> Profile {
    Profile {
        user_id: UserId::new(id),
        display_name: name.into(),
        avatar_url: Some(avatar_url(pic)),
    }
}

/// One chat-list row of the reference.
pub(super) struct Row {
    id: &'static str,
    name: &'static str,
    /// Member count of a group; `None` for a direct chat.
    group: Option<u32>,
    unread: u32,
    sender: &'static str,
    preview: &'static str,
    mins: i64,
    /// A picture of its own (a group with one shows the people glyph).
    own_picture: Option<usize>,
    /// Label colour.
    label: Option<&'static str>,
    muted: bool,
}

#[expect(clippy::too_many_lines, reason = "one literal per sample chat")]
pub(super) fn ref_rows(third: bool) -> Vec<Row> {
    let r = |id, name, group, unread, sender, preview, mins| Row {
        id,
        name,
        group,
        unread,
        sender,
        preview,
        mins,
        own_picture: None,
        label: None,
        muted: false,
    };
    let mut rows = vec![
        r(
            "g:hike",
            "Weekend hiking club",
            Some(10),
            2,
            "duyen",
            "@Hoang Duc magic trick",
            8,
        ),
        Row {
            label: Some("#f5b800"),
            own_picture: Some(0),
            ..r("u:bao", "Tran Bao", None, 1, "bao", "Yes", 24)
        },
        r(
            "g:sci",
            "\u{2764}\u{fe0f}SCIENCE CLUB TALKS 2027",
            Some(32),
            2,
            "phuc",
            "Cap cuu roi, can gap",
            if third { 60 } else { 36 },
        ),
        Row {
            label: Some("#0068ff"),
            ..r(
                "g:lunch",
                "Lunch crew",
                Some(40),
                7,
                "huong",
                "Order lunch for us",
                48,
            )
        },
        Row {
            own_picture: Some(1),
            ..r(
                "u:pham",
                "Pham Duong",
                None,
                0,
                "me",
                "Thanks a lot",
                if third { 120 } else { 60 },
            )
        },
        Row {
            own_picture: Some(5),
            muted: true,
            ..r(
                "g:mkt",
                "Market watch 02",
                Some(12),
                7,
                "khanh",
                "ALL NEWS FROM THE MARKET TODAY AND",
                if third { 120 } else { 60 },
            )
        },
        Row {
            own_picture: Some(4),
            muted: true,
            ..r(
                "g:stock",
                "Stock tips club",
                Some(25),
                7,
                "khac",
                "[Image]",
                if third { 120 } else { 60 },
            )
        },
        Row {
            own_picture: Some(2),
            ..r("u:tam", "Nhu Tam", None, 0, "me", "Yesssssssssss", 120)
        },
        Row {
            own_picture: Some(6),
            label: Some("#f5b800"),
            ..r(
                "u:law",
                "OFFICIAL - Phan Law Viet",
                None,
                2,
                "law",
                "Huni: @Phan Van Trieu Da cua em",
                if third { 180 } else { 120 },
            )
        },
    ];
    if third {
        rows.push(Row {
            own_picture: Some(3),
            ..r(
                "u:thinh",
                "Thinh Le",
                None,
                0,
                "thinh",
                "Celebrate Thinh Le's birthday",
                180,
            )
        });
    }
    rows.push(r(
        "g:spring",
        "SPRING TRIP 2027",
        Some(34),
        0,
        "linh",
        "Today (11/12) is the birthday of",
        if third { 300 } else { 240 },
    ));
    rows.push(Row {
        own_picture: Some(7),
        label: Some("#2dc26b"),
        ..r(
            "u:john",
            "John Smith",
            None,
            0,
            "john",
            "Nguyen Phat: I think so",
            if third { 780 } else { 720 },
        )
    });
    if third {
        rows.push(Row {
            own_picture: Some(5),
            ..r(
                "u:phuc",
                "Phucnguyen",
                None,
                0,
                "phuc",
                "[File] Photos_from_the_trip.zip",
                840,
            )
        });
        rows.push(Row {
            own_picture: Some(2),
            ..r(
                "u:thien",
                "Nhat Thien",
                None,
                0,
                "me",
                "Dr, go to work now",
                960,
            )
        });
    }
    if third {
        rows.retain(|r| r.id != "g:lunch");
    }
    rows
}

/// The signed-in account and the chat list shared by the three reference screens.
#[expect(clippy::too_many_lines, reason = "one literal per sample")]
pub(super) fn ref_shell(core: &mut ModelCore, third: bool, opened: &str) {
    core.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Minh Khoa".into(),
        phone: None,
        avatar_url: Some(avatar_url(5)),
    }));
    core.apply(ClientEvent::Connection(
        zalor_model::ConnectionState::Online,
    ));
    let now = chrono::Local::now().timestamp_millis();
    let people = [
        ("duyen", "Duyen", 1),
        ("thao", "Thanh Thao", 2),
        ("hoang", "Hoang Duc", 0),
        ("bao", "Tran Bao", 0),
        ("phuc", "Phucnguyen", 5),
        ("huong", "Huong", 3),
        ("khanh", "Khanh Linh", 4),
        ("khac", "Tuan Khac", 6),
        ("law", "Huni", 7),
        ("linh", "Linh", 2),
        ("thinh", "Thinh Le", 3),
        ("john", "Nguyen Phat", 7),
    ];
    core.apply(ClientEvent::ProfilesLoaded(
        people
            .iter()
            .map(|(id, n, pic)| person(id, n, *pic))
            .collect(),
    ));
    let mut list = Vec::new();
    let mut labelled: Vec<(String, ConvId)> = Vec::new();
    let mut mutes = Vec::new();
    for (i, row) in ref_rows(third).iter().enumerate() {
        let kind = match row.group {
            Some(member_count) => ConversationKind::Group { member_count },
            None => ConversationKind::Direct {
                peer: UserId::new(row.sender),
            },
        };
        let mut c = Conversation::new(ConvId::new(row.id), kind, row.name);
        c.unread = if row.id == opened { 0 } else { row.unread };
        c.avatar_url = row.own_picture.map(avatar_url);
        // Keep "N hours" labels on the same calendar day, whatever the time of day.
        let midnight = chrono::Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|d| d.and_local_timezone(chrono::Local).earliest())
            .map_or(0, |d| d.timestamp_millis());
        let ago = row.mins.min(((now - midnight) / 60_000 - 1).max(1));
        let at = Timestamp(now - ago * 60_000);
        c.last_activity = at;
        c.last_message = Some(Preview {
            sender: UserId::new(row.sender),
            text: row.preview.to_owned(),
            ts: at,
        });
        if row.group.is_some() && row.own_picture.is_none() {
            c.top_members = (0..3)
                .map(|k| TopMember {
                    user_id: UserId::new(format!("tm{i}{k}")),
                    name: format!("Member {k}"),
                    avatar_url: Some(avatar_url(i + k)),
                })
                .collect();
        }
        if let Some(color) = row.label {
            labelled.push((color.to_owned(), c.id.clone()));
        }
        if row.muted {
            mutes.push(zalor_model::list_actions::MuteEntry {
                conv: c.id.clone(),
                until_ms: i64::MAX / 2,
            });
        }
        list.push(c);
    }
    let mkt_at = list
        .iter()
        .find(|c| c.id.as_str() == "g:mkt")
        .map_or(Timestamp(now), |c| c.last_activity);
    core.apply(ClientEvent::ConversationsLoaded(list));
    // A live message that mentions everyone gives "Market watch" its "@" marker.
    core.apply(ClientEvent::MessageReceived {
        conv: ConvId::new("g:mkt"),
        message: msg(
            900,
            "khanh",
            mkt_at,
            mentions(
                "@All ALL NEWS FROM THE MARKET TODAY AND TOMORROW",
                &[("-1", "@All")],
                None,
            ),
        ),
    });
    let mut labels: Vec<zalor_model::list_actions::Label> = Vec::new();
    for (color, conv) in labelled {
        if let Some(l) = labels.iter_mut().find(|l| l.color == color) {
            l.conversations.push(conv);
        } else {
            let n = i64::try_from(labels.len()).unwrap_or(0);
            labels.push(zalor_model::list_actions::Label {
                id: n + 1,
                text: format!("Label {}", n + 1),
                color,
                offset: n,
                conversations: vec![conv],
                ..Default::default()
            });
        }
    }
    core.apply(ClientEvent::List(
        zalor_model::list_actions::ListEvent::LabelsLoaded { labels, version: 1 },
    ));
    core.apply(ClientEvent::List(
        zalor_model::list_actions::ListEvent::MutesLoaded(mutes),
    ));
}

/// A 160 px stand-in photo: a gradient with a soft lighter blob.
pub(super) fn photo_png(a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(160, 160, |x, y| {
        let t = (x + y) as f32 / 318.0;
        let (dx, dy) = (x as f32 - 90.0, y as f32 - 70.0);
        let glow = (1.0 - (dx * dx + dy * dy).sqrt() / 70.0).max(0.0) * 0.45;
        let mix = |i: usize| {
            let v = f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t;
            (v + (255.0 - v) * glow) as u8
        };
        image::Rgba([mix(0), mix(1), mix(2), 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("encode a PNG");
    out.into_inner()
}

/// A shared photo or video message of the group.
pub(super) fn shared_thumb(n: usize, video: bool, at: Timestamp) -> IncomingMessage {
    const HUES: [([u8; 3], [u8; 3]); 6] = [
        ([240, 170, 170], [180, 90, 100]),
        ([200, 215, 235], [90, 110, 150]),
        ([90, 170, 110], [30, 90, 60]),
        ([60, 70, 80], [10, 15, 20]),
        ([225, 225, 225], [150, 150, 160]),
        ([235, 215, 170], [150, 120, 70]),
    ];
    let (a, b) = HUES[n % HUES.len()];
    let url = format!("https://cdn.test/shared{n}.png");
    PICTURES.with(|p| p.borrow_mut().insert(url.clone(), photo_png(a, b)));
    let kind = if video {
        AttachmentKind::Video {
            width: 160,
            height: 160,
        }
    } else {
        AttachmentKind::Image {
            width: 160,
            height: 160,
        }
    };
    msg(
        200 + n,
        "phuc",
        at,
        MessageBody::Attachment(Attachment {
            kind,
            url: Some(url.clone()),
            thumb_url: Some(url.clone()),
            full_url: Some(url),
            ..Attachment::default()
        }),
    )
}

/// A text with `@name` mentions of `who` (uid, `@name`) and an optional reply quote.
pub(super) fn mentions(
    text: &str,
    who: &[(&str, &str)],
    quote: Option<(&str, &str)>,
) -> MessageBody {
    let mut found = Vec::new();
    for (uid, name) in who {
        if let Some(at) = text.find(name) {
            found.push(zalor_model::Mention {
                uid: (*uid).to_owned(),
                pos: u32::try_from(text[..at].encode_utf16().count()).unwrap_or(0),
                len: u32::try_from(name.encode_utf16().count()).unwrap_or(0),
                kind: if *uid == "-1" {
                    zalor_model::MentionKind::All
                } else {
                    zalor_model::MentionKind::User
                },
            });
        }
    }
    MessageBody::RichText(zalor_model::RichText {
        quick_replies: Vec::new(),
        text: text.into(),
        styles: Vec::new(),
        mentions: found,
        quote: quote.map(|(sender, quoted)| zalor_model::ReplyQuote {
            sender: Some(UserId::new(sender)),
            msg: None,
            text: quoted.into(),
            thumb_url: None,
        }),
        urgency: None,
    })
}

/// Picture 1: a group with replies, reactions, a highlighted message and the full panel.
#[expect(clippy::too_many_lines, reason = "one literal per sample message")]
pub(in crate::ui_tests::snapshot_tests) fn ref_one() -> Shell {
    let mut shell = Shell::with_mutes(
        |core| {
            ref_shell(core, false, "g:hike");
            open(core, "g:hike");
            let base = day_at(0, 11, 17);
            let first =
                "@Hoang Duc as for asking if he has a licence yet, the answer is he can ride";
            let long = "I ride fine bro, and I ride well to the places I like. The result is even easier than driving a van";
            let mut m1 = msg(
                1,
                "thao",
                ts(base, 0),
                mentions(
                    first,
                    &[("hoang", "@Hoang Duc")],
                    Some(("hoang", "m giggling at me, right Chien")),
                ),
            );
            m1.reactions.add("\u{1f606}", &UserId::new("duyen"), 1);
            let mut m3 = msg(
                3,
                "duyen",
                ts(base, 1),
                MessageBody::Text("sis, I will get there and back to this place, you see".into()),
            );
            m3.reactions.add("\u{1f606}", &UserId::new("thao"), 1);
            let mut m4 = msg(4, "hoang", ts(base, 4), MessageBody::Text(long.into()));
            m4.reactions.add("\u{1f606}", &UserId::new("duyen"), 1);
            let mut messages = vec![
                m1,
                msg(
                    2,
                    "duyen",
                    ts(base, 1),
                    mentions(
                        "@Thanh Thao no worries",
                        &[("thao", "@Thanh Thao")],
                        Some(("thao", first)),
                    ),
                ),
                m3,
                m4,
                msg(
                    5,
                    "duyen",
                    ts(base, 5),
                    mentions(
                        "@Hoang Duc magic trick",
                        &[("hoang", "@Hoang Duc")],
                        Some(("hoang", long)),
                    ),
                ),
            ];
            let older = day_at(3, 9, 0);
            for i in 0..8_usize {
                messages.push(shared_thumb(
                    i,
                    i == 2 || i == 3,
                    ts(older, i64::try_from(i).unwrap_or(0)),
                ));
            }
            core.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new("g:hike"),
                messages,
                has_older: false,
            });
            // "Hoang Duc" owns the group, and the group marks its owner's messages.
            core.apply(ClientEvent::GroupMembersLoaded {
                conv: ConvId::new("g:hike"),
                members: zalor_model::GroupMembers {
                    members: ["hoang", "thao", "duyen"]
                        .iter()
                        .map(|u| UserId::new(*u))
                        .collect(),
                    admins: Vec::new(),
                    owner: Some(UserId::new("hoang")),
                },
                profiles: Vec::new(),
            });
            core.apply(ClientEvent::GroupAdmin(
                zalor_model::group_admin::AdminEvent::Loaded {
                    conv: ConvId::new("g:hike"),
                    description: String::new(),
                    settings: zalor_model::group_admin::GroupSettings {
                        sign_admin_msg: true,
                        ..Default::default()
                    },
                    link: None,
                    pending: Vec::new(),
                    blocked: Vec::new(),
                    profiles: Vec::new(),
                },
            ));
            core.apply(ClientEvent::PinsLoaded {
                conv: ConvId::new("g:hike"),
                pins: vec![PinnedMessage {
                    msg: MsgId::new("s1"),
                    sender: UserId::new("hoang"),
                    sender_name: "Hoang Duc".into(),
                    preview: "[Link] https://maps.example.org/JcJzJYjVL5jNR1mJA".into(),
                    ts: ts(base, -600),
                    pinned_at: ts(base, -500),
                    pinned_by: None,
                }],
            });
        },
        &["g:mkt", "g:stock"],
    );
    shell.settle();
    shell.idle(3.0);
    shell
}

/// Picture 2: nothing open, the welcome carousel.
pub(in crate::ui_tests::snapshot_tests) fn ref_two() -> Shell {
    let mut shell = Shell::with_mutes(|core| ref_shell(core, false, ""), &["g:mkt", "g:stock"]);
    // The third dot, as in the reference.
    shell.click_at(Pos2::new(1154.5, 764.5));
    shell.settle();
    shell.idle(3.0);
    shell
}

/// Picture 3: a freshly created group with join notices and empty shared sections.
pub(in crate::ui_tests::snapshot_tests) fn ref_three() -> Shell {
    let mut shell = Shell::with_mutes(
        |core| {
            ref_shell(core, true, "g:spring");
            open(core, "g:spring");
            let names = [
                ("joy", "Thy Nguyen", "joined the group"),
                (
                    "tt",
                    "Truong Phuoc Nguyen",
                    "was added to the group by Truc Nhi",
                ),
                ("kim", "Nguyen Ngoc Kim Anh", "joined the group"),
                ("saa", "Saa Li", "joined the group"),
                ("vo", "Vo Hoang Thien Anh", "joined the group"),
                ("thu", "Thu Tran", "joined the group"),
                ("tam", "Tran Nguyen Thanh Tam", "joined the group"),
                ("dung", "Dung Le", "joined the group"),
                ("mai", "Mai Anh", "joined the group"),
                ("khoi", "Khoi Vo", "joined the group"),
                ("a1", "Ngoc Bich", "joined the group"),
                ("a2", "Hai Yen", "joined the group"),
                ("a3", "Quoc Bao", "joined the group"),
                ("a4", "Lan Chi", "joined the group"),
                ("a5", "Minh Triet", "joined the group"),
            ];
            let mut profiles = Vec::new();
            let mut messages = vec![msg(
                0,
                "me",
                ts(day_at(12, 9, 3), 0),
                MessageBody::Notice("You joined the group".into()),
            )];
            for (i, (id, name, what)) in names.iter().enumerate() {
                profiles.push(person(id, name, i + 1));
                let (day, hour, minute) = match i {
                    0..=3 => (12, 9, 5 + u32::try_from(i).unwrap_or(0)),
                    4 => (11, 9, 13),
                    5 => (11, 9, 14),
                    _ => (11, 10, 23),
                };
                messages.push(msg(
                    1 + i,
                    id,
                    ts(day_at(day, hour, minute), 0),
                    MessageBody::Notice(format!("{name} {what}")),
                ));
            }
            let mut roster: Vec<UserId> = names.iter().map(|(id, _, _)| UserId::new(*id)).collect();
            roster.push(me());
            roster.extend((0..26).map(|i| UserId::new(format!("extra{i}"))));
            core.apply(ClientEvent::GroupMembersLoaded {
                conv: ConvId::new("g:spring"),
                members: zalor_model::GroupMembers {
                    members: roster,
                    admins: Vec::new(),
                    owner: None,
                },
                profiles,
            });
            core.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new("g:spring"),
                messages,
                has_older: false,
            });
        },
        &["g:mkt", "g:stock"],
    );
    // The list is scrolled to its middle in the reference.
    shell.scroll_at(Pos2::new(240.0, 500.0), -161.0);
    // The log shows its top: the group intro.
    shell.scroll_at(Pos2::new(994.0, 400.0), 3000.0);
    shell.frame(vec![egui::Event::PointerGone]);
    shell.settle();
    shell.idle(3.0);
    shell
}
