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
//! refuses ([`zalor_model::Privacy`]). One change is on its way at a time. Until the settings
//! load, and while a change waits, the controls are disabled. A failed read is not repeated
//! by itself: the page offers to try again.

use egui::{Id, RichText, Ui};
use zalor_model::{ConversationKind, Lookup, PrivacyKey, SpecialChat, State, UserId};

use crate::components::button::Button;
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::loading;
use crate::components::section::{self, card};
use crate::components::switch;
use crate::components::text_field::{FieldStyle, TextField};
use crate::dialogs::DialogAction;
use crate::i18n::t;
use crate::tokens::{size, space};
use crate::{avatar, icons, theme};

/// About what a privacy dropdown takes.
const CHOICE_WIDTH: f32 = 200.0;

/// What the page remembers between frames.
#[derive(Default)]
pub(crate) struct PrivacyView {
    /// The block list is open instead of the settings.
    pub(crate) blocked: bool,
    /// The block list's "add" search box, `None` while it is closed.
    pub(crate) adding: Option<String>,
    /// The number last looked up, so an old answer is not offered for a new search.
    pub(crate) searched: Option<String>,
    /// The "Data on this device" card ([`crate::privacy_hub`]).
    pub(crate) data: crate::privacy_hub::DataState,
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
    if !state.privacy().loaded() && !state.privacy().load_failed() {
        actions.push(DialogAction::PrivacyLoad);
    }
    if view.blocked {
        blocked(ui, state, view, actions);
        return;
    }
    crate::e2ee_setup_ui::card(ui, state);
    #[cfg(any(target_os = "android", test))]
    crate::shell::phone::screens::documents_setting(ui);
    let settings = state.privacy();
    let editable = settings.loaded() && !settings.busy();
    if let Some(error) = settings.error() {
        crate::components::note::error(ui, error);
    }
    if settings.load_failed() && Button::secondary(t("common.retry")).show(ui).clicked() {
        actions.push(DialogAction::PrivacyRetry);
    }
    card(ui, t("privacy.personal"), |ui| {
        ui.add_enabled_ui(editable, |ui| {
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
    });
    card(ui, t("privacy.msg_call_title"), |ui| {
        ui.add_enabled_ui(editable, |ui| {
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
        let row = ListRow::new(Id::NULL.with("privacy-blocked"), t("privacy.block_list"))
            .note(Some(icons::CARET_RIGHT));
        if row.show(ui).clicked() {
            view.blocked = true;
        }
    });
    find_me(ui, editable, state, actions);
}

/// "Search source" and "Allow strangers to add you as friend" (modules `Va` and `Ha`).
fn find_me(ui: &mut Ui, editable: bool, state: &State, actions: &mut Vec<DialogAction>) {
    card(ui, t("privacy.search_title"), |ui| {
        ui.add_enabled_ui(editable, |ui| {
            let phone = state
                .account()
                .and_then(|a| a.phone.as_deref())
                .unwrap_or_default();
            let phone = (!phone.is_empty()).then_some(phone);
            let label = t("privacy.search_desc");
            switch_row(
                ui,
                (PrivacyKey::AddFriendViaPhone, label, phone),
                state,
                actions,
            );
        });
    });
    card(ui, t("privacy.fr_title"), |ui| {
        ui.add_enabled_ui(editable, |ui| {
            for (key, label) in [
                (PrivacyKey::AddFriendViaQr, t("privacy.my_qr")),
                (PrivacyKey::AddFriendViaGroup, t("privacy.mutual_groups")),
                (PrivacyKey::AddFriendViaContact, t("privacy.name_card")),
                (PrivacyKey::DisplayOnRecommendFriend, t("privacy.recommend")),
            ] {
                switch_row(ui, (key, label, None), state, actions);
            }
        });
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
    switch_row(ui, (key, label, None), state, actions);
}

/// A switch; where Zalo has not said how the setting stands, a choice that says so instead of a
/// switch that would look off.
fn switch_row(
    ui: &mut Ui,
    (key, label, subtitle): (PrivacyKey, &str, Option<&str>),
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    let settings = state.privacy();
    if let Some(value) = settings.known(key) {
        let mut on = value != 0;
        if switch::setting(ui, &mut on, label, subtitle, true).changed() {
            actions.push(DialogAction::PrivacySet(key, on.into()));
        }
    } else {
        section::setting(ui, label, subtitle, CHOICE_WIDTH, |ui| {
            let options = [(1, t("privacy.on")), (0, t("privacy.off"))];
            let mut chosen = -1;
            if Dropdown::new(key.wire(), label)
                .width(CHOICE_WIDTH)
                .placeholder(unknown(settings.loaded()))
                .show(ui, &options, &mut chosen)
            {
                actions.push(DialogAction::PrivacySet(key, chosen));
            }
        });
    }
}

/// What stands in for a value that is not there: nothing before the settings are read.
fn unknown(loaded: bool) -> &'static str {
    if loaded { t("privacy.unknown") } else { "" }
}

/// A title (with an optional subtitle) and a dropdown (`si.DropDown`).
fn choice_row(
    ui: &mut Ui,
    (key, title, subtitle): (PrivacyKey, &str, Option<&str>),
    choices: &[Choice],
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    let current = state.privacy().known(key);
    section::setting(ui, title, subtitle, CHOICE_WIDTH, |ui| {
        let options: Vec<_> = choices.iter().map(|c| (c.value, t(c.label))).collect();
        let mut chosen = current.unwrap_or(-1);
        let placeholder = current.map_or_else(
            || unknown(state.privacy().loaded()),
            |value| choice_label(choices, value),
        );
        if Dropdown::new(key.wire(), title)
            .width(CHOICE_WIDTH)
            .placeholder(placeholder)
            .show(ui, &options, &mut chosen)
        {
            actions.push(DialogAction::PrivacySet(key, chosen));
        }
    });
}

/// The block list: "These people can't message you", each with Unblock
/// (`STR_PRIVACY_BLOCK_MSG_DESC`, `STR_UNBLOCK`, `STR_PRIVACY_BLOCK_MSG_EMPTY`).
fn blocked(ui: &mut Ui, state: &State, view: &mut PrivacyView, actions: &mut Vec<DialogAction>) {
    let p = theme::palette(ui);
    let contacts = state.contacts();
    if !contacts.blocked_loaded() && !contacts.blocked_failed() {
        actions.push(DialogAction::PrivacyLoadBlocked);
    }
    let back = format!("{} {}", icons::CARET_LEFT, t("privacy.back"));
    if Button::text(&back).show(ui).clicked() {
        view.blocked = false;
    }
    section::title(ui, t("privacy.block_title"));
    ui.add_space(space::S);
    add_blocked(ui, state, view, actions);
    card(ui, t("privacy.block_list"), |ui| {
        if contacts.blocked().is_empty() {
            if contacts.blocked_loaded() {
                EmptyState::new(t("privacy.block_empty")).show(ui);
                ui.add_space(space::XXL);
            } else if contacts.blocked_failed() {
                ui.label(t("privacy.block_failed"));
                if Button::secondary(t("common.retry")).show(ui).clicked() {
                    actions.push(DialogAction::PrivacyRetryBlocked);
                }
            } else {
                loading::show(ui, Some(t("privacy.loading")));
            }
            return;
        }
        ui.label(RichText::new(t("privacy.block_desc")).color(p.text_secondary));
        ui.add_space(space::M);
        for b in contacts.blocked() {
            let busy = contacts.is_busy(&b.user);
            let paint = |ui: &Ui, center| {
                avatar::Avatar::new(&b.name, b.user.as_str())
                    .url(b.avatar_url.as_deref())
                    .paint(ui, state, center, size::AVATAR);
            };
            ListRow::new(Id::NULL.with(("blocked", b.user.as_str())), &b.name)
                .avatar(&paint)
                .show_with(ui, |ui| {
                    let unblock = Button::secondary(t("privacy.unblock")).enabled(!busy);
                    if unblock.show(ui).clicked() {
                        actions.push(DialogAction::PrivacyUnblock(b.user.clone()));
                    }
                });
        }
    });
}

/// The most friends the "add to block list" search shows.
const ADD_MATCHES: usize = 6;

/// "Add to block list" (Modal `ADD_BLOCK_LIST`): friends by name, or anyone by phone number.
pub(crate) fn add_blocked(
    ui: &mut Ui,
    state: &State,
    view: &mut PrivacyView,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    let Some(query) = view.adding.as_mut() else {
        if Button::secondary(t("privacy.block_add")).show(ui).clicked() {
            view.adding = Some(String::new());
            view.searched = None;
        }
        ui.add_space(space::S);
        return;
    };
    let mut close = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = IconButton::new(icons::X, t("common.close"))
                .show(ui)
                .clicked();
            TextField::new("privacy-block-add", query)
                .hint(t("privacy.block_add_hint"))
                .style(FieldStyle::Filled)
                .kind(crate::keyboard::Kind::Search)
                .show(ui);
        });
    });
    let typed = query.trim().to_owned();
    let contacts = state.contacts();
    let row = |ui: &mut Ui, actions: &mut Vec<DialogAction>, user: &UserId, name: &str| {
        let id = Id::NULL.with(("block-match", user.as_str()));
        ListRow::new(id, name).show_with(ui, |ui| {
            if contacts.is_blocked(user) {
                ui.label(RichText::new(t("privacy.block_already")).color(p.text_secondary));
            } else if Button::danger(t("privacy.block"))
                .enabled(!contacts.is_busy(user))
                .show(ui)
                .clicked()
            {
                actions.push(DialogAction::PrivacyBlock(user.clone()));
            }
        });
    };
    if !typed.is_empty() {
        let needle = typed.to_lowercase();
        let listed = state.conversations().filter(|c| !state.is_hidden(&c.id));
        let friends = listed.filter_map(|c| match &c.kind {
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
        if Button::secondary(t("privacy.block_find_phone"))
            .show(ui)
            .clicked()
        {
            view.searched = Some(typed.clone());
            actions.push(DialogAction::PrivacyFind(typed.clone()));
        }
        if view.searched.as_deref() == Some(typed.as_str()) {
            match contacts.lookup() {
                Lookup::Found(card) => row(ui, actions, &card.user, &card.name),
                Lookup::Searching { .. } => {
                    loading::show(ui, Some(t("privacy.loading")));
                }
                Lookup::NotFound { .. } => {
                    ui.label(RichText::new(t("privacy.block_none")).color(p.text_secondary));
                }
                Lookup::Failed { reason, .. } => {
                    crate::components::note::error(ui, reason);
                }
                Lookup::Idle => {}
            }
        }
    }
    if close {
        view.adding = None;
    }
    ui.add_space(space::S);
}
