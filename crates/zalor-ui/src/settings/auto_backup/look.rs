//! What the backup being looked into holds, and the picking of chats to bring back.

use std::collections::BTreeSet;

use egui::{Id, ScrollArea, Ui};

use super::{Look, LookChat, Request, View, date_time, grouped, hint};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::i18n::{t, tf};
use crate::tokens::space;

/// The height of the list before it scrolls.
const LIST: f32 = 320.0;

pub(super) fn show(
    ui: &mut Ui,
    view: &View,
    look: &Look,
    picked: &mut BTreeSet<String>,
    requests: &mut Vec<Request>,
) {
    ui.add_space(space::S);
    let chats = look.chats.len().to_string();
    let messages = grouped(look.chats.iter().map(|c| c.messages).sum());
    ui.label(tf(
        "autobackup.look_title",
        &[
            ("when", &date_time(look.at)),
            ("chats", &chats),
            ("n", &messages),
        ],
    ));
    if look.withheld {
        hint(ui, t("autobackup.look_withheld"));
    } else {
        hint(ui, t("autobackup.look_hint"));
    }
    ScrollArea::vertical()
        .id_salt("zalor-autobackup-look")
        .max_height(LIST)
        .show(ui, |ui| {
            for chat in &look.chats {
                row(ui, chat, picked);
            }
        });
    ui.horizontal_wrapped(|ui| {
        if Button::primary(t("autobackup.restore_chosen"))
            .enabled(!picked.is_empty() && !view.busy)
            .show(ui)
            .clicked()
        {
            requests.push(Request::RestoreChats(picked.iter().cloned().collect()));
        }
        if Button::text(t("common.close")).show(ui).clicked() {
            requests.push(Request::CloseLook);
        }
    });
}

fn row(ui: &mut Ui, chat: &LookChat, picked: &mut BTreeSet<String>) {
    let name = if chat.name.is_empty() {
        t("autobackup.look_unnamed")
    } else {
        &chat.name
    };
    let mut about = tf(
        "autobackup.look_messages",
        &[("n", &grouped(chat.messages))],
    );
    if let Some((from, to)) = chat.span {
        let day = |at| {
            date_time(at)
                .split(' ')
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        about = format!("{about} · {} – {}", day(from), day(to));
    }
    if chat.draft {
        about = format!("{about} · {}", t("autobackup.look_draft"));
    }
    let on = picked.contains(&chat.conv);
    let id = Id::NULL.with("zalor-autobackup-chat").with(&chat.conv);
    if Checkbox::new(id, on, name)
        .show_row(ui, Some(&about))
        .clicked()
    {
        if on {
            picked.remove(&chat.conv);
        } else {
            picked.insert(chat.conv.clone());
        }
    }
}
