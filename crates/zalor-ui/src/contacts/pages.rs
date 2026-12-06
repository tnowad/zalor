//! The pages of the contacts screen other than the friends list.

use chrono::Datelike;
use egui::{RichText, ScrollArea, Ui};
use zalor_model::text::{fold_vietnamese, matches_search};
use zalor_model::{Conversation, ConversationKind, Date, Lookup, PersonCard, Relation, State};

use super::{Button, ContactsAction, Row, RowEvent, card, empty, page, section_title};
use crate::{avatar, chat_list, icons, theme};

/// How the groups page sorts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupSort {
    /// Newest activity first (the chat list's order).
    #[default]
    Activity,
    /// A to Z, accents folded.
    Name,
    /// Most members first.
    Members,
}

impl GroupSort {
    const ALL: [Self; 3] = [Self::Activity, Self::Name, Self::Members];

    fn label(self) -> &'static str {
        match self {
            Self::Activity => "Recent activity",
            Self::Name => "Name (A-Z)",
            Self::Members => "Most members",
        }
    }
}

/// The groups of the account matching `search`, in `sort` order.
pub fn group_list<'a>(state: &'a State, search: &str, sort: GroupSort) -> Vec<&'a Conversation> {
    let mut list: Vec<&Conversation> = state
        .conversations()
        .filter(|c| c.is_group())
        .filter(|c| search.trim().is_empty() || matches_search(&c.name, search))
        .collect();
    let members = |c: &Conversation| match c.kind {
        ConversationKind::Group { member_count } => member_count,
        ConversationKind::Direct { .. } => 0,
    };
    match sort {
        GroupSort::Activity => list.sort_by_key(|c| std::cmp::Reverse(c.last_activity)),
        GroupSort::Name => list.sort_by(|a, b| {
            fold_vietnamese(&a.name)
                .to_lowercase()
                .cmp(&fold_vietnamese(&b.name).to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        }),
        GroupSort::Members => {
            list.sort_by(|a, b| {
                members(b)
                    .cmp(&members(a))
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
    }
    list
}

fn members_text(n: u32) -> String {
    if n == 1 {
        "1 member".to_owned()
    } else {
        format!("{n} members")
    }
}

pub(super) fn groups(
    ui: &mut Ui,
    state: &State,
    search: &mut String,
    sort: &mut GroupSort,
    actions: &mut Vec<ContactsAction>,
) {
    page(ui, icons::USERS_THREE, "Groups and communities", |ui, p| {
        let list = group_list(state, search, *sort);
        ui.label(
            RichText::new(format!("Groups ({})", list.len()))
                .font(theme::semibold(14.0))
                .color(p.text),
        );
        ui.add_space(12.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 180.0).max(120.0));
                    chat_list::search_field(ui, "zalor-groups-search", search);
                });
                egui::ComboBox::from_id_salt("zalor-groups-sort")
                    .selected_text(sort.label())
                    .show_ui(ui, |ui| {
                        for option in GroupSort::ALL {
                            ui.selectable_value(sort, option, option.label());
                        }
                    });
            });
            ui.add_space(8.0);
            if list.is_empty() {
                empty(
                    ui,
                    if search.is_empty() {
                        "You are not in any group yet"
                    } else {
                        "No matches"
                    },
                );
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for c in list {
                    let ConversationKind::Group { member_count } = c.kind else {
                        continue;
                    };
                    let event = Row {
                        id: c.id.as_str(),
                        name: &c.name,
                        avatar_url: c.avatar_url.as_deref(),
                        subtitle: Some(members_text(member_count)),
                        buttons: &[],
                    }
                    .show_with(ui, |ui, center| {
                        avatar::Avatar::conversation(c).paint(ui, state, center, 48.0);
                    });
                    if event == RowEvent::Row {
                        actions.push(ContactsAction::Open(c.id.clone()));
                    }
                }
            });
        });
    });
}

pub(super) fn requests(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    page(ui, icons::USER_PLUS, "Friend requests", |ui, _| {
        let contacts = state.contacts();
        card(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                section_title(
                    ui,
                    &format!("Requests received ({})", contacts.received().len()),
                );
                if contacts.received().is_empty() {
                    empty(ui, "Your incoming request list is empty");
                }
                for r in contacts.received() {
                    let busy = contacts.is_busy(&r.user);
                    let event = Row {
                        id: r.user.as_str(),
                        name: &r.name,
                        avatar_url: r.avatar_url.as_deref(),
                        subtitle: Some(if r.message.is_empty() {
                            "Wants to be friend".to_owned()
                        } else {
                            r.message.clone()
                        }),
                        buttons: &[
                            Button::new("Decline", false).enabled(!busy),
                            Button::new("Accept", true).enabled(!busy),
                        ],
                    }
                    .show(ui, state);
                    match event {
                        RowEvent::Button(0) => {
                            actions.push(ContactsAction::Decline(r.user.clone()));
                        }
                        RowEvent::Button(1) => {
                            actions.push(ContactsAction::Accept(r.user.clone()));
                        }
                        RowEvent::Row => actions.push(ContactsAction::Profile(r.user.clone())),
                        _ => {}
                    }
                }
                ui.add_space(16.0);
                section_title(ui, &format!("Requests sent ({})", contacts.sent().len()));
                if contacts.sent().is_empty() {
                    empty(ui, "You have not sent any friend request");
                }
                for r in contacts.sent() {
                    let busy = contacts.is_busy(&r.user);
                    let event = Row {
                        id: r.user.as_str(),
                        name: &r.name,
                        avatar_url: r.avatar_url.as_deref(),
                        subtitle: Some(if r.message.is_empty() {
                            "Invitation has been sent to this person".to_owned()
                        } else {
                            r.message.clone()
                        }),
                        buttons: &[Button::new("Cancel request", false).enabled(!busy)],
                    }
                    .show(ui, state);
                    match event {
                        RowEvent::Button(_) => actions.push(ContactsAction::Undo(r.user.clone())),
                        RowEvent::Row => actions.push(ContactsAction::Profile(r.user.clone())),
                        RowEvent::None => {}
                    }
                }
            });
        });
    });
}

/// Today's date on this computer.
pub fn today() -> Date {
    let d = chrono::Local::now().date_naive();
    Date::new(
        d.year(),
        u8::try_from(d.month()).unwrap_or(1),
        u8::try_from(d.day()).unwrap_or(1),
    )
}

/// How far ahead the birthdays page looks.
pub const BIRTHDAY_DAYS: u32 = 30;

fn when(days: u32) -> String {
    match days {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        n => format!("In {n} days"),
    }
}

pub(super) fn birthdays(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    page(ui, icons::BELL, "Birthdays", |ui, _| {
        let today = today();
        let list = state.contacts().upcoming_birthdays(today, BIRTHDAY_DAYS);
        card(ui, |ui| {
            if list.is_empty() {
                empty(ui, "No friend has a birthday in the next 30 days");
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let mut section = None;
                for e in list {
                    let heading = if e.days == 0 { "Today" } else { "Coming up" };
                    if section != Some(heading) {
                        section_title(ui, heading);
                        section = Some(heading);
                    }
                    let name = state.display_name(e.user).to_owned();
                    let avatar_url = state.profile(e.user).and_then(|p| p.avatar_url.clone());
                    let mut line = format!("{} - {}", when(e.days), e.birthday.text());
                    if let Some(age) = e.birthday.turning(today) {
                        line = format!("{line} - turns {age}");
                    }
                    let event = Row {
                        id: e.user.as_str(),
                        name: &name,
                        avatar_url: avatar_url.as_deref(),
                        subtitle: Some(line),
                        buttons: &[Button::new("Message", e.days == 0)],
                    }
                    .show(ui, state);
                    if event != RowEvent::None {
                        actions.push(ContactsAction::Message {
                            user: e.user.clone(),
                            name,
                            avatar: avatar_url,
                        });
                    }
                }
            });
        });
    });
}

pub(super) fn blocked(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    page(ui, icons::PHONE_X, "Blocked", |ui, p| {
        let contacts = state.contacts();
        ui.label(
            RichText::new(format!("Blocked ({})", contacts.blocked().len()))
                .font(theme::semibold(14.0))
                .color(p.text),
        );
        ui.add_space(12.0);
        card(ui, |ui| {
            if contacts.blocked().is_empty() {
                empty(
                    ui,
                    if contacts.blocked_loaded() {
                        "You have not blocked anyone"
                    } else {
                        "Loading..."
                    },
                );
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for b in contacts.blocked() {
                    let busy = contacts.is_busy(&b.user);
                    let event = Row {
                        id: b.user.as_str(),
                        name: &b.name,
                        avatar_url: b.avatar_url.as_deref(),
                        subtitle: Some("Cannot message or call you".to_owned()),
                        buttons: &[Button::new("Unblock", false).enabled(!busy)],
                    }
                    .show(ui, state);
                    match event {
                        RowEvent::Button(_) => {
                            actions.push(ContactsAction::Unblock(b.user.clone()));
                        }
                        RowEvent::Row => actions.push(ContactsAction::Profile(b.user.clone())),
                        RowEvent::None => {}
                    }
                }
            });
        });
    });
}

/// The greeting a request carries unless the user writes one (the official client's default).
pub fn default_greeting(state: &State) -> String {
    let name = state.account().map_or("", |a| a.display_name.as_str());
    format!("Xin chào, mình là {name}. Kết bạn với mình nhé!")
}

pub(super) fn find(
    ui: &mut Ui,
    state: &State,
    phone: &mut String,
    greeting: &mut Option<String>,
    actions: &mut Vec<ContactsAction>,
) {
    page(
        ui,
        icons::MAGNIFYING_GLASS,
        "Add friend by phone number",
        |ui, p| {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(phone)
                            .id_salt("zalor-find-phone")
                            .hint_text("Phone number")
                            .desired_width(260.0),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let searching = matches!(state.contacts().lookup(), Lookup::Searching { .. });
                    if (button(ui, "Search", true, !searching && !phone.trim().is_empty())
                        .clicked()
                        || enter)
                        && !phone.trim().is_empty()
                    {
                        *greeting = None;
                        actions.push(ContactsAction::Find(phone.trim().to_owned()));
                    }
                });
                ui.add_space(12.0);
                match state.contacts().lookup() {
                    Lookup::Idle => {
                        ui.weak("Type a phone number to find someone on Zalo.");
                    }
                    Lookup::Searching { .. } => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.weak("Searching...");
                        });
                    }
                    Lookup::NotFound { phone } => {
                        ui.label(
                            RichText::new(format!("No Zalo account uses {phone}."))
                                .color(p.text_secondary),
                        );
                    }
                    Lookup::Failed { reason, .. } => {
                        ui.label(RichText::new(reason).color(p.badge));
                    }
                    Lookup::Found(found) => {
                        let relation = state.contacts().lookup_relation();
                        result_card(ui, state, found, relation, greeting, actions);
                    }
                }
            });
        },
    );
}

pub(crate) fn button(ui: &mut Ui, label: &str, primary: bool, enabled: bool) -> egui::Response {
    let p = theme::palette(ui);
    let (fill, text) = if primary && enabled {
        (p.primary, p.on_primary)
    } else {
        (p.input_bg, if enabled { p.text } else { p.text_secondary })
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).font(theme::semibold(13.0)).color(text))
            .fill(fill)
            .corner_radius(4)
            .min_size(egui::vec2(88.0, 30.0)),
    )
}

/// The card of a found person: picture, name, what is known, and the actions.
fn result_card(
    ui: &mut Ui,
    state: &State,
    found: &PersonCard,
    relation: Relation,
    greeting: &mut Option<String>,
    actions: &mut Vec<ContactsAction>,
) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::hover());
        avatar::show(
            ui,
            state,
            rect.center(),
            64.0,
            (&found.name, found.user.as_str()),
            found.avatar_url.as_deref(),
        );
        ui.vertical(|ui| {
            ui.label(
                RichText::new(&found.name)
                    .font(theme::semibold(17.0))
                    .color(p.text),
            );
            if let Some(phone) = &found.phone {
                ui.label(RichText::new(phone).color(p.text_secondary));
            }
            if !found.status.is_empty() {
                ui.label(RichText::new(&found.status).color(p.text_secondary));
            }
        });
    });
    ui.add_space(12.0);
    let user = found.user.clone();
    let is_me = state.account().is_some_and(|a| a.user_id == user);
    let busy = state.contacts().is_busy(&user);
    ui.horizontal(|ui| {
        if !is_me && button(ui, "Message", false, true).clicked() {
            actions.push(ContactsAction::Message {
                user: user.clone(),
                name: found.name.clone(),
                avatar: found.avatar_url.clone(),
            });
        }
        if is_me {
            ui.weak("This is you.");
            return;
        }
        match relation {
            Relation::Friend => {
                ui.weak("Already friends");
            }
            Relation::RequestSent => {
                ui.weak("Request sent");
                if button(ui, "Cancel request", false, !busy).clicked() {
                    actions.push(ContactsAction::Undo(user.clone()));
                }
            }
            Relation::RequestReceived => {
                if button(ui, "Accept", true, !busy).clicked() {
                    actions.push(ContactsAction::Accept(user.clone()));
                }
            }
            Relation::Stranger => {
                if greeting.is_none() && button(ui, "Add friend", true, !busy).clicked() {
                    *greeting = Some(default_greeting(state));
                }
            }
        }
    });
    if relation == Relation::Stranger
        && let Some(text) = greeting
    {
        ui.add_space(8.0);
        ui.label(RichText::new("Greeting").color(p.text_secondary));
        ui.add(
            egui::TextEdit::multiline(text)
                .id_salt("zalor-find-greeting")
                .desired_rows(3)
                .desired_width(360.0),
        );
        let mut cancel = false;
        ui.horizontal(|ui| {
            if button(ui, "Send request", true, !busy).clicked() {
                actions.push(ContactsAction::Send {
                    user: user.clone(),
                    message: text.clone(),
                });
            }
            cancel = button(ui, "Cancel", false, true).clicked();
        });
        if cancel {
            *greeting = None;
        }
    } else if relation != Relation::Stranger {
        *greeting = None;
    }
}
