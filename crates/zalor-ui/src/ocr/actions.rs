//! What can be done with the links and numbers in recognised text.

use egui::{Context, OpenUrl, Ui};

use crate::components::button::Button;
use crate::i18n::tf;
use crate::message_log::{find_links, link_url};

/// The most buttons shown.
const MOST: usize = 8;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Action {
    /// Open the address, as a link in a message is opened.
    Open(String),
    /// Look the number up on Zalo, as a `zalo.me/phone/` link does.
    Find(String),
    Copy(String),
}

/// The actions for `text`, in the order found.
pub(super) fn actions(text: &str) -> Vec<(String, Action)> {
    let mut out: Vec<(String, Action)> = Vec::new();
    for range in find_links(text) {
        let url = link_url(&text[range]);
        if crate::card_actions::may_open(&url) {
            let label = tf("ocr.open", &[("x", &url)]);
            out.push((label, Action::Open(url)));
        }
    }
    let numbers = zalor_ocr::find::numbers(text);
    for phone in numbers.phones {
        let find = tf("ocr.find", &[("x", &phone)]);
        out.push((find, Action::Find(phone.clone())));
        out.push((tf("ocr.copy_number", &[("x", &phone)]), Action::Copy(phone)));
    }
    for account in numbers.accounts {
        let label = tf("ocr.copy_account", &[("x", &account)]);
        out.push((label, Action::Copy(account)));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(label, _)| seen.insert(label.clone()));
    out.truncate(MOST);
    out
}

fn run(ctx: &Context, action: &Action) {
    match action {
        Action::Open(url) => ctx.open_url(OpenUrl::new_tab(url)),
        // The app takes this link itself and asks before anything goes to Zalo.
        Action::Find(phone) => {
            let number = phone.trim_start_matches('+');
            ctx.open_url(OpenUrl::new_tab(format!("https://zalo.me/phone/{number}")));
        }
        Action::Copy(text) => ctx.copy_text(text.clone()),
    }
}

/// The buttons for `actions`; says whether one that leaves the picture was pressed.
pub(super) fn show(ui: &mut Ui, actions: &[(String, Action)]) -> bool {
    let mut left = false;
    ui.horizontal_wrapped(|ui| {
        for (label, action) in actions {
            if Button::secondary(label).one_line().show(ui).clicked() {
                run(ui.ctx(), action);
                left |= !matches!(action, Action::Copy(_));
            }
        }
    });
    left
}
