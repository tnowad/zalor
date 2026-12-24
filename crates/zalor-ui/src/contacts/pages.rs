//! The pages of the contacts screen other than the friends list.

use crate::components::button::{Button, ButtonKind};
use crate::components::scroll::finger_scroll;
use chrono::Datelike;
use egui::{Id, Pos2, RichText, ScrollArea, Ui};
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
            .font(theme::semibold(14.0))
            .color(p.text),
        );
        ui.add_space(20.0);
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
        section::page_card(ui, |ui| {
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some(code) = contacts.last_request_error() {
                    let color = theme::palette(ui).badge;
                    ui.label(RichText::new(request_error_text(code)).color(color));
                }
                section::title(
                    ui,
                    &tf(
                        "contacts.received_n",
                        &[("count", &contacts.received().len().to_string())],
                    ),
                );
                if contacts.received().is_empty() {
                    EmptyState::new(t("contacts.no_received")).show(ui);
                }
                for r in contacts.received() {
                    let busy = contacts.is_busy(&r.user);
                    let line = request_line(r, "contacts.wants_friend");
                    let paint = person_avatar(state, &r.name, &r.user, r.avatar_url.as_deref());
                    let response = ListRow::new(row_id("received", &r.user), &r.name)
                        .subtitle(&line)
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            if action(ui, t("contacts.accept"), true, !busy) {
                                actions.push(ContactsAction::Accept(r.user.clone()));
                            }
                            if action(ui, t("contacts.decline"), false, !busy) {
                                actions.push(ContactsAction::Decline(r.user.clone()));
                            }
                        });
                    if response.clicked() {
                        actions.push(ContactsAction::Profile(r.user.clone()));
                    }
                    crate::profile_media_ui::activities_box(ui, state, &r.user, actions);
                }
                ui.add_space(space::XL);
                section::title(
                    ui,
                    &tf(
                        "contacts.sent_n",
                        &[("count", &contacts.sent().len().to_string())],
                    ),
                );
                if contacts.sent().is_empty() {
                    EmptyState::new(t("contacts.no_sent")).show(ui);
                }
                for r in contacts.sent() {
                    let busy = contacts.is_busy(&r.user);
                    let line = request_line(r, "contacts.invitation_sent");
                    let paint = person_avatar(state, &r.name, &r.user, r.avatar_url.as_deref());
                    let response = ListRow::new(row_id("sent", &r.user), &r.name)
                        .subtitle(&line)
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            if action(ui, t("contacts.cancel_request"), false, !busy) {
                                actions.push(ContactsAction::Undo(r.user.clone()));
                            }
                        });
                    if response.clicked() {
                        actions.push(ContactsAction::Profile(r.user.clone()));
                    }
                }
                suggestions(ui, state, actions);
            });
            finger_scroll(ui, &scrolled);
        });
    });
}

/// "Recommended friends": people you may know, with "Not interested" and "Add friend".
fn suggestions(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let contacts = state.contacts();
    if contacts.suggestions().is_empty() {
        return;
    }
    ui.add_space(space::XL);
    let count = contacts.suggestions().len().to_string();
    section::title(ui, &tf("contacts.suggested_n", &[("count", &count)]));
    for s in contacts.suggestions() {
        let busy = contacts.is_busy(&s.user);
        let paint = person_avatar(state, &s.name, &s.user, s.avatar_url.as_deref());
        // "Add friend" opens the profile dialog, which has the greeting to edit first.
        let mut open = false;
        let response = ListRow::new(row_id("suggested", &s.user), &s.name)
            .subtitle(t("contacts.src_suggestion"))
            .avatar(&paint)
            .stack_trailing()
            .show_with(ui, |ui| {
                open = action(ui, t("contacts.add_friend"), true, !busy);
                if action(ui, t("contacts.not_interested"), false, !busy) {
                    actions.push(ContactsAction::DismissSuggestion(s.user.clone()));
                }
            });
        if open || response.clicked() {
            actions.push(ContactsAction::Profile(s.user.clone()));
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
            .font(theme::semibold(text::BODY))
            .color(p.text),
        );
        ui.add_space(space::L);
        section::page_card(ui, |ui| {
            if contacts.invites().is_empty() {
                if contacts.invites_loaded() {
                    EmptyState::new(t("contacts.no_invites")).show(ui);
                } else {
                    loading::show(ui, Some(t("common.loading")));
                }
                return;
            }
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for i in contacts.invites() {
                    let busy = contacts.is_invite_busy(&i.group);
                    let by = if i.inviter.is_empty() {
                        t("contacts.invited").to_owned()
                    } else {
                        tf("contacts.invited_by", &[("name", &i.inviter)])
                    };
                    let line = format!("{by} - {}", members_text(i.members));
                    let paint = |ui: &Ui, center: Pos2| {
                        avatar::show(
                            ui,
                            state,
                            center,
                            size::AVATAR,
                            (&i.name, &i.group),
                            i.avatar_url.as_deref(),
                        );
                    };
                    ListRow::new(Id::unique(("contacts-invite", &i.group)), &i.name)
                        .passive()
                        .subtitle(&line)
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            let block = [(t("contacts.decline_block"), true)];
                            if !busy && more_menu(ui, &block).is_some() {
                                actions.push(ContactsAction::BlockInvite(i.group.clone()));
                            }
                            if action(ui, t("contacts.join"), true, !busy) {
                                actions.push(ContactsAction::AcceptInvite(i.group.clone()));
                            }
                            if action(ui, t("contacts.decline"), false, !busy) {
                                actions.push(ContactsAction::DeclineInvite(i.group.clone()));
                            }
                        });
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

pub(super) fn birthdays(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.birthdays");
    page(ui, icons::BELL, title, |ui, _| {
        let today = today();
        let list = state.contacts().upcoming_birthdays(today, BIRTHDAY_DAYS);
        let recent = state
            .contacts()
            .recent_birthdays(today, RECENT_BIRTHDAY_DAYS);
        section::page_card(ui, |ui| {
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
    list.sort_by_cached_key(|c| c.name.to_lowercase());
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
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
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
    if crate::qr_scan::SCREEN && Button::secondary(t("qr.scan_screen")).show(ui).clicked() {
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
    ui.add_space(8.0);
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
    ui.horizontal_wrapped(|ui| {
        if !is_me && Button::secondary(t("contacts.message")).show(ui).clicked() {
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
        ui.label(RichText::new(request_error_text(code)).color(p.badge));
    }
    if relation == Relation::Stranger
        && let Some(text) = greeting
    {
        ui.add_space(8.0);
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
