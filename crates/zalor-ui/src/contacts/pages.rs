//! The pages of the contacts screen other than the friends list.

use chrono::Datelike;
use egui::{RichText, ScrollArea, Ui};
use zalor_model::text::{fold_vietnamese, matches_search};
use zalor_model::{
    Conversation, ConversationKind, Date, FriendRequest, Lookup, PersonCard, Relation,
    RequestSource, State, UserId,
};

use super::{Button, ContactsAction, MenuItem, Row, RowEvent, card, empty, page, section_title};
use crate::i18n::{t, tf};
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
            .font(theme::semibold(14.0))
            .color(p.text),
        );
        ui.add_space(20.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 180.0).max(120.0));
                    super::search_field(ui, "zalor-groups-search", t("chats.search"), search);
                });
                crate::settings_ui::dropdown(ui, "zalor-groups-sort", sort.label(), |ui| {
                    for option in GroupSort::ALL {
                        ui.selectable_value(sort, option, option.label());
                    }
                });
            });
            ui.checkbox(owned_only, t("contacts.owned_groups"));
            ui.add_space(8.0);
            if list.is_empty() {
                empty(
                    ui,
                    if search.is_empty() && !*owned_only {
                        t("contacts.no_groups")
                    } else {
                        t("common.no_matches")
                    },
                );
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for c in list {
                    let ConversationKind::Group { member_count } = c.kind else {
                        continue;
                    };
                    let event = Row {
                        id: c.id.as_str(),
                        name: &c.name,
                        avatar_url: c.avatar_url.as_deref(),
                        subtitle: Some(members_text(member_count)),
                        menu: &[],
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

/// "From phone number" and the like.
pub(super) fn source_text(source: RequestSource) -> &'static str {
    match source {
        RequestSource::Phone => t("contacts.src_phone"),
        RequestSource::Username => t("contacts.src_username"),
        RequestSource::Group => t("contacts.src_group"),
        RequestSource::NameCard => t("contacts.src_namecard"),
        RequestSource::Chat => t("contacts.src_chat"),
        RequestSource::Suggestion => t("contacts.src_suggestion"),
        RequestSource::Qr => t("contacts.src_qr"),
    }
}

/// A request row's second line: where it came from, then the greeting (or `empty`).
fn request_line(r: &FriendRequest, empty: &'static str) -> String {
    let message = if r.message.is_empty() {
        t(empty)
    } else {
        r.message.as_str()
    };
    match r.source {
        Some(source) => format!("{} \u{b7} {message}", source_text(source)),
        None => message.to_owned(),
    }
}

/// What a refused friend request's `error_code` means.
pub(super) fn request_error_text(code: i64) -> String {
    let key = match code {
        210 => "contacts.fr_fail_210",
        215 => "contacts.fr_fail_215",
        216 => "contacts.fr_fail_216",
        221 => "contacts.fr_fail_221",
        222 => "contacts.fr_fail_222",
        223 => "contacts.fr_fail_223",
        224 => "contacts.fr_fail_224",
        225 => "contacts.fr_fail_225",
        231..=235 => "contacts.fr_fail_privacy",
        251 => "contacts.fr_fail_251",
        _ => return tf("contacts.fr_fail_other", &[("code", &code.to_string())]),
    };
    t(key).to_owned()
}

pub(super) fn requests(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.requests");
    page(ui, icons::USER_PLUS, title, |ui, _| {
        let contacts = state.contacts();
        card(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some(code) = contacts.last_request_error() {
                    let color = theme::palette(ui).badge;
                    ui.label(RichText::new(request_error_text(code)).color(color));
                }
                section_title(
                    ui,
                    &tf(
                        "contacts.received_n",
                        &[("count", &contacts.received().len().to_string())],
                    ),
                );
                if contacts.received().is_empty() {
                    empty(ui, t("contacts.no_received"));
                }
                for r in contacts.received() {
                    let busy = contacts.is_busy(&r.user);
                    let event = Row {
                        id: r.user.as_str(),
                        name: &r.name,
                        avatar_url: r.avatar_url.as_deref(),
                        subtitle: Some(request_line(r, "contacts.wants_friend")),
                        menu: &[],
                        buttons: &[
                            Button::new(t("contacts.decline"), false).enabled(!busy),
                            Button::new(t("contacts.accept"), true).enabled(!busy),
                        ],
                    }
                    .show(ui, state);
                    crate::profile_media_ui::activities_box(ui, state, &r.user, actions);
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
                section_title(
                    ui,
                    &tf(
                        "contacts.sent_n",
                        &[("count", &contacts.sent().len().to_string())],
                    ),
                );
                if contacts.sent().is_empty() {
                    empty(ui, t("contacts.no_sent"));
                }
                for r in contacts.sent() {
                    let busy = contacts.is_busy(&r.user);
                    let event = Row {
                        id: r.user.as_str(),
                        name: &r.name,
                        avatar_url: r.avatar_url.as_deref(),
                        subtitle: Some(request_line(r, "contacts.invitation_sent")),
                        menu: &[],
                        buttons: &[Button::new(t("contacts.cancel_request"), false).enabled(!busy)],
                    }
                    .show(ui, state);
                    match event {
                        RowEvent::Button(_) => actions.push(ContactsAction::Undo(r.user.clone())),
                        RowEvent::Row => actions.push(ContactsAction::Profile(r.user.clone())),
                        RowEvent::Menu(_) | RowEvent::None => {}
                    }
                }
                suggestions(ui, state, actions);
            });
        });
    });
}

/// "Recommended friends": people you may know, with "Not interested" and "Add friend".
fn suggestions(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let contacts = state.contacts();
    if contacts.suggestions().is_empty() {
        return;
    }
    ui.add_space(16.0);
    let count = contacts.suggestions().len().to_string();
    section_title(ui, &tf("contacts.suggested_n", &[("count", &count)]));
    for s in contacts.suggestions() {
        let busy = contacts.is_busy(&s.user);
        let event = Row {
            id: s.user.as_str(),
            name: &s.name,
            avatar_url: s.avatar_url.as_deref(),
            subtitle: Some(t("contacts.src_suggestion").to_owned()),
            menu: &[],
            buttons: &[
                Button::new(t("contacts.not_interested"), false).enabled(!busy),
                Button::new(t("contacts.add_friend"), true).enabled(!busy),
            ],
        }
        .show(ui, state);
        match event {
            RowEvent::Button(0) => {
                actions.push(ContactsAction::DismissSuggestion(s.user.clone()));
            }
            // The profile dialog has the greeting to edit before anything is sent.
            RowEvent::Button(_) | RowEvent::Row => {
                actions.push(ContactsAction::Profile(s.user.clone()));
            }
            RowEvent::Menu(_) | RowEvent::None => {}
        }
    }
}

/// The group invitations page: who invited the account where, with Decline and Join.
pub(super) fn invitations(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.invitations");
    page(ui, icons::IDENTIFICATION_CARD, title, |ui, p| {
        let contacts = state.contacts();
        ui.label(
            RichText::new(tf(
                "contacts.invites_n",
                &[("count", &contacts.invites().len().to_string())],
            ))
            .font(theme::semibold(14.0))
            .color(p.text),
        );
        ui.add_space(12.0);
        card(ui, |ui| {
            if contacts.invites().is_empty() {
                empty(
                    ui,
                    if contacts.invites_loaded() {
                        t("contacts.no_invites")
                    } else {
                        t("common.loading")
                    },
                );
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for i in contacts.invites() {
                    let busy = contacts.is_invite_busy(&i.group);
                    let by = if i.inviter.is_empty() {
                        t("contacts.invited").to_owned()
                    } else {
                        tf("contacts.invited_by", &[("name", &i.inviter)])
                    };
                    let block = [MenuItem::new(t("contacts.decline_block")).danger(true)];
                    let menu: &[MenuItem<'_>] = if busy { &[] } else { &block };
                    let event = Row {
                        id: &i.group,
                        name: &i.name,
                        avatar_url: i.avatar_url.as_deref(),
                        subtitle: Some(format!("{by} - {}", members_text(i.members))),
                        menu,
                        buttons: &[
                            Button::new(t("contacts.decline"), false).enabled(!busy),
                            Button::new(t("contacts.join"), true).enabled(!busy),
                        ],
                    }
                    .show(ui, state);
                    match event {
                        RowEvent::Button(0) => {
                            actions.push(ContactsAction::DeclineInvite(i.group.clone()));
                        }
                        RowEvent::Button(1) => {
                            actions.push(ContactsAction::AcceptInvite(i.group.clone()));
                        }
                        RowEvent::Menu(0) => {
                            actions.push(ContactsAction::BlockInvite(i.group.clone()));
                        }
                        _ => {}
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
/// How far back the birthdays page still lists one.
const RECENT_BIRTHDAY_DAYS: u32 = 7;

fn when(days: u32) -> String {
    match days {
        0 => t("time.today").to_owned(),
        1 => t("contacts.tomorrow").to_owned(),
        n => tf("contacts.in_days", &[("n", &n.to_string())]),
    }
}

/// "Message", and "Send wishes" on the day and after it.
fn birthday_buttons(may_wish: bool) -> Vec<Button> {
    let mut buttons = vec![Button::new(t("contacts.message"), false)];
    if may_wish {
        buttons.push(Button::new(t("contacts.wish"), true));
    }
    buttons
}

fn birthday_action(
    event: RowEvent,
    user: &UserId,
    name: String,
    avatar: Option<String>,
) -> Option<ContactsAction> {
    let user = user.clone();
    match event {
        RowEvent::None => None,
        RowEvent::Button(1) => Some(ContactsAction::Wish { user, name, avatar }),
        _ => Some(ContactsAction::Message { user, name, avatar }),
    }
}

pub(super) fn birthdays(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.birthdays");
    page(ui, icons::BELL, title, |ui, _| {
        let today = today();
        let list = state.contacts().upcoming_birthdays(today, BIRTHDAY_DAYS);
        let recent = state
            .contacts()
            .recent_birthdays(today, RECENT_BIRTHDAY_DAYS);
        card(ui, |ui| {
            if list.is_empty() && recent.is_empty() {
                empty(
                    ui,
                    &tf(
                        "contacts.no_birthdays",
                        &[("n", &BIRTHDAY_DAYS.to_string())],
                    ),
                );
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let mut section = None;
                for e in list {
                    let heading = if e.days == 0 {
                        t("time.today")
                    } else {
                        t("contacts.coming_up")
                    };
                    if section != Some(heading) {
                        section_title(ui, heading);
                        section = Some(heading);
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
                    let event = Row {
                        id: e.user.as_str(),
                        name: &name,
                        avatar_url: avatar_url.as_deref(),
                        subtitle: Some(line),
                        menu: &[],
                        buttons: &birthday_buttons(e.days == 0),
                    }
                    .show(ui, state);
                    actions.extend(birthday_action(event, e.user, name, avatar_url));
                }
                if !recent.is_empty() {
                    section_title(ui, t("contacts.recent_birthdays"));
                }
                for e in &recent {
                    let name = state.display_name(e.user).to_owned();
                    let avatar_url = state.profile(e.user).and_then(|p| p.avatar_url.clone());
                    let event = Row {
                        id: e.user.as_str(),
                        name: &name,
                        avatar_url: avatar_url.as_deref(),
                        subtitle: Some(e.birthday.text()),
                        menu: &[],
                        buttons: &birthday_buttons(true),
                    }
                    .show(ui, state);
                    actions.extend(birthday_action(event, e.user, name, avatar_url));
                }
            });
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
    list.sort_by_cached_key(|c| c.name.to_lowercase());
    list
}

pub(super) fn official(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.official");
    page(ui, icons::CHECK, title, |ui, _| {
        let list = official_chats(state);
        card(ui, |ui| {
            if list.is_empty() {
                empty(ui, t("contacts.no_official"));
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for c in list {
                    let event = Row {
                        id: c.id.as_str(),
                        name: &c.name,
                        avatar_url: c.avatar_url.as_deref(),
                        subtitle: None,
                        menu: &[],
                        buttons: &[Button::new(t("contacts.message"), false)],
                    }
                    .show(ui, state);
                    if event != RowEvent::None {
                        actions.push(ContactsAction::Open(c.id.clone()));
                    }
                }
            });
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
            .font(theme::semibold(14.0))
            .color(p.text),
        );
        ui.add_space(12.0);
        card(ui, |ui| {
            if contacts.blocked().is_empty() {
                empty(
                    ui,
                    if contacts.blocked_loaded() {
                        t("contacts.no_blocked")
                    } else {
                        t("common.loading")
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
                        subtitle: Some(t("contacts.blocked_desc").to_owned()),
                        menu: &[],
                        buttons: &[Button::new(t("contacts.unblock"), false).enabled(!busy)],
                    }
                    .show(ui, state);
                    match event {
                        RowEvent::Button(_) => {
                            actions.push(ContactsAction::Unblock(b.user.clone()));
                        }
                        RowEvent::Row => actions.push(ContactsAction::Profile(b.user.clone())),
                        RowEvent::Menu(_) | RowEvent::None => {}
                    }
                }
            });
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
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(phone)
                        .id_salt("zalor-find-phone")
                        .hint_text(t("contacts.phone_number"))
                        .desired_width(260.0),
                );
                crate::keyboard::set(&edit, crate::keyboard::Kind::Phone);
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let searching = matches!(state.contacts().lookup(), Lookup::Searching { .. });
                if (button(
                    ui,
                    t("chats.search"),
                    true,
                    !searching && !phone.trim().is_empty(),
                )
                .clicked()
                    || enter)
                    && !phone.trim().is_empty()
                {
                    *greeting = None;
                    actions.push(ContactsAction::Find(phone.trim().to_owned()));
                }
            });
            if button(ui, t("contacts.my_qr"), false, true).clicked() {
                *show_qr = !*show_qr;
                if *show_qr {
                    actions.push(ContactsAction::LoadMyQr);
                }
            }
            if *show_qr {
                my_qr(ui, state);
            }
            if crate::qr_scan::SCREEN && button(ui, t("qr.scan_screen"), false, true).clicked() {
                crate::qr_scan::request_screen(ui.ctx());
            }
            ui.add_space(12.0);
            match state.contacts().lookup() {
                Lookup::Idle => {
                    ui.weak(t("contacts.find_hint"));
                }
                Lookup::Searching { .. } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(t("contacts.searching"));
                    });
                }
                Lookup::NotFound { phone } => {
                    ui.label(
                        RichText::new(tf("contacts.not_found", &[("phone", phone)]))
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
    });
}

/// The account's own QR code, for a friend to scan with the phone app.
fn my_qr(ui: &mut Ui, state: &State) {
    const SIDE: f32 = 200.0;
    match state.contacts().my_qr() {
        None => {
            ui.spinner();
        }
        Some(url) => match crate::media::texture(ui, state, url) {
            Some(texture) => {
                // A click opens it large, where it can be saved or copied.
                let code = egui::Image::new(&texture)
                    .fit_to_exact_size(egui::vec2(SIDE, SIDE))
                    .sense(egui::Sense::click());
                if ui
                    .add(code)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(t("contacts.qr_open"))
                    .clicked()
                {
                    crate::profile_media_ui::view(ui.ctx(), url, "zalo-qr.png");
                }
                ui.weak(t("contacts.my_qr_hint"));
            }
            None => {
                ui.weak(t("contacts.my_qr_unavailable"));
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
            .font(theme::semibold(14.0))
            .color(p.text),
    );
    ScrollArea::horizontal()
        .id_salt("zalor-online-friends")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for person in online {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::click());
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
    ui.add_space(8.0);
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
        if !is_me && button(ui, t("contacts.message"), false, true).clicked() {
            actions.push(ContactsAction::Message {
                user: user.clone(),
                name: found.name.clone(),
                avatar: found.avatar_url.clone(),
            });
        }
        if is_me {
            ui.weak(t("contacts.this_is_you"));
            return;
        }
        match relation {
            Relation::Friend => {
                ui.weak(t("contacts.already_friends"));
            }
            Relation::RequestSent => {
                ui.weak(t("contacts.request_sent"));
                if button(ui, t("contacts.cancel_request"), false, !busy).clicked() {
                    actions.push(ContactsAction::Undo(user.clone()));
                }
            }
            Relation::RequestReceived => {
                if button(ui, t("contacts.accept"), true, !busy).clicked() {
                    actions.push(ContactsAction::Accept(user.clone()));
                }
            }
            Relation::Stranger => {
                if greeting.is_none() && button(ui, t("contacts.add_friend"), true, !busy).clicked()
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
        ui.label(RichText::new(request_error_text(code)).color(p.badge));
    }
    if relation == Relation::Stranger
        && let Some(text) = greeting
    {
        ui.add_space(8.0);
        ui.label(RichText::new(t("contacts.greeting")).color(p.text_secondary));
        ui.add(
            egui::TextEdit::multiline(text)
                .id_salt("zalor-find-greeting")
                .desired_rows(3)
                .desired_width(360.0),
        );
        crate::profile_media_ui::activities_box(ui, state, &user, actions);
        let mut cancel = false;
        ui.horizontal(|ui| {
            if button(ui, t("contacts.send_request"), true, !busy).clicked() {
                actions.push(ContactsAction::Send {
                    user: user.clone(),
                    message: text.clone(),
                });
            }
            cancel = button(ui, t("common.cancel"), false, true).clicked();
        });
        if cancel {
            *greeting = None;
        }
    } else if relation != Relation::Stranger {
        *greeting = None;
    }
}
