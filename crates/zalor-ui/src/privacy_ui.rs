//! Settings, Privacy, as in the Zalo PC client (`compact-app-pc` module `Xa` and its parts):
//!
//! 1. "Personal info" (`STR_PERSONAL_INFO_2`): show birthday (a dropdown), show online status.
//! 2. "Messages and calls" (`STR_PRIVACY_MSG_CALL_TITLE`): show "Seen" status, allow messaging,
//!    allow calling (dropdowns with a subtitle).
//! 3. "Block messages" (`STR_PRIVACY_BLOCK_MSG_TITLE`): a row that opens the block list.
//! 4. "Search source" (`STR_PRIVACY_SEARCH_SOURCE_TITLE`): find me by phone number.
//! 5. "Allow strangers to add you as friend" (`STR_PRIVACY_ALLOW_FR_REQ_TITLE`): four check
//!    boxes: my QR code, mutual groups, Zalo name card, "People you may know".
//!
//! A control shows its new value at once and sends it; the model rolls back when the server
//! refuses ([`zalor_model::Privacy`]). Until the settings load, the controls are disabled.

use egui::{Align, Layout, RichText, Sense, Ui, vec2};
use zalor_model::{ConversationKind, Lookup, PrivacyKey, SpecialChat, State, UserId};

use crate::dialogs::{DialogAction, card};
use crate::i18n::t;
use crate::settings_ui::dropdown;
use crate::{avatar, icons, theme};

/// What the page remembers between frames.
#[derive(Default)]
pub(crate) struct PrivacyView {
    /// The block list is open instead of the settings.
    pub(crate) blocked: bool,
    /// The block list's "add" search box, `None` while it is closed.
    adding: Option<String>,
    /// The number last looked up, so an old answer is not offered for a new search.
    searched: Option<String>,
}

/// One choice of a dropdown.
pub(crate) struct Choice {
    pub value: i64,
    pub label: &'static str,
}

/// The birthday dropdown (`STR_DO_NOT_SHOW`, `STR_SHOW_ALL_DATE`, `STR_SHOW_ONLY_DATE_MONTH`).
pub(crate) const BIRTHDAY: [Choice; 3] = [
    Choice {
        value: 0,
        label: "privacy.birthday_none",
    },
    Choice {
        value: 1,
        label: "privacy.birthday_full",
    },
    Choice {
        value: 2,
        label: "privacy.birthday_day_month",
    },
];

/// Who may message: everyone (1), friends (2).
pub(crate) const ALLOW_MESSAGE: [Choice; 2] = [
    Choice {
        value: 1,
        label: "privacy.everyone",
    },
    Choice {
        value: 2,
        label: "privacy.friends",
    },
];

/// Who may call: friends (2), friends and strangers contacted (4), everyone (3), in the PC's order.
pub(crate) const ALLOW_CALL: [Choice; 3] = [
    Choice {
        value: 2,
        label: "privacy.friends",
    },
    Choice {
        value: 4,
        label: "privacy.friends_and_contacted",
    },
    Choice {
        value: 3,
        label: "privacy.everyone",
    },
];

/// The label of `value` among `choices`; the first choice's for an unknown value.
pub(crate) fn choice_label(choices: &[Choice], value: i64) -> &'static str {
    let choice = choices
        .iter()
        .find(|c| c.value == value)
        .unwrap_or(&choices[0]);
    t(choice.label)
}

pub(crate) fn privacy(
    ui: &mut Ui,
    state: &State,
    view: &mut PrivacyView,
    actions: &mut Vec<DialogAction>,
) {
    // The app asks once; this repeats until the answer is in.
    if !state.privacy().loaded() {
        actions.push(DialogAction::PrivacyLoad);
    }
    if view.blocked {
        blocked(ui, state, view, actions);
        return;
    }
    let settings = state.privacy();
    ui.add_enabled_ui(settings.loaded(), |ui| {
        card(ui, t("privacy.personal"), |ui| {
            choice_row(
                ui,
                (PrivacyKey::ViewBirthday, t("privacy.show_birthday"), None),
                &BIRTHDAY,
                state,
                actions,
            );
            toggle_row(
                ui,
                PrivacyKey::ShowOnlineStatus,
                t("privacy.show_status"),
                state,
                actions,
            );
        });
        card(ui, t("privacy.msg_call_title"), |ui| {
            toggle_row(
                ui,
                PrivacyKey::DisplaySeenStatus,
                t("privacy.show_seen"),
                state,
                actions,
            );
            choice_row(
                ui,
                (
                    PrivacyKey::ReceiveMessage,
                    t("privacy.allow_msg"),
                    Some(t("privacy.allow_msg_desc")),
                ),
                &ALLOW_MESSAGE,
                state,
                actions,
            );
            choice_row(
                ui,
                (
                    PrivacyKey::AcceptStrangerCall,
                    t("privacy.allow_call"),
                    Some(t("privacy.allow_call_desc")),
                ),
                &ALLOW_CALL,
                state,
                actions,
            );
        });
    });
    card(ui, t("privacy.block_title"), |ui| {
        if next_page_row(ui, t("privacy.block_list")) {
            view.blocked = true;
        }
    });
    ui.add_enabled_ui(settings.loaded(), |ui| find_me(ui, state, actions));
    if let Some(error) = settings.error() {
        ui.colored_label(theme::palette(ui).error, error);
    }
}

/// "Search source" and "Allow strangers to add you as friend" (modules `Va` and `Ha`).
fn find_me(ui: &mut Ui, state: &State, actions: &mut Vec<DialogAction>) {
    let settings = state.privacy();
    card(ui, t("privacy.search_title"), |ui| {
        let phone = state
            .account()
            .and_then(|a| a.phone.as_deref())
            .unwrap_or_default();
        let mut on = settings.flag(PrivacyKey::AddFriendViaPhone);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(t("privacy.search_desc"));
                if !phone.is_empty() {
                    ui.label(RichText::new(phone).font(theme::semibold(14.0)));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.checkbox(&mut on, "").changed() {
                    actions.push(DialogAction::PrivacySet(
                        PrivacyKey::AddFriendViaPhone,
                        on.into(),
                    ));
                }
            });
        });
    });
    card(ui, t("privacy.fr_title"), |ui| {
        for (key, label) in [
            (PrivacyKey::AddFriendViaQr, t("privacy.my_qr")),
            (PrivacyKey::AddFriendViaGroup, t("privacy.mutual_groups")),
            (PrivacyKey::AddFriendViaContact, t("privacy.name_card")),
            (PrivacyKey::DisplayOnRecommendFriend, t("privacy.recommend")),
        ] {
            let mut on = settings.flag(key);
            if ui.checkbox(&mut on, label).changed() {
                actions.push(DialogAction::PrivacySet(key, on.into()));
            }
        }
    });
}

/// A label and a switch on one row (`si.Toggle`).
fn toggle_row(
    ui: &mut Ui,
    key: PrivacyKey,
    label: &str,
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    let mut on = state.privacy().flag(key);
    if ui.checkbox(&mut on, label).changed() {
        actions.push(DialogAction::PrivacySet(key, on.into()));
    }
}

/// A title (with an optional subtitle) and a dropdown (`si.DropDown`).
fn choice_row(
    ui: &mut Ui,
    (key, title, subtitle): (PrivacyKey, &str, Option<&str>),
    choices: &[Choice],
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    let current = state.privacy().get(key);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(title);
            if let Some(subtitle) = subtitle {
                ui.label(RichText::new(subtitle).size(12.0).color(p.text_secondary));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            dropdown(ui, key.wire(), choice_label(choices, current), |ui| {
                for choice in choices {
                    if ui
                        .selectable_label(choice.value == current, t(choice.label))
                        .clicked()
                    {
                        actions.push(DialogAction::PrivacySet(key, choice.value));
                    }
                }
            });
        });
    });
}

/// A row that opens another page (`si.NextPage`); true when clicked.
fn next_page_row(ui: &mut Ui, label: &str) -> bool {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        theme::regular(14.0),
        p.text,
    );
    ui.painter().text(
        rect.right_center(),
        egui::Align2::RIGHT_CENTER,
        icons::CARET_RIGHT,
        egui::FontId::proportional(14.0),
        p.text_secondary,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The block list: "These people can't message you", each with Unblock
/// (`STR_PRIVACY_BLOCK_MSG_DESC`, `STR_UNBLOCK`, `STR_PRIVACY_BLOCK_MSG_EMPTY`).
fn blocked(ui: &mut Ui, state: &State, view: &mut PrivacyView, actions: &mut Vec<DialogAction>) {
    let p = theme::palette(ui);
    let contacts = state.contacts();
    if !contacts.blocked_loaded() {
        actions.push(DialogAction::PrivacyLoadBlocked);
    }
    ui.horizontal(|ui| {
        if ui
            .button(format!("{} {}", icons::CARET_LEFT, t("privacy.back")))
            .clicked()
        {
            view.blocked = false;
        }
        ui.label(
            RichText::new(t("privacy.block_title"))
                .font(theme::semibold(15.0))
                .color(p.text),
        );
    });
    ui.add_space(6.0);
    add_blocked(ui, state, view, actions);
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if contacts.blocked().is_empty() {
                let text = if contacts.blocked_loaded() {
                    t("privacy.block_empty")
                } else {
                    t("privacy.loading")
                };
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(RichText::new(text).color(p.text_secondary));
                    ui.add_space(24.0);
                });
                return;
            }
            ui.label(RichText::new(t("privacy.block_desc")).color(p.text_secondary));
            ui.add_space(8.0);
            for b in contacts.blocked() {
                let busy = contacts.is_busy(&b.user);
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
                avatar::Avatar::new(&b.name, b.user.as_str())
                    .url(b.avatar_url.as_deref())
                    .paint(ui, state, rect.left_center() + vec2(20.0, 0.0), 40.0);
                ui.painter().text(
                    rect.left_center() + vec2(52.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    &b.name,
                    theme::regular(14.0),
                    p.text,
                );
                let button = egui::Rect::from_center_size(
                    rect.right_center() - vec2(40.0, 0.0),
                    vec2(80.0, 32.0),
                );
                if ui
                    .put(button, egui::Button::new(t("privacy.unblock")))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    && !busy
                {
                    actions.push(DialogAction::PrivacyUnblock(b.user.clone()));
                }
            }
        });
}

/// The most friends the "add to block list" search shows.
const ADD_MATCHES: usize = 6;

/// "Add to block list" (Modal `ADD_BLOCK_LIST`): friends by name, or anyone by phone number.
fn add_blocked(
    ui: &mut Ui,
    state: &State,
    view: &mut PrivacyView,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    let Some(query) = view.adding.as_mut() else {
        if ui.button(t("privacy.block_add")).clicked() {
            view.adding = Some(String::new());
            view.searched = None;
        }
        ui.add_space(6.0);
        return;
    };
    let mut close = false;
    ui.horizontal(|ui| {
        let field = ui.add(
            egui::TextEdit::singleline(query)
                .hint_text(t("privacy.block_add_hint"))
                .desired_width(ui.available_width() - 40.0),
        );
        crate::keyboard::set(&field, crate::keyboard::Kind::Search);
        close = ui.button(icons::X).clicked();
    });
    let typed = query.trim().to_owned();
    let contacts = state.contacts();
    let row = |ui: &mut Ui, actions: &mut Vec<DialogAction>, user: &UserId, name: &str| {
        ui.horizontal(|ui| {
            ui.label(name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if contacts.is_blocked(user) {
                    ui.label(RichText::new(t("privacy.block_already")).color(p.text_secondary));
                } else if ui
                    .add_enabled(
                        !contacts.is_busy(user),
                        egui::Button::new(t("privacy.block")),
                    )
                    .clicked()
                {
                    actions.push(DialogAction::PrivacyBlock(user.clone()));
                }
            });
        });
    };
    if !typed.is_empty() {
        let needle = typed.to_lowercase();
        let friends = state.conversations().filter_map(|c| match &c.kind {
            ConversationKind::Direct { peer }
                if !c.stranger
                    && c.special == SpecialChat::None
                    && c.name.to_lowercase().contains(&needle) =>
            {
                Some((peer, c.name.as_str()))
            }
            _ => None,
        });
        for (user, name) in friends.take(ADD_MATCHES) {
            row(ui, actions, user, name);
        }
    }
    let digits = typed.chars().filter(char::is_ascii_digit).count();
    let is_phone = digits >= 8
        && typed
            .chars()
            .all(|c| c.is_ascii_digit() || " +-.()".contains(c));
    if is_phone {
        if ui.button(t("privacy.block_find_phone")).clicked() {
            view.searched = Some(typed.clone());
            actions.push(DialogAction::PrivacyFind(typed.clone()));
        }
        if view.searched.as_deref() == Some(typed.as_str()) {
            match contacts.lookup() {
                Lookup::Found(card) => row(ui, actions, &card.user, &card.name),
                Lookup::Searching { .. } => {
                    ui.label(RichText::new(t("privacy.loading")).color(p.text_secondary));
                }
                Lookup::NotFound { .. } => {
                    ui.label(RichText::new(t("privacy.block_none")).color(p.text_secondary));
                }
                Lookup::Failed { reason, .. } => {
                    ui.colored_label(p.error, reason);
                }
                Lookup::Idle => {}
            }
        }
    }
    if close {
        view.adding = None;
    }
    ui.add_space(6.0);
}
