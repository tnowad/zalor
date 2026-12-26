//! The contacts screen (docs/ui-reference.md §2 S7; docs/re/contacts.md §7): a nav
//! column and the page of the chosen entry.
//!
//! | Entry | Page |
//! |---|---|
//! | Friends | the friends list, grouped by first letter, with a search field |
//! | Groups and communities | every group with its member count, sorted and searchable |
//! | Friend requests | requests received (decline / accept) and sent (cancel), with a badge of the unseen ones |
//! | Group invitations | the invitations received with Decline / Join, with a badge |
//! | Birthdays | today's and the coming month's |
//! | Blocked | the block list with Unblock |
//! | Add friend | find a person by phone number, then Message / Add friend |
//!
//! Clicking a friend, a result or a birthday opens the 1-1 chat even when there is none yet
//! ([`zalor_model::State::open_direct`]). The profile dialog ([`profile`]) can be opened from
//! here and from the chat header.

pub(crate) mod pages;
mod profile;
pub(crate) mod strip;
mod tidy;

use crate::components::badge::Badge;
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::scroll::finger_scroll;
use crate::components::section;
use crate::components::tabs;
use crate::components::text_field::TextField;
use crate::layout::{self, HeightClass};
use crate::tokens::pad;
use crate::tokens::{size, space, text};
use egui::{Align2, Id, Pos2, ScrollArea, Sense, Ui, vec2};
use std::mem::replace;
use zalor_model::text::{fold_vietnamese, matches_search};
use zalor_model::{ConvId, Profile, State, UserId, direct_conv_id};

use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::{avatar, icons, theme};

/// A nav entry of the contacts screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContactsTab {
    #[default]
    Friends,
    Groups,
    Requests,
    Invitations,
    Birthdays,
    Blocked,
    Find,
    /// The Official Accounts there are chats with.
    Official,
    /// Duplicates, quiet friends and vCards.
    Tidy,
}

impl ContactsTab {
    pub(crate) const ALL: [Self; 9] = [
        Self::Friends,
        Self::Groups,
        Self::Requests,
        Self::Invitations,
        Self::Birthdays,
        Self::Blocked,
        Self::Find,
        Self::Official,
        Self::Tidy,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Friends => t("contacts.friends"),
            Self::Groups => t("contacts.groups"),
            Self::Requests => t("contacts.requests"),
            Self::Invitations => t("contacts.invitations"),
            Self::Birthdays => t("contacts.birthdays"),
            Self::Blocked => t("contacts.blocked"),
            Self::Find => t("contacts.find"),
            Self::Official => t("contacts.official"),
            Self::Tidy => t("contacts.tidy"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Friends => icons::USER,
            Self::Groups => icons::USERS_THREE,
            Self::Tidy => icons::LIST_CHECKS,
            Self::Requests => icons::USER_PLUS,
            Self::Invitations => icons::IDENTIFICATION_CARD,
            Self::Birthdays => icons::BELL,
            Self::Blocked => icons::PHONE_X,
            Self::Find => icons::MAGNIFYING_GLASS,
            Self::Official => icons::CHECK,
        }
    }
}

/// What the contacts screen (or the profile dialog, or the chat header) asks for.
#[derive(Clone, PartialEq, Eq)]
pub enum ContactsAction {
    /// Ask for requests, blocked list and birthdays.
    Load,
    /// Show an existing conversation.
    Open(ConvId),
    /// Open the 1-1 chat with a person, making a local one if there is none.
    Message {
        user: UserId,
        name: String,
        avatar: Option<String>,
    },
    /// Open the chat with a birthday greeting typed in, not sent.
    Wish {
        user: UserId,
        name: String,
        avatar: Option<String>,
    },
    /// Open the profile dialog.
    Profile(UserId),
    Find(String),
    Send {
        user: UserId,
        message: String,
    },
    Accept(UserId),
    Decline(UserId),
    Undo(UserId),
    DismissSuggestion(UserId),
    LoadMyQr,
    /// The "Allow them to view my activities" box of the requests with a person.
    HideActivities {
        user: UserId,
        hide: bool,
    },
    BlockOa {
        user: UserId,
        blocked: bool,
    },
    /// Put the chat with a friend under a label, or take it off (`None`).
    Label {
        conv: ConvId,
        label: Option<i64>,
    },
    Block(UserId),
    Unblock(UserId),
    FeedBlock {
        user: UserId,
        blocked: bool,
    },
    /// The requests page was shown: its requests count as seen.
    MarkSeen,
    AcceptInvite(String),
    DeclineInvite(String),
    /// Decline and stop invitations from that group.
    BlockInvite(String),
    /// Ask why, then report the chat (the chat list's dialog).
    Report(ConvId),
    /// Ask, then delete the chat (the chat list's dialog).
    DeleteChat(ConvId),
    /// Ask, then unfriend.
    Unfriend(UserId),
    /// Keep a note about a person on this device.
    Note {
        user: UserId,
        text: String,
    },
    /// How many days before a birthday to remind as well.
    RemindBefore(u8),
    /// Take the notes of an imported vCard file.
    Import(Vec<zalor_model::contacts::Card>),
    /// Go to "Add friend" and look a number up.
    LookUp(String),
}

zalo_redact::redacted_debug!(
    enum ContactsAction {
        BlockInvite,
        Wish,
        Load,
        Open,
        Message,
        Profile,
        Find,
        Send,
        Accept,
        Decline,
        Undo,
        DismissSuggestion,
        LoadMyQr,
        HideActivities,
        BlockOa,
        Label,
        Block,
        Unblock,
        FeedBlock,
        MarkSeen,
        AcceptInvite,
        DeclineInvite,
        Report,
        DeleteChat,
        Unfriend,
        Note,
        RemindBefore,
        Import,
        LookUp,
    }
);

#[derive(Default)]
#[allow(clippy::struct_excessive_bools)] // independent page switches
pub struct ContactsView {
    tab: ContactsTab,
    search: String,
    friends_order: FriendOrder,
    friends_filter: FriendFilter,
    owned_only: bool,
    show_qr: bool,
    /// A greeting waiting for the composer of its chat ([`Self::take_wish`]).
    wish: Option<(ConvId, String)>,
    groups_search: String,
    groups_sort: pages::GroupSort,
    phone: String,
    greeting: Option<String>,
    loaded: bool,
    profile: Option<profile::ProfileDialog>,
    tidy: tidy::Tidy,
    /// The birthdays page lists the whole year.
    all_birthdays: bool,
    report: crate::row_dialogs::RowDialogs,
}

/// How the friends page sorts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FriendOrder {
    #[default]
    NameAz,
    NameZa,
}

impl FriendOrder {
    fn label(self) -> &'static str {
        match self {
            Self::NameAz => t("contacts.sort_name"),
            Self::NameZa => t("contacts.sort_name_za"),
        }
    }
}

/// Which friends the friends page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FriendFilter {
    #[default]
    All,
    Business,
    /// Those under the label with this id.
    Label(i64),
}

impl FriendFilter {
    /// Whether `user` passes. A label that is gone lets everybody through.
    pub fn admits(self, state: &State, user: &UserId) -> bool {
        match self {
            Self::All => true,
            Self::Business => state.contacts().is_business(user),
            Self::Label(id) => state
                .labels()
                .iter()
                .find(|l| l.id == id)
                .is_none_or(|l| l.conversations.contains(&direct_conv_id(user))),
        }
    }

    fn label(self, state: &State) -> String {
        match self {
            Self::All => t("contacts.filter_all").to_owned(),
            Self::Business => t("contacts.filter_business").to_owned(),
            Self::Label(id) => state.labels().iter().find(|l| l.id == id).map_or_else(
                || t("contacts.filter_all").to_owned(),
                zalor_model::Label::display_name,
            ),
        }
    }
}

/// The friends to show, sorted the Vietnamese way (accents folded, case ignored), with the
/// letter that starts each group.
pub fn grouped<'a>(state: &'a State, search: &str) -> Vec<(char, Vec<&'a Profile>)> {
    let mut people: Vec<(String, &Profile)> = state
        .profiles()
        .filter(|p| search.is_empty() || matches_search(&p.display_name, search))
        .map(|p| (fold_vietnamese(&p.display_name).to_lowercase(), p))
        .collect();
    people.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.display_name.cmp(&b.1.display_name)));
    let mut groups: Vec<(char, Vec<&Profile>)> = Vec::new();
    for (key, profile) in people {
        let letter = key
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)
            .map_or('#', |c| c.to_ascii_uppercase());
        match groups.last_mut() {
            Some((l, list)) if *l == letter => list.push(profile),
            _ => groups.push((letter, vec![profile])),
        }
    }
    groups
}

impl ContactsView {
    /// The nav column (drawn in the chat-list panel's place).
    pub fn nav(&mut self, ui: &mut Ui, state: &State) {
        // Scrolls in a short window, where the eight entries do not fit.
        let scrolled = ScrollArea::vertical()
            .id_salt("zalor-contacts-nav")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(space::M);
                for tab in ContactsTab::ALL {
                    let badge = match tab {
                        ContactsTab::Requests => state.contacts().unseen_count(),
                        ContactsTab::Invitations => state.contacts().invites_count(),
                        _ => 0,
                    };
                    let id = Id::unique(("contacts-nav", tab.label()));
                    let mut row = ListRow::new(id, tab.label())
                        .icon(tab.icon())
                        .selected(tab == self.tab);
                    if badge > 0 {
                        row = row.badge(Badge::new(u32::try_from(badge).unwrap_or(u32::MAX)));
                    }
                    if row.show(ui).clicked() {
                        self.tab = tab;
                    }
                }
            });
        finger_scroll(ui, &scrolled);
    }

    /// The nav column's entries as a line of labelled tabs, for windows that do not draw the
    /// column.
    pub fn tabs(&mut self, ui: &mut Ui, state: &State) {
        let entries = ContactsTab::ALL.map(|tab| {
            let waiting = match tab {
                ContactsTab::Requests => state.contacts().unseen_count(),
                ContactsTab::Invitations => state.contacts().invites_count(),
                _ => 0,
            };
            (tab, tab.icon(), tab.label(), waiting > 0)
        });
        tabs::show_scrolling(ui, "zalor-contacts-switcher", &entries, &mut self.tab);
    }

    /// The page of the chosen entry.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Vec<ContactsAction> {
        let mut actions = Vec::new();
        if !self.loaded && state.account().is_some() {
            self.loaded = true;
            actions.push(ContactsAction::Load);
        }
        match self.tab {
            ContactsTab::Friends => self.friends(ui, state, &mut actions),
            ContactsTab::Groups => {
                pages::groups(
                    ui,
                    state,
                    &mut self.groups_search,
                    &mut self.groups_sort,
                    &mut self.owned_only,
                    &mut actions,
                );
            }
            ContactsTab::Requests => {
                if state.contacts().unseen_count() > 0 {
                    actions.push(ContactsAction::MarkSeen);
                }
                pages::requests(ui, state, &mut actions);
            }
            ContactsTab::Invitations => pages::invitations(ui, state, &mut actions),
            ContactsTab::Birthdays => {
                pages::birthdays(ui, state, &mut self.all_birthdays, &mut actions);
            }
            ContactsTab::Tidy => self.tidy.show(ui, state, &mut actions),
            ContactsTab::Blocked => pages::blocked(ui, state, &mut actions),
            ContactsTab::Official => pages::official(ui, state, &mut actions),
            ContactsTab::Find => {
                pages::find(
                    ui,
                    state,
                    &mut self.phone,
                    &mut self.greeting,
                    &mut self.show_qr,
                    &mut actions,
                );
            }
        }
        actions
    }

    /// The friends page.
    #[allow(clippy::too_many_lines)] // one page, top to bottom
    fn friends(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
        let search = &mut self.search;
        let order = &mut self.friends_order;
        let filter = &mut self.friends_filter;
        let title = t("contacts.friends_list");
        page(ui, icons::ADDRESS_BOOK, title, |ui, p| {
            let mut groups = grouped(state, search);
            for (_, people) in &mut groups {
                people.retain(|person| filter.admits(state, &person.user_id));
                if *order == FriendOrder::NameZa {
                    people.reverse();
                }
            }
            groups.retain(|(_, people)| !people.is_empty());
            if *order == FriendOrder::NameZa {
                groups.reverse();
            }
            let count: usize = groups.iter().map(|(_, g)| g.len()).sum();
            ui.label(
                egui::RichText::new(tf("contacts.friends_n", &[("count", &count.to_string())]))
                    .font(theme::semibold(text::BODY))
                    .color(p.text),
            );
            // A short window has little room for the list: less space above it, and the online
            // friends scroll away with it.
            let short =
                HeightClass::for_height(ui.ctx().content_rect().height()) == HeightClass::Short;
            ui.add_space(if short { space::M } else { space::PAGE });
            section::page_card(ui, |ui| {
                TextField::search("zalor-contacts-search", search)
                    .hint(t("chats.search"))
                    .show(ui);
                ui.add_space(space::M);
                ui.horizontal_wrapped(|ui| {
                    let orders = [FriendOrder::NameAz, FriendOrder::NameZa].map(|o| (o, o.label()));
                    Dropdown::new("zalor-friends-sort", orders[0].1).show(ui, &orders, order);
                    let filters: Vec<(FriendFilter, String)> =
                        [FriendFilter::All, FriendFilter::Business]
                            .into_iter()
                            .chain(state.labels().iter().map(|l| FriendFilter::Label(l.id)))
                            .map(|f| (f, f.label(state)))
                            .collect();
                    Dropdown::new("zalor-friends-filter", t("contacts.filter_all"))
                        .show(ui, &filters, filter);
                });
                ui.add_space(space::L);
                if search.is_empty() && !short {
                    pages::online_strip(ui, state, actions);
                }
                if groups.is_empty() {
                    EmptyState::new(if search.is_empty() && *filter == FriendFilter::All {
                        t("contacts.none_loaded")
                    } else {
                        t("common.no_matches")
                    })
                    .show(ui);
                    return;
                }
                let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if search.is_empty() && short {
                        pages::online_strip(ui, state, actions);
                    }
                    for (letter, people) in &groups {
                        // A 32 px heading: its text 12 px from the top, 20 above the first row.
                        let (heading, _) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                        ui.painter().text(
                            heading.min + vec2(0.0, 12.0),
                            Align2::LEFT_CENTER,
                            letter,
                            theme::semibold(text::BODY),
                            p.text,
                        );
                        for person in people {
                            let blocked = state.contacts().is_blocked(&person.user_id);
                            let feed = state.contacts().is_feed_blocked(&person.user_id);
                            let conv = direct_conv_id(&person.user_id);
                            let on = state.label_of(&conv).map(|l| l.id);
                            let labels: Vec<String> = state
                                .labels()
                                .iter()
                                .map(|l| {
                                    let key = if on == Some(l.id) {
                                        "contacts.label_remove"
                                    } else {
                                        "contacts.label_add"
                                    };
                                    tf(
                                        key,
                                        &[(
                                            "name",
                                            &crate::system_line::sentence(&l.display_name()),
                                        )],
                                    )
                                })
                                .collect();
                            let block = if blocked {
                                t("contacts.unblock")
                            } else {
                                t("profile.block")
                            };
                            let diary = if feed {
                                t("profile.show_diary")
                            } else {
                                t("profile.hide_diary")
                            };
                            let mut menu = vec![
                                (icons::USER, t("contacts.profile"), false),
                                (icons::LOCK, block, !blocked),
                                (icons::IMAGE, diary, false),
                            ];
                            let tags = labels
                                .iter()
                                .map(|l| (icons::TAG_SIMPLE, l.as_str(), false));
                            menu.extend(tags);
                            let paint = |ui: &Ui, center: Pos2| {
                                avatar::show(
                                    ui,
                                    state,
                                    center,
                                    size::AVATAR,
                                    (&person.display_name, person.user_id.as_str()),
                                    person.avatar_url.as_deref(),
                                );
                            };
                            let id = Id::unique(("contacts-friend", person.user_id.as_str()));
                            let mut row = ListRow::new(id, &person.display_name).avatar(&paint);
                            if blocked {
                                row = row.subtitle(t("contacts.blocked_tag"));
                            }
                            let mut chosen = None;
                            let response = row.show_with(ui, |ui| chosen = more_menu(ui, &menu));
                            if response.clicked() {
                                actions.push(ContactsAction::Message {
                                    user: person.user_id.clone(),
                                    name: person.display_name.clone(),
                                    avatar: person.avatar_url.clone(),
                                });
                            }
                            match chosen {
                                Some(0) => {
                                    actions.push(ContactsAction::Profile(person.user_id.clone()));
                                }
                                Some(1) => {
                                    let user = person.user_id.clone();
                                    actions.push(if blocked {
                                        ContactsAction::Unblock(user)
                                    } else {
                                        ContactsAction::Block(user)
                                    });
                                }
                                Some(2) => actions.push(ContactsAction::FeedBlock {
                                    user: person.user_id.clone(),
                                    blocked: !feed,
                                }),
                                Some(i) => {
                                    if let Some(l) = state.labels().get(i - 3) {
                                        actions.push(ContactsAction::Label {
                                            conv,
                                            label: (on != Some(l.id)).then_some(l.id),
                                        });
                                    }
                                }
                                None => {}
                            }
                        }
                    }
                });
                finger_scroll(ui, &scrolled);
            });
        });
    }

    /// Shows the find-by-phone page (the chat list's add-friend button).
    pub fn open_find(&mut self) {
        self.tab = ContactsTab::Find;
    }

    /// Shows the find-by-phone page with `phone` filled in and looks it up (a `zalo.me/<phone>`
    /// link). A number too short for a lookup is shown with the page's own error.
    pub fn find_phone(&mut self, core: &mut ModelCore, phone: &str) {
        self.tab = ContactsTab::Find;
        phone.trim().clone_into(&mut self.phone);
        self.handle(core, [ContactsAction::Find(phone.trim().to_owned())]);
    }

    /// The number or name being looked up.
    pub(crate) fn typed_phone(&self) -> &str {
        &self.phone
    }

    /// Opens the profile dialog of `user`.
    pub fn open_profile(&mut self, user: UserId) {
        self.profile = Some(profile::ProfileDialog::new(user));
    }

    /// The birthday greeting to type into a chat, once.
    pub(crate) fn take_wish(&mut self) -> Option<(ConvId, String)> {
        self.wish.take()
    }

    /// Applies what the screen, the dialog or the chat header asked for. Returns the
    /// conversation to show in Messages when one should open.
    pub fn handle(
        &mut self,
        core: &mut ModelCore,
        actions: impl IntoIterator<Item = ContactsAction>,
    ) -> Option<ConvId> {
        let mut open = None;
        for action in actions {
            let state = core.state_mut();
            let command = match action {
                ContactsAction::Load => {
                    let labels = state.account().map(|_| state.load_labels());
                    core.dispatch_all(labels);
                    core.state_mut().request_contacts()
                }
                ContactsAction::Open(conv) => {
                    let commands = state.open_conversation(&conv);
                    core.dispatch_all(commands);
                    open = Some(conv);
                    continue;
                }
                ContactsAction::Message { user, name, avatar } => {
                    if let Some((conv, commands)) =
                        state.open_direct(&user, Some(&name), avatar.as_deref())
                    {
                        core.dispatch_all(commands);
                        open = Some(conv);
                    }
                    continue;
                }
                ContactsAction::Wish { user, name, avatar } => {
                    if let Some((conv, commands)) =
                        state.open_direct(&user, Some(&name), avatar.as_deref())
                    {
                        core.dispatch_all(commands);
                        let text = tf("contacts.wish_text", &[("name", &name)]);
                        self.wish = Some((conv.clone(), text));
                        open = Some(conv);
                    }
                    continue;
                }
                ContactsAction::Profile(user) => {
                    let command = state.request_details(&user);
                    self.open_profile(user);
                    command
                }
                ContactsAction::Find(phone) => state.find_by_phone(&phone),
                ContactsAction::Send { user, message } => {
                    state.send_friend_request(&user, &message)
                }
                ContactsAction::Accept(user) => state.accept_friend_request(&user),
                ContactsAction::HideActivities { user, hide } => {
                    state.set_hide_activities_from(&user, hide);
                    None
                }
                ContactsAction::Decline(user) => state.decline_friend_request(&user),
                ContactsAction::Undo(user) => state.undo_friend_request(&user),
                ContactsAction::DismissSuggestion(user) => state.dismiss_suggestion(&user),
                ContactsAction::LoadMyQr => state.request_my_qr(),
                ContactsAction::BlockOa { user, blocked } => state.set_oa_blocked(&user, blocked),
                ContactsAction::Label { conv, label } => state.assign_label(&conv, label),
                ContactsAction::Block(user) => state.block_user(&user),
                ContactsAction::Unblock(user) => state.unblock_user(&user),
                ContactsAction::FeedBlock { user, blocked } => {
                    state.set_feed_blocked(&user, blocked)
                }
                ContactsAction::MarkSeen => state.mark_requests_seen(),
                ContactsAction::AcceptInvite(group) => state.accept_invite(&group),
                ContactsAction::DeclineInvite(group) => state.decline_invite(&group, false),
                ContactsAction::BlockInvite(group) => state.decline_invite(&group, true),
                // Reported from the profile dialog: the chat list's report dialog, here.
                ContactsAction::Report(chat) => {
                    self.report
                        .open(crate::row_dialogs::Extra::Report, &chat, state);
                    continue;
                }
                // The chat list owns that dialog; the app routes it there.
                ContactsAction::DeleteChat(_) => continue,
                ContactsAction::Unfriend(user) => {
                    self.report.unfriend(user);
                    continue;
                }
                ContactsAction::Note { user, text } => {
                    state.organize(|o| o.set_note(&user, &text));
                    continue;
                }
                ContactsAction::RemindBefore(days) => {
                    state.organize(|o| replace(&mut o.birthday_days_before, days) != days);
                    continue;
                }
                ContactsAction::Import(cards) => {
                    let done = state.import_cards(&cards);
                    self.tidy.imported(done);
                    continue;
                }
                ContactsAction::LookUp(phone) => {
                    self.tab = ContactsTab::Find;
                    self.phone.clone_from(&phone);
                    state.find_by_phone(&phone)
                }
            };
            core.dispatch_all(command);
        }
        core.reschedule();
        open
    }

    /// The profile dialog, when open; call every frame. Returns a conversation to show.
    pub fn dialog(&mut self, ctx: &egui::Context, core: &mut ModelCore) -> Option<ConvId> {
        self.report.show(ctx, core);
        let dialog = self.profile.as_mut()?;
        let (actions, closed) = dialog.show(ctx, core.state());
        if closed {
            self.profile = None;
        }
        self.handle(core, actions)
    }

    #[cfg(test)]
    pub(crate) fn profile_open(&self) -> bool {
        self.profile.is_some()
    }
}

/// The page frame: the header with `icon` and `title`, and the body on the page background.
pub(crate) fn page(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    body: impl FnOnce(&mut Ui, &'static theme::Palette),
) {
    let p = theme::palette(ui);
    let screen = ui.ctx().content_rect().size();
    let header = match HeightClass::for_height(screen.y) {
        HeightClass::Short => size::HEADER,
        HeightClass::Regular => 64.0,
    };
    // A phone has no width to spare around the card.
    let margin = if layout::is_phone_dialog(screen.x) {
        8
    } else {
        16
    };
    egui::Panel::top("zalor-contacts-header")
        .exact_size(header)
        .frame(
            egui::Frame::new()
                .fill(p.surface)
                .inner_margin(egui::Margin::symmetric(pad::XL, 0)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    egui::RichText::new(icon)
                        .size(crate::theme::scaled(text::LARGE))
                        .color(p.text),
                );
                ui.label(
                    egui::RichText::new(title)
                        .font(theme::semibold(text::TITLE))
                        .color(p.text),
                );
            });
        });
    let frame = egui::Frame::new()
        .fill(p.page_bg)
        .inner_margin(egui::Margin {
            top: margin + margin / 2,
            ..egui::Margin::same(margin)
        });
    egui::CentralPanel::default()
        .frame(frame)
        .show(ui, |ui| body(ui, p));
}

/// The "…" button of a row and its menu of `(icon, label, destructive)` entries. Returns the index of
/// the entry chosen.
fn more_menu(ui: &mut Ui, menu: &[(&str, &str, bool)]) -> Option<usize> {
    let response = IconButton::new(icons::DOTS_THREE, t("common.more")).show(ui);
    let mut chosen = None;
    egui::Popup::menu(&response)
        .align(egui::RectAlign::BOTTOM_END)
        .show(|ui| {
            ui.set_min_width(160.0);
            crate::components::menu_body(ui, |ui| {
                for (i, &(icon, label, danger)) in menu.iter().enumerate() {
                    let entry = if danger {
                        crate::components::menu::danger(ui, icon, label)
                    } else {
                        crate::components::menu::entry(ui, icon, label)
                    };
                    if entry.clicked() {
                        chosen = Some(i);
                        ui.close();
                    }
                }
            });
        });
    chosen
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod grouping_tests {
    use super::*;
    use zalor_model::{Account, ClientEvent};

    #[test]
    fn friends_group_by_folded_first_letter() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let person = |id: &str, name: &str| Profile {
            user_id: UserId::new(id),
            display_name: name.into(),
            avatar_url: None,
        };
        s.apply(ClientEvent::ProfilesLoaded(vec![
            person("1", "Đức"),
            person("2", "an"),
            person("3", "Ánh"),
            person("4", "Bình"),
            person("5", "123"),
            person("me", "Tôi"),
        ]));
        let groups: Vec<(char, Vec<&str>)> = grouped(&s, "")
            .into_iter()
            .map(|(l, g)| (l, g.iter().map(|p| p.display_name.as_str()).collect()))
            .collect();
        assert_eq!(
            groups,
            [
                ('#', vec!["123"]),
                ('A', vec!["an", "Ánh"]),
                ('B', vec!["Bình"]),
                ('D', vec!["Đức"]),
            ]
        );
        assert_eq!(grouped(&s, "binh").len(), 1);
    }
}
