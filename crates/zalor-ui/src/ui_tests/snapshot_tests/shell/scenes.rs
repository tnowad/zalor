//! The screens the pictures are taken of.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

/// An encrypted chat with what it tells about trust: the notices, and messages that came in
/// the clear.
fn trust(conv: &str, notice: zalor_model::e2ee::SecurityNotice, size: [usize; 2]) -> Shell {
    Shell::build(
        |core| {
            main_shell(core);
            let id = ConvId::new(conv);
            open(core, conv);
            core.apply(ClientEvent::E2eeStatus {
                conv: id.clone(),
                status: Some(zalor_model::E2eeStatus::Ready),
            });
            core.apply(ClientEvent::Unencrypted {
                msgs: vec![MsgId::new("s2"), MsgId::new("s4")],
            });
            let base = day_at(0, 9, 10);
            let text = |t: &str| MessageBody::Text(t.into());
            core.apply(ClientEvent::HistoryLoaded {
                conv: id.clone(),
                messages: vec![
                    msg(1, "f0", ts(base, 0), text("The tickets are booked")),
                    msg(2, "f0", ts(base, 1), text("Send the money to this account")),
                    msg(3, "me", ts(base, 3), text("Which one?")),
                    msg(
                        4,
                        "f1",
                        ts(base, 5),
                        photo("https://cdn.test/a.jpg", 240, 160),
                    ),
                    msg(
                        5,
                        "me",
                        ts(base, 6),
                        MessageBody::RichText(zalor_model::RichText {
                            text: "Is this one from you?".into(),
                            quote: Some(zalor_model::ReplyQuote {
                                sender: Some(UserId::new("f0")),
                                msg: Some(MsgId::new("s2")),
                                text: "Send the money to this account".into(),
                                thumb_url: None,
                            }),
                            ..zalor_model::RichText::default()
                        }),
                    ),
                ],
                has_older: false,
            });
            core.apply(ClientEvent::E2eeNotice { conv: id, notice });
        },
        &[],
        size,
    )
}

pub(in crate::ui_tests::snapshot_tests) fn trust_key(size: [usize; 2]) -> Shell {
    let notice = zalor_model::e2ee::SecurityNotice {
        changed: vec![UserId::new("f0")],
        added: vec![UserId::new("f1"), UserId::new("f2")],
        off: false,
    };
    trust("g:0", notice, size)
}

pub(in crate::ui_tests::snapshot_tests) fn trust_off(size: [usize; 2]) -> Shell {
    let notice = zalor_model::e2ee::SecurityNotice {
        off: true,
        ..Default::default()
    };
    trust("u:1", notice, size)
}

/// An encrypted chat with one message from somebody else, to copy text out of: a group, or
/// with `direct` a chat with one person. `link` puts a link's card above the composer.
pub(in crate::ui_tests::snapshot_tests) fn encrypted_hint(
    direct: bool,
    link: bool,
    size: [usize; 2],
) -> Shell {
    Shell::build(
        |core| {
            main_shell(core);
            let (conv, from) = if direct { ("u:1", "f1") } else { ("g:0", "f0") };
            let id = ConvId::new(conv);
            open(core, conv);
            core.apply(ClientEvent::E2eeStatus {
                conv: id.clone(),
                status: Some(zalor_model::E2eeStatus::Ready),
            });
            core.apply(ClientEvent::HistoryLoaded {
                conv: id.clone(),
                messages: vec![msg(
                    1,
                    from,
                    ts(day_at(0, 9, 10), 0),
                    MessageBody::Text("The tickets are booked".into()),
                )],
                has_older: false,
            });
            if link {
                let url = "https://example.com/trip";
                let Some(Command::Link(zalor_model::link_preview::LinkCommand::Load {
                    url, ..
                })) = core.state_mut().link_text_changed(&id, url, true, false)
                else {
                    panic!("no card to load");
                };
                core.apply(ClientEvent::Link(
                    zalor_model::link_preview::LinkEvent::Loaded {
                        conv: id,
                        url,
                        link: Some(zalor_model::link_preview::OutLink {
                            href: "https://example.com/trip".into(),
                            title: "Trip plan".into(),
                            desc: "Where we meet and what to bring".into(),
                            src: "example.com".into(),
                            media: "{}".into(),
                            ..Default::default()
                        }),
                    },
                ));
            }
        },
        &[],
        size,
    )
}

/// Where an encrypted chat's setup is looked at from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui_tests::snapshot_tests) enum SetupView {
    /// The chat's notice.
    Notice,
    /// The dialog over the chat.
    Dialog,
    /// The card on the privacy page.
    Card,
}

/// An encrypted chat on a computer whose setup stands at `setup`.
pub(in crate::ui_tests::snapshot_tests) fn e2ee_setup(
    setup: zalor_model::e2ee::E2eeSetup,
    online: bool,
    view: SetupView,
    size: [usize; 2],
) -> Shell {
    let ready = matches!(setup.keys, zalor_model::e2ee::SetupKeys::Registered { .. });
    let replaced = setup.keys == zalor_model::e2ee::SetupKeys::Replaced;
    let mut shell = Shell::build(
        |core| {
            main_shell(core);
            let id = ConvId::new("u:1");
            open(core, "u:1");
            core.apply(ClientEvent::Connection(if online {
                zalor_model::ConnectionState::Online
            } else {
                zalor_model::ConnectionState::Offline
            }));
            core.apply(ClientEvent::E2eeStatus {
                conv: id,
                status: Some(if ready {
                    zalor_model::E2eeStatus::Ready
                } else {
                    let key = if replaced {
                        "e2ee.replaced"
                    } else {
                        "e2ee.not_set_up"
                    };
                    zalor_model::E2eeStatus::NotReady(key.into())
                }),
            });
            core.apply(ClientEvent::E2eeSetup(setup));
        },
        &[],
        size,
    );
    // A narrow window starts on the chat list.
    if size[0] < 700 {
        shell.click_text("Dang Quan");
    }
    match view {
        SetupView::Notice => {}
        SetupView::Dialog => {
            let state = shell.model.lock().state().clone();
            crate::e2ee_setup_ui::open(&shell.ctx, &state);
        }
        SetupView::Card => shell.open_privacy_page(),
    }
    shell.frames(40);
    shell
}

pub(in crate::ui_tests::snapshot_tests) fn login() -> Shell {
    Shell::new(|core| {
        let command = core.state_mut().start_qr_login();
        core.dispatch(command);
        core.apply(ClientEvent::QrReady {
            image: QrImage::Modules {
                size: 33,
                dark: (0..33 * 33).map(|i| (i * 7 + i / 33) % 3 == 0).collect(),
            },
            expires_at: Some(Timestamp(chrono::Local::now().timestamp_millis() + 100_000)),
        });
    })
}

pub(in crate::ui_tests::snapshot_tests) fn empty() -> Shell {
    Shell::new(main_shell)
}

pub(in crate::ui_tests::snapshot_tests) fn group() -> Shell {
    Shell::new(|core| {
        main_shell(core);
        open(core, "g:0");
        group_history(core);
    })
}

pub(in crate::ui_tests::snapshot_tests) fn cloud() -> Shell {
    Shell::new(|core| {
        main_shell(core);
        open(core, "u:me");
        cloud_history(core);
    })
}

pub(in crate::ui_tests::snapshot_tests) fn account() -> Shell {
    let mut shell = cloud();
    // The rail's own avatar.
    shell.click_at(Pos2::new(crate::rail::WIDTH / 2.0, 36.0));
    assert_eq!(shell.dialog(), Some(Dialog::Account));
    shell
}

#[test]
fn the_tools_tile_opens_its_menu_and_the_quick_message_manager() {
    let mut shell = cloud();
    // The tile above Settings: 15 px of margin, one 48 px tile and the 8 px gap below it.
    let tile = Pos2::new(
        crate::rail::WIDTH / 2.0,
        SIZE[1] as f32 - 15.0 - 48.0 - 8.0 - 24.0,
    );
    shell.press_at(tile);
    assert!(shell.text_at("Quick messages").is_some());
    assert!(shell.text_at("Manage labels…").is_some());
    shell.click_text("Quick messages");
    assert!(shell.text_at("Quick messages (0/50)").is_some());
}

#[test]
fn translating_a_message_asks_once_and_shows_the_answer() {
    let mut shell = group();
    let conv = zalor_model::ConvId::new("g:0");
    let (uid, text) = {
        let model = shell.model.lock();
        let window = model.state().messages(&conv).unwrap();
        window
            .iter()
            .find_map(|m| {
                let text = m.body.text()?;
                zalor_model::translate::detect(text)?;
                Some((m.uid, text.to_owned()))
            })
            .unwrap()
    };
    {
        let mut core = shell.model.lock();
        let prefs = shell.app.settings_prefs().clone();
        shell.app.translate_ui().open(&mut core, &conv, uid, &prefs);
    }
    shell.frames(3);
    assert!(shell.text_at("Allow").is_some());
    shell.click_text("Allow");
    let req = shell.model.lock().state().translation().unwrap().req;
    shell.model.lock().apply(ClientEvent::Translate(
        zalor_model::translate::TranslateEvent {
            req,
            result: Ok(format!("translated: {text}")),
        },
    ));
    shell.frames(12);
    assert!(shell.text_at("Copy translation").is_some());
    assert!(shell.text_at("Translated by Zalo AI").is_some());
    assert!(shell.app.settings_prefs().translate_allowed.contains("g:0"));
}

pub(in crate::ui_tests::snapshot_tests) fn settings() -> Shell {
    let mut shell = cloud();
    shell.click_text(icons::GEAR_SIX);
    assert_eq!(shell.dialog(), Some(Dialog::Settings(Page::General)));
    shell
}

pub(in crate::ui_tests::snapshot_tests) fn contacts() -> Shell {
    let mut shell = empty();
    shell.click_text(icons::ADDRESS_BOOK);
    shell
}

// --- Scenes for the screens added to the reference later ---------------------------------

/// A PNG of `w` x `h` pixels: a diagonal gradient between two colours with a few stripes.
pub(super) fn png(w: u32, h: u32, a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let t = (x + y) as f32 / (w + h) as f32;
        let stripe = (x / 24 + y / 24) % 2 == 0;
        let mix = |i: usize| {
            let v = f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t;
            (if stripe { v } else { v * 0.88 }) as u8
        };
        image::Rgba([mix(0), mix(1), mix(2), 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("encode a PNG");
    out.into_inner()
}

fn media(_core: &mut ModelCore, url: &str, w: u32, h: u32, a: [u8; 3], b: [u8; 3]) {
    PICTURES.with(|p| p.borrow_mut().insert(url.into(), png(w, h, a, b)));
}

fn photo(url: &str, w: u32, h: u32) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind: AttachmentKind::Image {
            width: w,
            height: h,
        },
        name: String::new(),
        url: Some(url.into()),
        full_url: Some(url.into()),
        ..Attachment::default()
    })
}

fn react(mut m: IncomingMessage, icon: &str, who: &[&str]) -> IncomingMessage {
    for w in who {
        m.reactions.add(icon, &UserId::new(*w), 1);
    }
    m
}

/// Links with a preview and reactions, a name card, a sticker: the official client's
/// message kinds beyond text and files, in one group.
fn rich_history(core: &mut ModelCore) {
    let base = day_at(0, 11, 20);
    media(
        core,
        "https://cdn.test/st.png",
        160,
        160,
        [255, 190, 60],
        [230, 90, 60],
    );
    let link = |n, sender, m, host: &str, title: &str, desc: &str| {
        msg(
            n,
            sender,
            ts(base, m),
            MessageBody::Link(zalor_model::LinkPreview {
                url: format!("https://{host}/page"),
                title: title.into(),
                description: desc.into(),
                thumb_url: None,
                site: host.into(),
                sticker_pack: None,
                text: String::new(),
            }),
        )
    };
    core.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("g:0"),
        messages: vec![
            link(
                1,
                "lan",
                0,
                "example.org",
                "Coach bot",
                "You can contact the helper bot right away.",
            ),
            react(
                link(
                    2,
                    "me",
                    10,
                    "demo.example.net",
                    "Project web demo",
                    "The client's web demo, with scripted data and no account.",
                ),
                "\u{2764}",
                &["lan"],
            ),
            msg(
                3,
                "me",
                ts(base, 12),
                MessageBody::Contact(zalor_model::ContactCard {
                    user_id: Some(UserId::new("f6")),
                    name: "Dang Quan".into(),
                    avatar_url: None,
                    detail: String::new(),
                }),
            ),
            msg(
                4,
                "me",
                ts(base, 15),
                MessageBody::Sticker(zalor_model::Sticker {
                    id: 7,
                    category: 1,
                    url: Some("https://cdn.test/st.png".into()),
                }),
            ),
        ],
        has_older: false,
    });
}

/// A poll notice and card, a recalled message, a reaction chip with several icons, and four
/// photos (the viewer and the storage view use them).
fn poll_history(core: &mut ModelCore) {
    let base = day_at(0, 21, 5);
    let hues = [
        ([250, 160, 90], [200, 60, 50]),
        ([90, 170, 250], [30, 70, 160]),
        ([120, 210, 140], [30, 120, 90]),
        ([240, 200, 90], [160, 90, 30]),
    ];
    for (i, (a, b)) in hues.iter().enumerate() {
        let (w, h) = if i % 2 == 0 { (520, 380) } else { (380, 520) };
        media(core, &format!("https://cdn.test/p{i}.png"), w, h, *a, *b);
    }
    let mut msgs = vec![
        msg(1, "lan", ts(base, -60), MessageBody::Recalled),
        react(
            msg(
                2,
                "an",
                ts(base, -50),
                MessageBody::Text("@All we all sing this one at the end of the evening".into()),
            ),
            "\u{2764}",
            &["lan", "an"],
        ),
    ];
    for i in 0..4_usize {
        let (w, h) = if i % 2 == 0 { (520, 380) } else { (380, 520) };
        msgs.push(msg(
            10 + i,
            "lan",
            ts(base, -40 + i64::try_from(i).unwrap_or(0)),
            photo(&format!("https://cdn.test/p{i}.png"), w, h),
        ));
    }
    msgs.push(msg(
        20,
        "an",
        ts(base, 0),
        MessageBody::Poll(zalor_model::Poll {
            question: "Which seat do you want on the coach?".into(),
            event: Some("An voted in the poll: Which seat do you want on the coach?".into()),
            poll_id: None,
        }),
    ));
    msgs.push(msg(
        21,
        "an",
        ts(base, 1),
        MessageBody::Poll(zalor_model::Poll {
            question: "Which seat do you want on the coach?".into(),
            event: None,
            poll_id: None,
        }),
    ));
    core.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("g:0"),
        messages: msgs,
        has_older: false,
    });
}

/// Members, an owner and the settings of group `g:0`, as the model would hold them once
/// the group dialogs asked.
fn group_members(core: &mut ModelCore) {
    let ids = ["lan", "an", "binh", "f0", "f1", "f2", "f3", "f4"];
    let names = [
        "Lan Pham", "An Tran", "Binh Le", "An Binh", "Anh Dung", "Bao Chau", "Bich Dao", "Cam Ly",
    ];
    let profiles = ids
        .iter()
        .zip(names)
        .map(|(id, name)| Profile {
            user_id: UserId::new(*id),
            display_name: name.into(),
            avatar_url: None,
        })
        .collect();
    core.apply(ClientEvent::GroupMembersLoaded {
        conv: ConvId::new("g:0"),
        members: zalor_model::GroupMembers {
            members: ids.iter().map(|i| UserId::new(*i)).collect(),
            admins: vec![UserId::new("an")],
            owner: Some(UserId::new("lan")),
        },
        profiles,
    });
    core.apply(ClientEvent::GroupAdmin(
        zalor_model::group_admin::AdminEvent::Loaded {
            conv: ConvId::new("g:0"),
            description: String::new(),
            settings: zalor_model::group_admin::GroupSettings {
                enable_msg_history: true,
                sign_admin_msg: true,
                ..Default::default()
            },
            link: None,
            pending: Vec::new(),
            blocked: Vec::new(),
            profiles: Vec::new(),
        },
    ));
}

fn group_with(history: fn(&mut ModelCore)) -> Shell {
    Shell::new(move |core| {
        main_shell(core);
        open(core, "g:0");
        history(core);
        group_members(core);
    })
}

pub(in crate::ui_tests::snapshot_tests) fn rich() -> Shell {
    let mut shell = group_with(rich_history);
    if let Some(sheet) = sprite_from_env() {
        crate::emoji_art::install(&shell.ctx, sheet);
    }
    shell.settle();
    shell
}

/// Zalo's real sprite sheet for a look at the pictures, from the folder named by
/// `ZALOR_EMOJI_SPRITE_DIR` (`emoji.png` and `cells.tsv`, lines of `key<TAB>col<TAB>row`).
/// Without the variable the scenes draw with zalor's own art, as the app does offline. The
/// sheet is Zalo's and is never part of the repository or the tests.
fn sprite_from_env() -> Option<zalor_model::EmojiSheet> {
    let dir = std::path::PathBuf::from(std::env::var_os("ZALOR_EMOJI_SPRITE_DIR")?);
    let image = image::open(dir.join("emoji.png")).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    let cells = std::fs::read_to_string(dir.join("cells.tsv")).ok()?;
    let cells: std::collections::HashMap<String, (u16, u16)> = cells
        .lines()
        .filter_map(|line| {
            let mut it = line.split('\t');
            Some((
                it.next()?.to_owned(),
                (it.next()?.parse().ok()?, it.next()?.parse().ok()?),
            ))
        })
        .collect();
    Some(zalor_model::EmojiSheet {
        width,
        height,
        rgba: image.into_raw().into(),
        columns: 51,
        cells: std::sync::Arc::new(cells),
    })
}

pub(in crate::ui_tests::snapshot_tests) fn polls() -> Shell {
    let mut shell = group_with(poll_history);
    shell.settle();
    shell
}

/// What `poll_card` and the poll dialog scenes show, the layout of the reference's poll
/// screens with made-up people and text: a card left over from a long message, vote notices
/// that fold into one ("View more"), a join notice, a mention, and on the next day more vote
/// notices, the close notice and the poll's card with its results.
fn poll_card_history(core: &mut ModelCore) {
    use zalor_model::group_tools::{Poll as BoardPoll, PollOption, ToolEvent};
    let day = day_at(1, 22, 57);
    let next = day_at(0, 8, 20);
    let event = |n, who: &str, text: &str, at| {
        msg(
            n,
            who,
            at,
            MessageBody::Poll(zalor_model::Poll {
                question: String::new(),
                event: Some(text.into()),
                poll_id: Some(7),
            }),
        )
    };
    let question = "Sunday lunch: where shall we eat?";
    let voted = |who: &str| format!("{who} voted in the poll: Sunday lunch: wher\u{2026}");
    let messages = vec![
        msg(
            1,
            "an",
            ts(day, -400),
            MessageBody::Text(
                "Booked the small hall for the whole afternoon, so nobody has to rush. \
                     Please bring chairs if you have spare ones."
                    .into(),
            ),
        ),
        event(2, "lan", &voted("Lan Pham"), ts(day, -2)),
        event(3, "an", &voted("An Tran"), ts(day, -1)),
        event(4, "binh", &voted("Binh Le"), ts(day, 0)),
        msg(
            5,
            "lan",
            ts(day, 40),
            MessageBody::Notice("Bao Chau was added to the group by Lan Pham".into()),
        ),
        msg(
            6,
            "binh",
            ts(day, 95),
            MessageBody::Text("@Bao Chau @Cam Ly please vote for Sunday lunch".into()),
        ),
        event(7, "lan", &voted("Lan Pham"), ts(next, 0)),
        event(8, "an", &voted("An Tran"), ts(next, 1)),
        event(
            9,
            "lan",
            "Lan Pham closed the poll: Sunday lunch: wher\u{2026}",
            ts(next, 2),
        ),
        msg(
            10,
            "lan",
            ts(next, 3),
            MessageBody::Poll(zalor_model::Poll {
                question: question.into(),
                event: None,
                poll_id: Some(7),
            }),
        ),
    ];
    core.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("g:0"),
        messages,
        has_older: false,
    });
    let option = |id, content: &str, votes, voted| PollOption {
        id,
        content: content.into(),
        votes,
        voted,
        voters: Vec::new(),
    };
    core.apply(ClientEvent::GroupTools(ToolEvent::Loaded {
        conv: ConvId::new("g:0"),
        polls: Some(vec![BoardPoll {
            id: 7,
            conv: ConvId::new("g:0"),
            creator: UserId::new("lan"),
            question: question.into(),
            options: vec![
                option(1, "The noodle place by the lake", 14, true),
                option(2, "Rice and grilled fish downtown", 1, false),
            ],
            multi: true,
            allow_add: true,
            closed: true,
            deadline: Some(Timestamp(day_at(0, 0, 0))),
            created: Timestamp(day),
            joined: true,
            voter_count: 15,
            ..BoardPoll::default()
        }]),
        reminders: None,
        notes: None,
    }));
}

/// The poll card and its notices: picture-5 of the reference.
pub(in crate::ui_tests::snapshot_tests) fn poll_card() -> Shell {
    let mut shell = group_with(poll_card_history);
    shell.settle();
    shell
}

/// "View votes" on the card: the poll's details dialog.
pub(in crate::ui_tests::snapshot_tests) fn poll_details() -> Shell {
    let mut shell = poll_card();
    shell.click_text("View votes");
    shell.settle();
    shell
}

/// The info panel's "Note, pin, poll" row opened: the poll as the narrow column shows it.
pub(in crate::ui_tests::snapshot_tests) fn poll_panel() -> Shell {
    let mut shell = poll_card();
    shell.click_text("Note, pin, poll");
    shell
}

/// The "Create Poll" dialog, narrow: picture-6.
pub(in crate::ui_tests::snapshot_tests) fn poll_create() -> Shell {
    let mut shell = poll_card();
    shell.app.open_create_poll(&ConvId::new("g:0"));
    shell.frames(30);
    shell
}

/// The dialog filled in with three options and a deadline, its picker open: what picture-6
/// and 7 do not show (Create enabled, a removable option, the calendar).
pub(in crate::ui_tests::snapshot_tests) fn poll_create_filled() -> Shell {
    let mut shell = poll_create_advanced();
    if let Some(form) = shell.app.poll_form_mut() {
        form.draft.question = "Sunday lunch: where shall we eat?".into();
        form.draft.options = vec![
            "The noodle place by the lake".into(),
            "Rice and grilled fish downtown".into(),
            String::new(),
        ];
        form.draft.hide_results = true;
    }
    shell.frames(10);
    shell.press_at(Pos2::new(1190.0, 359.0));
    shell
}

/// The poll scenes in Vietnamese (longer labels).
pub(in crate::ui_tests::snapshot_tests) fn poll_card_vi() -> Shell {
    crate::i18n::with_lang(crate::i18n::Lang::Vi, poll_card)
}

pub(in crate::ui_tests::snapshot_tests) fn poll_create_advanced_vi() -> Shell {
    crate::i18n::with_lang(crate::i18n::Lang::Vi, poll_create_advanced)
}

/// The same dialog with its settings column opened by the gear: picture-7.
pub(in crate::ui_tests::snapshot_tests) fn poll_create_advanced() -> Shell {
    let mut shell = poll_create();
    shell.click_at(Pos2::new(754.0, 653.0));
    shell
}

/// The right-click menu on the last (outgoing) bubble of the rich group.
pub(in crate::ui_tests::snapshot_tests) fn message_menu() -> Shell {
    let mut shell = rich();
    shell.right_click_at(Pos2::new(1390.0, 380.0));
    shell
}

/// The pointer on a bubble: the hover buttons and the react button.
pub(in crate::ui_tests::snapshot_tests) fn message_hover() -> Shell {
    let mut shell = rich();
    shell.hover_at(Pos2::new(1390.0, 380.0));
    shell
}

/// The emoji picker, from the smiley at the composer's right end.
pub(in crate::ui_tests::snapshot_tests) fn emoji() -> Shell {
    let mut shell = rich();
    shell.press_at(Pos2::new(1507.0, 906.0));
    shell
}

/// A direct chat with emoji in the messages: Zalo's text codes, Unicode emoji and reactions.
pub(in crate::ui_tests::snapshot_tests) fn emoji_inline() -> Shell {
    let mut shell = Shell::new(|core| {
        main_shell(core);
        open(core, "u:1");
        let base = day_at(0, 9, 30);
        let text = |n, sender, m, t: &str| msg(n, sender, ts(base, m), MessageBody::Text(t.into()));
        let mut reacted = text(3, "f1", 3, "Great, see you there /-strong");
        reacted.reactions.add("\u{1f606}", &UserId::new("me"), 1);
        reacted.reactions.add("\u{2764}", &UserId::new("f1"), 1);
        reacted.reactions.add("\u{1f44d}", &UserId::new("f1"), 1);
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("u:1"),
            messages: vec![
                text(1, "f1", 0, "Are we still on for tomorrow? :) :d"),
                text(
                    2,
                    "me",
                    2,
                    "Yes! /-heart see you at nine \u{1f600} \u{1f44d}\u{1f3fd}",
                ),
                reacted,
                text(4, "me", 5, ":-(( I forgot the notes ;-d :v \u{1f62d}"),
            ],
            has_older: false,
        });
    });
    if let Some(sheet) = sprite_from_env() {
        crate::emoji_art::install(&shell.ctx, sheet);
    }
    shell.settle();
    shell
}

/// The emoji picker after two picks (the crying face, then the grin), so "Recent" shows.
pub(in crate::ui_tests::snapshot_tests) fn emoji_recent() -> Shell {
    let mut shell = emoji();
    shell.click_at(Pos2::new(1400.0, 566.0));
    shell.click_at(Pos2::new(1400.0, 678.0));
    shell
}

/// The sticker panel, from the toolbar's first button.
pub(in crate::ui_tests::snapshot_tests) fn stickers() -> Shell {
    let mut shell = rich();
    shell.press_at(Pos2::new(433.0, 862.0));
    shell
}

/// The sticker panel with packs, a recent list, pictures and a sprite sheet (every sticker
/// shares one picture and one sheet).
pub(in crate::ui_tests::snapshot_tests) fn stickers_filled() -> Shell {
    use zalor_model::{StickerInfo, StickerPack};
    let mut shell = Shell::new(|core| {
        main_shell(core);
        open(core, "g:0");
        rich_history(core);
        group_members(core);
        let still = "https://cdn.test/st.png";
        let sprite = "https://cdn.test/sprite.png";
        media(core, sprite, 1280, 160, [60, 120, 255], [255, 60, 120]);
        let sticker = |id: u64, cate: u64| StickerInfo {
            id,
            cate_id: cate,
            kind: 7,
            url: Some(still.into()),
            sprite_url: Some(sprite.into()),
            text: String::new(),
            total_frames: 8,
            interval_ms: 100,
            fkey: 0,
        };
        let state = core.state_mut();
        state.apply(ClientEvent::StickerPacksLoaded(
            (1..=3)
                .map(|id| StickerPack {
                    id,
                    name: format!("Gau {id}"),
                    icon_url: Some(still.into()),
                    total: 10,
                })
                .collect(),
        ));
        state.apply(ClientEvent::RecentStickersLoaded(
            (90..93).map(|i| sticker(i, 1)).collect(),
        ));
        for pack in 1..=2 {
            state.apply(ClientEvent::StickersLoaded {
                pack,
                stickers: (0..10).map(|i| sticker(pack * 10 + i, pack)).collect(),
            });
        }
        // The sticker of the log has its sprite too.
        state.apply(ClientEvent::StickerLoaded(sticker(7, 1)));
    });
    shell.settle();
    shell.press_at(Pos2::new(433.0, 862.0));
    shell.settle();
    shell
}

/// The name card picker, from the toolbar's fourth button.
pub(in crate::ui_tests::snapshot_tests) fn name_card() -> Shell {
    let mut shell = rich();
    shell.press_at(Pos2::new(565.0, 862.0));
    shell
}

/// "Add members", from the info panel's quick action.
pub(in crate::ui_tests::snapshot_tests) fn add_members() -> Shell {
    let mut shell = rich();
    // The header person-plus button; the info panel quick action does nothing yet.
    shell.click_at(Pos2::new(1469.0, 35.0));
    shell
}

/// The member list, from the info panel's row.
pub(in crate::ui_tests::snapshot_tests) fn members() -> Shell {
    let mut shell = rich();
    shell.click_at(Pos2::new(1660.0, 448.0));
    shell
}

/// The group settings, from the quick action next to Add members.
pub(in crate::ui_tests::snapshot_tests) fn manage_group() -> Shell {
    let mut shell = rich();
    // The Group settings row; the quick action beside Add members does nothing yet.
    shell.click_at(Pos2::new(1666.0, 486.0));
    shell
}

/// The info panel scrolled to its end.
pub(in crate::ui_tests::snapshot_tests) fn panel_bottom() -> Shell {
    let mut shell = polls();
    shell.scroll_at(Pos2::new(1744.0, 600.0), -3000.0);
    shell
}

/// The image viewer opened on a photo of the poll group.
pub(in crate::ui_tests::snapshot_tests) fn viewer() -> Shell {
    let mut shell = polls();
    shell.click_at(Pos2::new(600.0, 400.0));
    shell.settle();
    shell
}

/// The storage view of the group's photos, opened from the info panel's "View all".
pub(in crate::ui_tests::snapshot_tests) fn storage() -> Shell {
    let mut shell = polls();
    shell.scroll_at(Pos2::new(1744.0, 600.0), -3000.0);
    shell.click_text("View all");
    shell.settle();
    shell
}

/// A direct chat, with the info panel closed.
pub(in crate::ui_tests::snapshot_tests) fn direct() -> Shell {
    Shell::new(|core| {
        main_shell(core);
        open(core, "u:1");
        let base = day_at(0, 9, 30);
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("u:1"),
            messages: vec![
                msg(
                    1,
                    "f1",
                    ts(base, 0),
                    MessageBody::Text("Are we still on for tomorrow?".into()),
                ),
                msg(
                    2,
                    "me",
                    ts(base, 2),
                    MessageBody::Text("Yes, see you at nine.".into()),
                ),
                msg(
                    3,
                    "f1",
                    ts(base, 3),
                    MessageBody::Text("Great, bring the notes".into()),
                ),
            ],
            has_older: false,
        });
    })
}

// --- The three reference screens (picture-1..3 of the official client), with invented data ---
