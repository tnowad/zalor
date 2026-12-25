//! The chat list's folders, filters, archive and snooze through the whole window, at the five
//! sizes. With `ZALOR_SNAPSHOT_DIR` set each screen is saved in both themes and both languages.

use egui::Pos2;
use zalor_model::organizer::arrange::{ChatKind, Folder};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, Preview, Timestamp, UserId,
};

use super::Shell;
use crate::i18n::{Lang, t, with_lang};

const SIZES: [[usize; 2]; 5] = [[320, 568], [360, 800], [800, 360], [768, 1024], [1280, 800]];

fn shell(size: [usize; 2]) -> Shell {
    Shell::build(
        |core| {
            core.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Minh".into(),
                phone: None,
                avatar_url: None,
            }));
            let names = [
                "Trần Văn An",
                "Nhóm Gia Đình",
                "Lan Phương",
                "Dự án Sông Hồng và những người bạn",
                "Bình",
                "Câu lạc bộ chạy bộ",
                "Hà",
                "Quốc Bảo",
            ];
            let now = crate::time_fmt::now().millis();
            core.apply(ClientEvent::ConversationsLoaded(
                names
                    .iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let kind = if i % 2 == 1 {
                            ConversationKind::Group { member_count: 5 }
                        } else {
                            ConversationKind::Direct {
                                peer: UserId::new(format!("u{i}")),
                            }
                        };
                        let mut c = Conversation::new(ConvId::new(format!("c{i}")), kind, *name);
                        let ts = Timestamp(now - 600_000 * i64::try_from(i).unwrap_or(0));
                        c.unread = u32::from(i % 3 == 0);
                        c.last_activity = ts;
                        c.last_message = Some(Preview {
                            sender: UserId::new(if i % 3 == 1 { "me" } else { "u0" }),
                            text: "Chiều nay họp lúc ba giờ nhé".into(),
                            ts,
                        });
                        c
                    })
                    .collect(),
            ));
            let later = Timestamp(now + 86_400_000);
            core.state_mut().set_archived(&ConvId::new("c6"), true);
            core.state_mut().snooze_chat(&ConvId::new("c7"), later);
            core.state_mut().arrange(|a| {
                for (name, icon, kind) in [
                    ("Công việc", 1, ChatKind::Groups),
                    ("Bạn bè thân thiết", 2, ChatKind::People),
                ] {
                    let mut f = Folder {
                        name: name.into(),
                        icon,
                        ..Folder::default()
                    };
                    f.rules.kind = kind;
                    a.put_folder(f);
                }
            });
        },
        &[],
        size,
    )
}

fn save(shell: &mut Shell, name: &str) {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("create the snapshot folder");
    for (dark, theme) in [(false, "light"), (true, "dark")] {
        shell.set_dark(dark);
        shell
            .canvas()
            .save(&dir.join(format!("{name}-{theme}.png")));
    }
    shell.set_dark(false);
}

/// The "…" button of the tab row: just right of the filter's caret.
fn dots(shell: &Shell) -> Pos2 {
    let caret = shell
        .rightmost_text(crate::icons::CARET_DOWN)
        .expect("the filter");
    Pos2::new(caret.x + 28.0, caret.y)
}

#[test]
fn folders_filters_and_snooze_fit_every_size() {
    let mut failed = Vec::new();
    for lang in Lang::ALL {
        with_lang(lang, || {
            for size in SIZES {
                let tag = format!("{}x{}-{}", size[0], size[1], lang.code());
                let mut s = shell(size);
                save(&mut s, &format!("list-{tag}"));
                if s.text_at("Công việc").is_none() {
                    failed.push(format!("{tag}: the folder is not offered"));
                }

                let caret = s
                    .rightmost_text(crate::icons::CARET_DOWN)
                    .expect("the filter");
                s.click_at(caret);
                save(&mut s, &format!("filters-{tag}"));
                s.click_text(t("list.filter_groups"));
                s.click_at(
                    s.rightmost_text(crate::icons::CARET_DOWN)
                        .expect("the filter"),
                );
                s.click_text(t("list.filter_unread"));
                save(&mut s, &format!("filtered-{tag}"));

                let mut s = shell(size);
                s.click_at(dots(&s));
                save(&mut s, &format!("more-{tag}"));
                s.click_text(t("folders.manage"));
                save(&mut s, &format!("folders-{tag}"));
                if s.whole_text(t("folders.new")) != Some(true) && size[1] > 400 {
                    failed.push(format!("{tag}: New folder is out of sight"));
                }

                let mut s = shell(size);
                s.click_at(dots(&s));
                s.click_text(t("folders.manage"));
                if let Some(at) = s.text_at(crate::icons::PENCIL_SIMPLE) {
                    s.click_at(at);
                    save(&mut s, &format!("folder-edit-{tag}"));
                    if s.whole_text(t("folders.save")) != Some(true) {
                        failed.push(format!("{tag}: Save is out of sight"));
                    }
                } else {
                    failed.push(format!("{tag}: no edit button"));
                }

                let mut s = shell(size);
                let row = s.text_at("Lan Phương").expect("a row");
                s.right_click_at(row);
                save(&mut s, &format!("row-menu-{tag}"));
                // The menu is longer than a short window: it scrolls to what is below.
                if let Some(at) = s.text_at(t("list.archive")) {
                    s.click_at(at);
                    s.frames(2);
                    save(&mut s, &format!("undo-{tag}"));
                    if s.whole_text(t("list.undo")) != Some(true) {
                        failed.push(format!("{tag}: no Undo after archiving"));
                    }
                } else {
                    failed.push(format!("{tag}: the row menu has no Archive"));
                }

                let mut s = shell(size);
                let row = s.text_at("Lan Phương").expect("a row");
                s.right_click_at(row);
                if let Some(at) = s.text_at(t("select.menu")) {
                    s.click_at(at);
                    s.frames(2);
                    save(&mut s, &format!("selection-{tag}"));
                    // The bar must leave the chats in sight.
                    if size[1] > 500 && s.whole_text("Lan Phương") != Some(true) {
                        failed.push(format!("{tag}: the selection bar pushes the chats away"));
                    }
                } else {
                    failed.push(format!("{tag}: the row menu has no selection"));
                }

                let mut s = shell(size);
                crate::snooze::request(&s.ctx, ConvId::new("c2"), None);
                s.frames(40);
                save(&mut s, &format!("snooze-{tag}"));
                if s.whole_text(t("snooze.set")).is_none() {
                    failed.push(format!("{tag}: no way to set a time"));
                }

                let mut s = shell(size);
                s.click_at(dots(&s));
                s.click_text(t("archive.title"));
                save(&mut s, &format!("archive-{tag}"));
                if s.text_at("Hà").is_none() {
                    failed.push(format!("{tag}: the archived chat is not listed"));
                }
            }
        });
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// One column wide enough (a phone on its side, a small window): the folders stand beside the
/// chats, and choosing one there shows it.
#[test]
fn folders_stand_beside_the_chats_in_a_wide_column() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            let mut s = shell([640, 360]);
            save(&mut s, &format!("side-{}", lang.code()));
            let entry = s.text_at("Công việc").expect("the folder in the side list");
            assert!(entry.x < 160.0, "{entry:?}");
            s.click_at(entry);
            save(&mut s, &format!("side-folder-{}", lang.code()));
            assert!(s.text_at("Lan Phương").is_none());
            assert!(s.text_at("Nhóm Gia Đình").is_some());
        });
    }
}

/// With two folders the desktop's column is too narrow for every tab: the wheel reaches them.
#[test]
fn a_mouse_wheel_reaches_the_folders_that_do_not_fit() {
    let mut s = shell([1280, 800]);
    let last = "Bạn bè thân thiết";
    assert_ne!(s.whole_text(last), Some(true));
    let tab = s.text_at(t("chats.other")).expect("the tabs");
    s.scroll_at(tab, -400.0);
    s.settle();
    assert_eq!(s.whole_text(last), Some(true));
}
