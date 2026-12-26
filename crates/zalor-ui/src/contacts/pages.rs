//! The pages of the contacts screen other than the friends list.

mod incoming;
use crate::components::button::{Button, ButtonKind};
use crate::components::scroll::finger_scroll;
use chrono::Datelike;
use egui::{Id, Pos2, RichText, ScrollArea, Ui};
pub(super) use incoming::{invitations, request_error_text, requests};
use zalor_model::text::{fold_vietnamese, matches_search};
use zalor_model::{
    Conversation, ConversationKind, Date, FriendRequest, Lookup, PersonCard, Relation,
    RequestSource, State, UserId,
};

use super::{ContactsAction, more_menu, page};
use crate::components::checkbox::Checkbox;
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::text_area::TextArea;
use crate::components::text_field::TextField;
use crate::components::{loading, section};
use crate::i18n::{t, tf};
use crate::keyboard::Kind;
use crate::tokens::{size, space, text};
use crate::{avatar, icons, theme};

/// How the groups page sorts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupSort {
    /// Newest activity first (the chat list's order).
    #[default]
    Activity,
    /// A to Z, accents folded.
    Name,
    /// Z to A.
    NameDesc,
    /// Most members first.
    Members,
}

impl GroupSort {
    const ALL: [Self; 4] = [Self::Activity, Self::Name, Self::NameDesc, Self::Members];

    fn label(self) -> &'static str {
        match self {
            Self::Activity => t("contacts.sort_activity"),
            Self::Name => t("contacts.sort_name"),
            Self::NameDesc => t("contacts.sort_name_za"),
            Self::Members => t("contacts.sort_members"),
        }
    }
}

/// The groups of the account matching `search`, in `sort` order.
pub fn group_list<'a>(state: &'a State, search: &str, sort: GroupSort) -> Vec<&'a Conversation> {
    let mut list: Vec<&Conversation> = state
        .conversations()
        .filter(|c| c.is_group() && !state.is_hidden(&c.id))
        .filter(|c| search.trim().is_empty() || matches_search(&c.name, search))
        .collect();
    let members = |c: &Conversation| match c.kind {
        ConversationKind::Group { member_count } => member_count,
        ConversationKind::Direct { .. } => 0,
    };
    match sort {
        GroupSort::Activity => list.sort_by_key(|c| std::cmp::Reverse(c.last_activity)),
        GroupSort::Name | GroupSort::NameDesc => {
            list.sort_by(|a, b| {
                fold_vietnamese(&a.name)
                    .to_lowercase()
                    .cmp(&fold_vietnamese(&b.name).to_lowercase())
                    .then_with(|| a.name.cmp(&b.name))
            });
            if sort == GroupSort::NameDesc {
                list.reverse();
            }
        }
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
        t("contacts.one_member").to_owned()
    } else {
        tf("conv.members", &[("n", &n.to_string())])
    }
}

pub(super) fn groups(
    ui: &mut Ui,
    state: &State,
    search: &mut String,
    sort: &mut GroupSort,
    owned_only: &mut bool,
    actions: &mut Vec<ContactsAction>,
) {
    let title = t("contacts.groups_list");
    page(ui, icons::USERS_THREE, title, |ui, p| {
        let mut list = group_list(state, search, *sort);
        if *owned_only {
            list.retain(|c| state.contacts().owns_group(&c.id));
        }
        ui.label(
            RichText::new(tf(
                "contacts.groups_n",
                &[("count", &list.len().to_string())],
            ))
            .font(theme::semibold(text::BODY))
            .color(p.text),
        );
        ui.add_space(space::PAGE);
        section::page_card(ui, |ui| {
            let search_box = |ui: &mut Ui, search: &mut String| {
                TextField::search("zalor-groups-search", search)
                    .hint(t("chats.search"))
                    .show(ui);
            };
            let dropdown = |ui: &mut Ui, sort: &mut GroupSort| {
                let sorts = GroupSort::ALL.map(|s| (s, s.label()));
                Dropdown::new("zalor-groups-sort", sorts[0].1)
                    .width(180.0)
                    .show(ui, &sorts, sort);
            };
            // Beside the search field where there is room for both, else under it.
            if ui.available_width() < 400.0 {
                search_box(ui, search);
                dropdown(ui, sort);
            } else {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width() - 188.0);
                        search_box(ui, search);
                    });
                    dropdown(ui, sort);
                });
            }
            let owned = Id::unique("contacts-owned-groups");
            if Checkbox::new(owned, *owned_only, t("contacts.owned_groups"))
                .show(ui)
                .clicked()
            {
                *owned_only = !*owned_only;
            }
            ui.add_space(space::M);
            if list.is_empty() {
                EmptyState::new(if search.is_empty() && !*owned_only {
                    t("contacts.no_groups")
                } else {
                    t("common.no_matches")
                })
                .show(ui);
                return;
            }
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for c in list {
                    let ConversationKind::Group { member_count } = c.kind else {
                        continue;
                    };
                    let paint = |ui: &Ui, center: Pos2| {
                        avatar::Avatar::conversation(c).paint(ui, state, center, size::AVATAR);
                    };
                    let members = members_text(member_count);
                    let row = ListRow::new(Id::unique(("contacts-group", c.id.as_str())), &c.name)
                        .subtitle(&members)
                        .avatar(&paint);
                    if row.show(ui).clicked() {
                        actions.push(ContactsAction::Open(c.id.clone()));
                    }
                }
            });
            finger_scroll(ui, &scrolled);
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
/// How far back the birthdays page still lists one.
const RECENT_BIRTHDAY_DAYS: u32 = 7;

fn when(days: u32) -> String {
    match days {
        0 => t("time.today").to_owned(),
        1 => t("contacts.tomorrow").to_owned(),
        n => tf("contacts.in_days", &[("n", &n.to_string())]),
    }
}

/// A birthday row: "Message" (also a click on the row), and "Send wishes" on the day and
/// after it.
#[allow(clippy::too_many_arguments)] // two callers, one row
fn birthday_row(
    ui: &mut Ui,
    state: &State,
    user: &UserId,
    name: String,
    avatar: Option<String>,
    line: &str,
    may_wish: bool,
    actions: &mut Vec<ContactsAction>,
) {
    let paint = person_avatar(state, &name, user, avatar.as_deref());
    let mut wish = false;
    let mut message = false;
    let response = ListRow::new(row_id("birthday", user), &name)
        .subtitle(line)
        .avatar(&paint)
        .stack_trailing()
        .show_with(ui, |ui| {
            if may_wish {
                wish = action(ui, t("contacts.wish"), true, true);
            }
            message = action(ui, t("contacts.message"), false, true);
        });
    drop(paint);
    let user = user.clone();
    if wish {
        actions.push(ContactsAction::Wish { user, name, avatar });
    } else if message || response.clicked() {
        actions.push(ContactsAction::Message { user, name, avatar });
    }
}

/// The "remind before" choice and the switch to the whole year.
fn birthday_options(ui: &mut Ui, state: &State, all: &mut bool, actions: &mut Vec<ContactsAction>) {
    let choices: Vec<(u8, String)> = [0u8, 1, 3, 7]
        .into_iter()
        .map(|n| {
            let label = if n == 0 {
                t("contacts.remind_on_day").to_owned()
            } else {
                tf("contacts.remind_before", &[("n", &n.to_string())])
            };
            (n, label)
        })
        .collect();
    let mut days = state.organizer().birthday_days_before;
    ui.horizontal_wrapped(|ui| {
        if Dropdown::new("zalor-birthday-remind", t("contacts.remind"))
            .show(ui, &choices, &mut days)
        {
            actions.push(ContactsAction::RemindBefore(days));
        }
        let label = if *all {
            t("contacts.birthdays_soon")
        } else {
            t("contacts.birthdays_year")
        };
        if Button::secondary(label).show(ui).clicked() {
            *all = !*all;
        }
    });
}

/// Every known birthday, month by month.
fn birthday_year(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let mut list = state.contacts().upcoming_birthdays(today(), 366);
    list.sort_by_key(|e| (e.birthday.month, e.birthday.day));
    let mut month = 0;
    for e in list {
        if state.is_hidden(&zalor_model::direct_conv_id(e.user)) {
            continue;
        }
        if month != e.birthday.month {
            month = e.birthday.month;
            section::title(ui, crate::group_admin::storage::month_name(month.into()));
        }
        let name = state.display_name(e.user).to_owned();
        let avatar_url = state.profile(e.user).and_then(|p| p.avatar_url.clone());
        let line = e.birthday.text();
        birthday_row(ui, state, e.user, name, avatar_url, &line, false, actions);
    }
}

pub(super) fn birthdays(
    ui: &mut Ui,
    state: &State,
    all: &mut bool,
    actions: &mut Vec<ContactsAction>,
) {
    let title = t("contacts.birthdays");
    page(ui, icons::BELL, title, |ui, _| {
        let today = today();
        let list = state.contacts().upcoming_birthdays(today, BIRTHDAY_DAYS);
        let recent = state
            .contacts()
            .recent_birthdays(today, RECENT_BIRTHDAY_DAYS);
        section::page_card(ui, |ui| {
            birthday_options(ui, state, all, actions);
            if *all {
                let scrolled = ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| birthday_year(ui, state, actions));
                finger_scroll(ui, &scrolled);
                return;
            }
            if list.is_empty() && recent.is_empty() {
                EmptyState::new(&tf(
                    "contacts.no_birthdays",
                    &[("n", &BIRTHDAY_DAYS.to_string())],
                ))
                .show(ui);
                return;
            }
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let mut heading_shown = None;
                for e in list {
                    let heading = if e.days == 0 {
                        t("time.today")
                    } else {
                        t("contacts.coming_up")
                    };
                    if heading_shown != Some(heading) {
                        section::title(ui, heading);
                        heading_shown = Some(heading);
                    }
                    let name = state.display_name(e.user).to_owned();
                    let avatar_url = state.profile(e.user).and_then(|p| p.avatar_url.clone());
                    let mut line = format!("{} - {}", when(e.days), e.birthday.text());
                    if let Some(age) = e.birthday.turning(today) {
                        line = format!(
                            "{line} - {}",
                            tf("contacts.turns", &[("age", &age.to_string())])
                        );
                    }
                    let wish = e.days == 0;
                    birthday_row(ui, state, e.user, name, avatar_url, &line, wish, actions);
                }
                if !recent.is_empty() {
                    section::title(ui, t("contacts.recent_birthdays"));
                }
                for e in &recent {
                    let name = state.display_name(e.user).to_owned();
                    let avatar_url = state.profile(e.user).and_then(|p| p.avatar_url.clone());
                    let line = e.birthday.text();
                    birthday_row(ui, state, e.user, name, avatar_url, &line, true, actions);
                }
            });
            finger_scroll(ui, &scrolled);
        });
    });
}

/// The Official Accounts with a chat, by name; hidden chats stay out.
fn official_chats(state: &State) -> Vec<&zalor_model::Conversation> {
    let mut list: Vec<_> = state
        .conversations()
        .filter(|c| matches!(c.special, zalor_model::SpecialChat::Official { .. }))
        .filter(|c| !state.is_hidden(&c.id))
        .collect();
    list.sort_by_cached_key(|c| zalor_model::text::sort_key(&c.name));
    list
}

pub(super) fn official(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.official");
    page(ui, icons::CHECK, title, |ui, _| {
        let list = official_chats(state);
        section::page_card(ui, |ui| {
            if list.is_empty() {
                EmptyState::new(t("contacts.no_official")).show(ui);
                return;
            }
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for c in list {
                    let paint = |ui: &Ui, center: Pos2| {
                        avatar::show(
                            ui,
                            state,
                            center,
                            size::AVATAR,
                            (&c.name, c.id.as_str()),
                            c.avatar_url.as_deref(),
                        );
                    };
                    let mut message = false;
                    let response =
                        ListRow::new(Id::unique(("contacts-official", c.id.as_str())), &c.name)
                            .avatar(&paint)
                            .stack_trailing()
                            .show_with(ui, |ui| {
                                message = action(ui, t("contacts.message"), false, true);
                            });
                    if message || response.clicked() {
                        actions.push(ContactsAction::Open(c.id.clone()));
                    }
                }
            });
            finger_scroll(ui, &scrolled);
        });
    });
}

pub(super) fn blocked(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.blocked");
    page(ui, icons::PHONE_X, title, |ui, p| {
        let contacts = state.contacts();
        ui.label(
            RichText::new(tf(
                "contacts.blocked_n",
                &[("count", &contacts.blocked().len().to_string())],
            ))
            .font(theme::semibold(text::BODY))
            .color(p.text),
        );
        ui.add_space(space::L);
        section::page_card(ui, |ui| {
            if contacts.blocked().is_empty() {
                if contacts.blocked_loaded() {
                    EmptyState::new(t("contacts.no_blocked")).show(ui);
                } else {
                    loading::show(ui, Some(t("common.loading")));
                }
                return;
            }
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for b in contacts.blocked() {
                    let busy = contacts.is_busy(&b.user);
                    let paint = person_avatar(state, &b.name, &b.user, b.avatar_url.as_deref());
                    let response = ListRow::new(row_id("blocked", &b.user), &b.name)
                        .subtitle(t("contacts.blocked_desc"))
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            if action(ui, t("contacts.unblock"), false, !busy) {
                                actions.push(ContactsAction::Unblock(b.user.clone()));
                            }
                        });
                    if response.clicked() {
                        actions.push(ContactsAction::Profile(b.user.clone()));
                    }
                }
            });
            finger_scroll(ui, &scrolled);
        });
    });
}

/// The greeting a request carries unless the user writes one (the official client's default).
pub fn default_greeting(state: &State) -> String {
    let name = state.account().map_or("", |a| a.display_name.as_str());
    tf("contacts.default_greeting", &[("name", name)])
}

pub(super) fn find(
    ui: &mut Ui,
    state: &State,
    phone: &mut String,
    greeting: &mut Option<String>,
    show_qr: &mut bool,
    actions: &mut Vec<ContactsAction>,
) {
    let title = t("contacts.find_title");
    page(ui, icons::MAGNIFYING_GLASS, title, |ui, p| {
        section::page_card(ui, |ui| {
            // Scrolls: the QR code and a found person are taller than a short window.
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                find_body(ui, state, p, phone, greeting, show_qr, actions);
            });
            finger_scroll(ui, &scrolled);
        });
    });
}

fn find_body(
    ui: &mut Ui,
    state: &State,
    p: &theme::Palette,
    phone: &mut String,
    greeting: &mut Option<String>,
    show_qr: &mut bool,
    actions: &mut Vec<ContactsAction>,
) {
    let searching = matches!(state.contacts().lookup(), Lookup::Searching { .. });
    let field = |ui: &mut Ui, phone: &mut String| {
        TextField::new("zalor-find-phone", phone)
            .hint(t("contacts.phone_number"))
            .kind(Kind::Phone)
            .show(ui)
    };
    let search = |ui: &mut Ui, phone: &str| {
        let ready = !searching && !phone.trim().is_empty();
        action(ui, t("chats.search"), true, ready)
    };
    // The button beside the field where there is room for both, else under it.
    let (edit, pressed) = if ui.available_width() < 360.0 {
        let edit = field(ui, phone);
        (edit, search(ui, phone))
    } else {
        ui.horizontal(|ui| {
            let edit = ui
                .allocate_ui(egui::vec2(260.0, 0.0), |ui| field(ui, phone))
                .inner;
            let pressed = search(ui, phone);
            (edit, pressed)
        })
        .inner
    };
    let enter = crate::components::text_field::entered(ui, &edit);
    if (pressed || enter) && !phone.trim().is_empty() {
        *greeting = None;
        actions.push(ContactsAction::Find(phone.trim().to_owned()));
    }
    if Button::secondary(t("contacts.my_qr")).show(ui).clicked() {
        *show_qr = !*show_qr;
        if *show_qr {
            actions.push(ContactsAction::LoadMyQr);
        }
    }
    if *show_qr {
        my_qr(ui, state);
    }
    if crate::qr_scan::has_camera() && Button::secondary(t("qr.scan")).show(ui).clicked() {
        crate::qr_scan::request_camera(ui.ctx());
    }
    if crate::qr_scan::SCREEN && Button::secondary(t("qr.scan_screen")).show(ui).clicked() {
        crate::qr_scan::request_screen(ui.ctx());
    }
    ui.add_space(space::L);
    match state.contacts().lookup() {
        Lookup::Idle => {
            crate::components::note::muted(ui, t("contacts.find_hint"));
        }
        Lookup::Searching { .. } => {
            ui.horizontal(|ui| {
                ui.spinner();
                crate::components::note::muted(ui, t("contacts.searching"));
            });
        }
        Lookup::NotFound { phone } => {
            ui.label(
                RichText::new(tf("contacts.not_found", &[("phone", phone)]))
                    .color(p.text_secondary),
            );
        }
        Lookup::Failed { reason, .. } => {
            crate::components::note::error(ui, reason);
        }
        Lookup::Found(found) => {
            let relation = state.contacts().lookup_relation();
            result_card(ui, state, found, relation, greeting, actions);
        }
    }
}

/// The account's own QR code, for a friend to scan with the phone app.
fn my_qr(ui: &mut Ui, state: &State) {
    const SIDE: f32 = 200.0;
    match state.contacts().my_qr() {
        None => loading::compact(ui, None),
        Some(url) => match crate::media::texture(ui, state, url) {
            Some(texture) => {
                // A click opens it large, where it can be saved or copied.
                let code = egui::Image::new(&texture)
                    .fit_to_exact_size(egui::vec2(SIDE, SIDE))
                    .sense(egui::Sense::click());
                let code = ui
                    .add(code)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(t("contacts.qr_open"));
                crate::components::named(&code, || t("contacts.qr_open").to_owned());
                if code.clicked() {
                    crate::profile_media_ui::view(ui.ctx(), url, "zalo-qr.png");
                }
                crate::components::note::muted(ui, t("contacts.my_qr_hint"));
            }
            None => {
                crate::components::note::muted(ui, t("contacts.my_qr_unavailable"));
            }
        },
    }
}

/// "Recent Updates": the friends online now; a click opens the chat.
pub(super) fn online_strip(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let online: Vec<_> = state
        .contacts()
        .online()
        .iter()
        .filter_map(|u| state.profile(u))
        .collect();
    if online.is_empty() {
        return;
    }
    let p = theme::palette(ui);
    let count = online.len().to_string();
    ui.label(
        RichText::new(tf("contacts.online_n", &[("count", &count)]))
            .font(theme::semibold(text::BODY))
            .color(p.text),
    );
    let scrolled = ScrollArea::horizontal()
        .id_salt("zalor-online-friends")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for person in online {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::click());
                    crate::components::named(&response, || person.display_name.clone());
                    avatar::show(
                        ui,
                        state,
                        rect.center(),
                        44.0,
                        (&person.display_name, person.user_id.as_str()),
                        person.avatar_url.as_deref(),
                    );
                    if response.on_hover_text(&person.display_name).clicked() {
                        actions.push(ContactsAction::Message {
                            user: person.user_id.clone(),
                            name: person.display_name.clone(),
                            avatar: person.avatar_url.clone(),
                        });
                    }
                }
            });
        });
    finger_scroll(ui, &scrolled);
    ui.add_space(space::M);
}

/// A button of a row or card; returns whether it was clicked.
fn action(ui: &mut Ui, label: &str, primary: bool, enabled: bool) -> bool {
    let kind = if primary {
        ButtonKind::Primary
    } else {
        ButtonKind::Secondary
    };
    Button::new(kind, label).enabled(enabled).show(ui).clicked()
}

fn row_id(list: &str, user: &UserId) -> Id {
    Id::unique(("contacts-row", list, user.as_str()))
}

/// Paints a person's picture on a row.
fn person_avatar<'a>(
    state: &'a State,
    name: &'a str,
    user: &'a UserId,
    url: Option<&'a str>,
) -> impl Fn(&Ui, Pos2) + 'a {
    move |ui, center| {
        avatar::show(ui, state, center, size::AVATAR, (name, user.as_str()), url);
    }
}

/// The card of a found person: picture, name, what is known, and the actions.
#[expect(clippy::too_many_lines, reason = "one card, laid out top to bottom")]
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
                    .font(theme::semibold(text::TITLE))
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
    ui.add_space(space::L);
    let user = found.user.clone();
    let is_me = state.account().is_some_and(|a| a.user_id == user);
    let busy = state.contacts().is_busy(&user);
    ui.horizontal_wrapped(|ui| {
        if !is_me && Button::secondary(t("contacts.message")).show(ui).clicked() {
            actions.push(ContactsAction::Message {
                user: user.clone(),
                name: found.name.clone(),
                avatar: found.avatar_url.clone(),
            });
        }
        if is_me {
            crate::components::note::muted(ui, t("contacts.this_is_you"));
            return;
        }
        match relation {
            Relation::Friend => {
                crate::components::note::muted(ui, t("contacts.already_friends"));
            }
            Relation::RequestSent => {
                crate::components::note::muted(ui, t("contacts.request_sent"));
                if Button::secondary(t("contacts.cancel_request"))
                    .enabled(!busy)
                    .show(ui)
                    .clicked()
                {
                    actions.push(ContactsAction::Undo(user.clone()));
                }
            }
            Relation::RequestReceived => {
                if Button::primary(t("contacts.accept"))
                    .enabled(!busy)
                    .show(ui)
                    .clicked()
                {
                    actions.push(ContactsAction::Accept(user.clone()));
                }
            }
            Relation::Stranger => {
                if greeting.is_none()
                    && Button::primary(t("contacts.add_friend"))
                        .enabled(!busy)
                        .show(ui)
                        .clicked()
                {
                    *greeting = Some(default_greeting(state));
                }
            }
        }
    });
    if relation == Relation::RequestReceived && !is_me {
        crate::profile_media_ui::activities_box(ui, state, &user, actions);
    }
    if let Some(code) = state.contacts().request_error(&user) {
        crate::components::note::error(ui, request_error_text(code));
    }
    if relation == Relation::Stranger
        && let Some(text) = greeting
    {
        ui.add_space(space::M);
        ui.label(RichText::new(t("contacts.greeting")).color(p.text_secondary));
        TextArea::new("zalor-find-greeting", t("contacts.greeting"), text)
            .width(360.0)
            .show(ui);
        crate::profile_media_ui::activities_box(ui, state, &user, actions);
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            if Button::primary(t("contacts.send_request"))
                .enabled(!busy)
                .show(ui)
                .clicked()
            {
                actions.push(ContactsAction::Send {
                    user: user.clone(),
                    message: text.clone(),
                });
            }
            cancel = Button::secondary(t("common.cancel")).show(ui).clicked();
        });
        if cancel {
            *greeting = None;
        }
    } else if relation != Relation::Stranger {
        *greeting = None;
    }
}
