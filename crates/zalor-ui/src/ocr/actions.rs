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
            let label = tf("ocr.open", &[("x", &shown(&url))]);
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
    let mut kept: Vec<(String, Action)> = Vec::new();
    out.retain(|one| {
        let new = !kept.iter().any(|k| k.1 == one.1);
        if new {
            kept.push(one.clone());
        }
        new
    });
    out.truncate(MOST);
    out
}

/// An address as a button says it: a long one by its host, so that the end of a path is what
/// is left out and never the domain. A very long host keeps its end.
fn shown(url: &str) -> String {
    const MOST_CHARS: usize = 48;
    if url.chars().count() <= MOST_CHARS {
        return url.to_owned();
    }
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or(rest);
    // What stands before an `@` only looks like the site.
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let count = host.chars().count();
    if count > MOST_CHARS {
        let end: String = host.chars().skip(count - MOST_CHARS).collect();
        format!("\u{2026}{end}/\u{2026}")
    } else {
        format!("{host}/\u{2026}")
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn a_long_address_keeps_its_domain() {
        assert_eq!(shown("https://example.com/a"), "https://example.com/a");
        let long = format!("https://zalo.me@evil.example.net/{}", "a".repeat(80));
        assert_eq!(shown(&long), "evil.example.net/\u{2026}");
        let host = format!("https://{}.evil.net/x", "zalo.me.".repeat(12));
        assert!(shown(&host).ends_with(".evil.net/\u{2026}"));
    }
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
            if Button::secondary(label).show(ui).clicked() {
                run(ui.ctx(), action);
                left |= !matches!(action, Action::Copy(_));
            }
        }
    });
    left
}
