//! The Agenda of the To-do section through the whole window, on a phone and a desktop. With
//! `ZALOR_SNAPSHOT_DIR` set each screen is saved.

use zalor_model::planner::{Every, Own};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, Reactions, Timestamp, UserId,
};

use super::Shell;
use crate::i18n::{Lang, t, with_lang};

fn shell(size: [usize; 2]) -> Shell {
    Shell::build(
        |core| {
            core.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Minh".into(),
                phone: None,
                avatar_url: None,
            }));
            let id = ConvId::new("c0");
            core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                id.clone(),
                ConversationKind::Group { member_count: 5 },
                "Gia đình",
            )]));
            let now = crate::time_fmt::now();
            for (title, after, every) in [
                ("Gọi cho mẹ", 60_000, Every::Once),
                ("Cúng rằm", 3_600_000, Every::LunarMonthly),
                ("Đóng tiền điện", 3 * 86_400_000, Every::Monthly),
            ] {
                let own = Own {
                    title: title.into(),
                    at: now.millis() + after,
                    every,
                    conv: (every == Every::Once).then(|| id.clone()),
                    ..Own::default()
                };
                core.state_mut().add_reminder(own, now);
            }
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
    shell.canvas().save(&dir.join(format!("{name}-light.png")));
}

#[test]
fn the_agenda_is_reached_from_the_to_do_section() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            for size in [[360, 800], [1280, 800]] {
                let tag = format!("{}x{}-{}", size[0], size[1], lang.code());
                let mut s = shell(size);
                let rail = s
                    .text_at(t("rail.todo"))
                    .or_else(|| s.text_at(crate::icons::LIST_CHECKS))
                    .expect("the To-do tile");
                s.click_at(rail);
                s.click_text(t("agenda.view"));
                s.click_text(t("agenda.week"));
                save(&mut s, &format!("agenda-{tag}"));
                assert!(s.text_at("Gọi cho mẹ").is_some(), "{tag}");
                s.click_text("Gọi cho mẹ");
                save(&mut s, &format!("agenda-row-{tag}"));
                s.click_text(t("agenda.month"));
                save(&mut s, &format!("agenda-month-{tag}"));
            }
        });
    }
}

#[test]
fn a_message_with_a_time_offers_a_reminder_above_the_composer() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            for size in [[360, 800], [1280, 800]] {
                let tag = format!("{}x{}-{}", size[0], size[1], lang.code());
                let mut s = chat_with_a_time(size);
                s.frames(5);
                save(&mut s, &format!("offer-{tag}"));
                assert!(
                    s.text_at(t("agenda.offer.keep")).is_some(),
                    "{tag}: no offer"
                );
                s.click_text(t("agenda.offer.keep"));
                s.frames(3);
                assert!(
                    s.text_at(t("agenda.offer.keep")).is_none(),
                    "{tag}: still offered"
                );
            }
        });
    }
}

fn chat_with_a_time(size: [usize; 2]) -> Shell {
    Shell::build(
        |core| {
            core.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Minh".into(),
                phone: None,
                avatar_url: None,
            }));
            let conv = ConvId::new("c0");
            core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                conv.clone(),
                ConversationKind::Direct {
                    peer: UserId::new("an"),
                },
                "An",
            )]));
            let now = crate::time_fmt::now().millis();
            core.apply(ClientEvent::HistoryLoaded {
                conv: conv.clone(),
                messages: vec![IncomingMessage {
                    server_id: MsgId::new("m1"),
                    local_id: None,
                    sender: UserId::new("an"),
                    ts: Timestamp(now - 60_000),
                    body: MessageBody::Text("Ngày mai 3h chiều họp nhé".into()),
                    reactions: Reactions::default(),
                }],
                has_older: false,
            });
            let commands = core.state_mut().open_conversation(&conv);
            core.dispatch_all(commands);
        },
        &[],
        size,
    )
}
