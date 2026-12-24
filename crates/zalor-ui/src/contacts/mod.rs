//! The contacts screen (docs/ui-reference.md §2 S7, §5 step 12; docs/re/contacts.md §7): a nav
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
pub(crate) use pages::button;
mod profile;
pub(crate) mod strip;

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, ScrollArea, Sense, Ui, vec2};
use zalor_model::text::{fold_vietnamese, matches_search};
use zalor_model::{ConvId, Profile, State, UserId, direct_conv_id};

use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::{avatar, chat_list, icons, theme};

pub(crate) const ROW_HEIGHT: f32 = 72.0;
/// Nav rows are 60 px apart; the highlight is 56 tall inside that.
const NAV_ROW: f32 = 60.0;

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
}

impl ContactsTab {
    const ALL: [Self; 8] = [
        Self::Friends,
        Self::Groups,
        Self::Requests,
        Self::Invitations,
        Self::Birthdays,
        Self::Blocked,
        Self::Find,
        Self::Official,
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
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Friends => icons::USER,
            Self::Groups => icons::USERS_THREE,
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
    }
);

#[derive(Default)]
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
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(8.0);
        for tab in ContactsTab::ALL {
            let badge = match tab {
                ContactsTab::Requests => state.contacts().unseen_count(),
                ContactsTab::Invitations => state.contacts().invites_count(),
                _ => 0,
            };
            if nav_row(ui, tab.icon(), tab.label(), tab == self.tab, badge).clicked() {
                self.tab = tab;
            }
        }
    }

    /// The nav column's entries as a row of icons, for windows that do not draw the column.
    pub fn tabs(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for tab in ContactsTab::ALL {
                let waiting = match tab {
                    ContactsTab::Requests => state.contacts().unseen_count(),
                    ContactsTab::Invitations => state.contacts().invites_count(),
                    _ => 0,
                };
                let mut label = egui::RichText::new(tab.icon()).size(20.0);
                if waiting > 0 {
                    label = label.color(theme::palette(ui).badge);
                }
                let tile = egui::Button::selectable(tab == self.tab, label)
                    .min_size(egui::vec2(40.0, 36.0));
                if ui.add(tile).on_hover_text(tab.label()).clicked() {
                    self.tab = tab;
                }
            }
        });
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
            ContactsTab::Birthdays => pages::birthdays(ui, state, &mut actions),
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
                    .font(theme::semibold(14.0))
                    .color(p.text),
            );
            ui.add_space(20.0);
            card(ui, |ui| {
                search_field(ui, "zalor-contacts-search", t("chats.search"), search);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    crate::settings_ui::dropdown(ui, "zalor-friends-sort", order.label(), |ui| {
                        for option in [FriendOrder::NameAz, FriendOrder::NameZa] {
                            ui.selectable_value(order, option, option.label());
                        }
                    });
                    let shown = filter.label(state);
                    crate::settings_ui::dropdown(ui, "zalor-friends-filter", &shown, |ui| {
                        let all = [FriendFilter::All, FriendFilter::Business]
                            .into_iter()
                            .chain(state.labels().iter().map(|l| FriendFilter::Label(l.id)));
                        for option in all {
                            ui.selectable_value(filter, option, option.label(state));
                        }
                    });
                });
                ui.add_space(12.0);
                if search.is_empty() {
                    pages::online_strip(ui, state, actions);
                }
                if groups.is_empty() {
                    empty(
                        ui,
                        if search.is_empty() && *filter == FriendFilter::All {
                            t("contacts.none_loaded")
                        } else {
                            t("common.no_matches")
                        },
                    );
                    return;
                }
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (letter, people) in &groups {
                        // A 32 px heading: its text 12 px from the top, 20 above the first row.
                        let (heading, _) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                        ui.painter().text(
                            heading.min + vec2(0.0, 12.0),
                            Align2::LEFT_CENTER,
                            letter,
                            theme::semibold(14.0),
                            p.text,
                        );
                        for person in people {
                            let subtitle = state
                                .contacts()
                                .is_blocked(&person.user_id)
                                .then(|| t("contacts.blocked_tag").to_owned());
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
                                    tf(key, &[("name", &l.display_name())])
                                })
                                .collect();
                            let mut menu = vec![
                                MenuItem::new(t("contacts.profile")),
                                MenuItem::new(if blocked {
                                    t("contacts.unblock")
                                } else {
                                    t("profile.block")
                                })
                                .danger(!blocked),
                                MenuItem::new(if feed {
                                    t("profile.show_diary")
                                } else {
                                    t("profile.hide_diary")
                                }),
                            ];
                            menu.extend(labels.iter().map(|l| MenuItem::new(l)));
                            let event = Row {
                                id: person.user_id.as_str(),
                                name: &person.display_name,
                                avatar_url: person.avatar_url.as_deref(),
                                subtitle,
                                buttons: &[],
                                menu: &menu,
                            }
                            .show(ui, state);
                            match event {
                                RowEvent::Row => actions.push(ContactsAction::Message {
                                    user: person.user_id.clone(),
                                    name: person.display_name.clone(),
                                    avatar: person.avatar_url.clone(),
                                }),
                                RowEvent::Menu(0) => {
                                    actions.push(ContactsAction::Profile(person.user_id.clone()));
                                }
                                RowEvent::Menu(1) => {
                                    let user = person.user_id.clone();
                                    actions.push(if blocked {
                                        ContactsAction::Unblock(user)
                                    } else {
                                        ContactsAction::Block(user)
                                    });
                                }
                                RowEvent::Menu(2) => actions.push(ContactsAction::FeedBlock {
                                    user: person.user_id.clone(),
                                    blocked: !feed,
                                }),
                                RowEvent::Menu(i) => {
                                    if let Some(l) = state.labels().get(i - 3) {
                                        actions.push(ContactsAction::Label {
                                            conv,
                                            label: (on != Some(l.id)).then_some(l.id),
                                        });
                                    }
                                }
                                RowEvent::Button(_) | RowEvent::None => {}
                            }
                        }
                    }
                });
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
            };
            core.dispatch_all(command);
        }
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

fn nav_row(ui: &mut Ui, icon: &str, label: &str, active: bool, badge: usize) -> egui::Response {
    let p = theme::palette(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), NAV_ROW), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let highlight = rect.shrink2(vec2(0.0, 2.0));
    if active {
        ui.painter()
            .rect_filled(highlight, CornerRadius::same(4), p.row_selected);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(highlight, CornerRadius::same(4), p.row_hover);
    }
    // Dark regular text on every row; the fill alone marks the selected one.
    ui.painter().text(
        Pos2::new(highlight.min.x + 26.0, rect.center().y),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(18.0),
        p.text,
    );
    ui.painter().text(
        Pos2::new(highlight.min.x + 50.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::regular(14.0),
        p.text,
    );
    if badge > 0 {
        chat_list::paint_badge(
            ui.painter(),
            p,
            u32::try_from(badge).unwrap_or(u32::MAX),
            Pos2::new(highlight.max.x - 14.0, rect.center().y),
            false,
        );
    }
    response
}

/// The page frame: the 64 px header with `icon` and `title`, and the body on the page
/// background.
pub(crate) fn page(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    body: impl FnOnce(&mut Ui, &'static theme::Palette),
) {
    let p = theme::palette(ui);
    egui::Panel::top("zalor-contacts-header")
        .exact_size(64.0)
        .frame(
            egui::Frame::new()
                .fill(p.surface)
                .inner_margin(egui::Margin::symmetric(16, 0)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(egui::RichText::new(icon).size(20.0).color(p.text));
                ui.label(
                    egui::RichText::new(title)
                        .font(theme::semibold(16.0))
                        .color(p.text),
                );
            });
        });
    let frame = egui::Frame::new()
        .fill(p.page_bg)
        .inner_margin(egui::Margin {
            top: 24,
            ..egui::Margin::same(16)
        });
    egui::CentralPanel::default()
        .frame(frame)
        .show(ui, |ui| body(ui, p));
}

/// The white card the lists sit in.
pub(crate) fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui);
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(ui.available_height());
            body(ui);
        });
}

/// A white search field with a 1 px border and a 4 px radius, a magnifier and a clear button.
pub(crate) fn search_field(
    ui: &mut Ui,
    id: &str,
    hint: &str,
    search: &mut String,
) -> egui::Response {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(4),
        p.surface,
        egui::Stroke::new(
            1.0,
            if ui.visuals().dark_mode {
                p.divider
            } else {
                Color32::from_rgb(0xf1, 0xf2, 0xf4)
            },
        ),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        Pos2::new(rect.min.x + 14.0, rect.center().y),
        Align2::CENTER_CENTER,
        icons::MAGNIFYING_GLASS,
        FontId::proportional(14.0),
        p.text_secondary,
    );
    let clear = !search.is_empty();
    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.min.x + 30.0, rect.min.y),
        Pos2::new(rect.max.x - if clear { 30.0 } else { 10.0 }, rect.max.y),
    );
    let field = ui.put(
        edit_rect,
        egui::TextEdit::singleline(search)
            .id_salt(id)
            .hint_text(hint)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .min_size(edit_rect.size())
            .align(Align2::LEFT_CENTER)
            .font(theme::regular(13.0))
            .desired_width(edit_rect.width()),
    );
    crate::keyboard::set(&field, crate::keyboard::Kind::Search);
    if clear {
        let x_rect = Rect::from_center_size(
            Pos2::new(rect.max.x - 16.0, rect.center().y),
            vec2(20.0, 20.0),
        );
        let response = ui
            .interact(x_rect, ui.scope_id().with((id, "clear")), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(t("chats.clear"));
        ui.painter().text(
            x_rect.center(),
            Align2::CENTER_CENTER,
            icons::X,
            FontId::proportional(14.0),
            if response.hovered() {
                p.text
            } else {
                p.text_secondary
            },
        );
        if response.clicked() {
            search.clear();
        }
    }
    field
}

pub(crate) fn empty(ui: &mut Ui, text: &str) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.weak(text);
    });
}

/// A section title inside a card: "Requests received (2)".
pub(crate) fn section_title(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui);
    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(text)
            .font(theme::semibold(14.0))
            .color(p.text),
    );
}

/// One text button of a [`Row`].
#[derive(Clone, Copy)]
pub(crate) struct Button {
    pub label: &'static str,
    pub primary: bool,
    pub enabled: bool,
}

impl Button {
    pub const fn new(label: &'static str, primary: bool) -> Self {
        Self {
            label,
            primary,
            enabled: true,
        }
    }

    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// One entry of a [`Row`]'s "…" menu.
#[derive(Clone, Copy)]
pub(crate) struct MenuItem<'a> {
    pub label: &'a str,
    pub danger: bool,
}

impl<'a> MenuItem<'a> {
    pub const fn new(label: &'a str) -> Self {
        Self {
            label,
            danger: false,
        }
    }

    pub const fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }
}

/// What a [`Row`] saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowEvent {
    None,
    /// The row itself was clicked.
    Row,
    /// The button at this index (as given) was clicked.
    Button(usize),
    /// The "…" menu's entry at this index (as given) was chosen.
    Menu(usize),
}

/// A 72 px list row: avatar, name, an optional second line and buttons on the right.
pub(crate) struct Row<'a> {
    /// A stable id for the row (a user id, a conversation id).
    pub id: &'a str,
    pub name: &'a str,
    pub avatar_url: Option<&'a str>,
    pub subtitle: Option<String>,
    pub buttons: &'a [Button],
    /// Entries of a "…" icon menu at the right edge (after the buttons); none draws no "…".
    pub menu: &'a [MenuItem<'a>],
}

impl Row<'_> {
    pub fn show(&self, ui: &mut Ui, state: &State) -> RowEvent {
        self.show_with(ui, |ui, center| {
            avatar::show(
                ui,
                state,
                center,
                48.0,
                (self.name, self.id),
                self.avatar_url,
            );
        })
    }

    /// [`Self::show`] with a custom avatar painter (a group's cluster).
    pub fn show_with(&self, ui: &mut Ui, paint_avatar: impl FnOnce(&Ui, Pos2)) -> RowEvent {
        let p = theme::palette(ui);
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return RowEvent::None;
        }
        let row_id = ui.scope_id().with(("contacts-row", self.id, self.name));
        let row = ui
            .interact(rect, row_id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if row.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.row_hover);
        }
        paint_avatar(ui, Pos2::new(rect.min.x + 8.0 + 24.0, rect.center().y));

        // The "…" menu, then the buttons, right to left.
        let mut right = rect.max.x - 8.0;
        let mut pressed = None;
        let mut chosen = None;
        if !self.menu.is_empty() {
            let (left, pick) = more_menu(ui, row_id, rect.max.x - 8.0, rect.center().y, self.menu);
            right = left - 8.0;
            chosen = pick;
        }
        for (i, button) in self.buttons.iter().enumerate().rev() {
            let (fill, text) = if button.primary && button.enabled {
                (p.primary, p.on_primary)
            } else {
                (p.input_bg, p.text)
            };
            let text = if button.enabled {
                text
            } else {
                p.text_secondary
            };
            let galley =
                ui.painter()
                    .layout_no_wrap(button.label.to_owned(), theme::semibold(13.0), text);
            let size = vec2(galley.size().x + 24.0, 30.0);
            let rect = Rect::from_min_size(
                Pos2::new(right - size.x, rect.center().y - size.y / 2.0),
                size,
            );
            let sense = if button.enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let response = ui.interact(rect, row_id.with(("button", i)), sense);
            let fill = if response.hovered() && button.enabled && !button.primary {
                p.row_selected
            } else {
                fill
            };
            ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
            ui.painter().galley(
                rect.center() - galley.size() / 2.0,
                galley,
                Color32::PLACEHOLDER,
            );
            if response.hovered() && button.enabled {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                pressed = Some(i);
            }
            right = rect.min.x - 8.0;
        }

        self.paint_text(ui, rect, right);
        match (pressed, chosen) {
            (Some(i), _) => RowEvent::Button(i),
            (None, Some(i)) => RowEvent::Menu(i),
            (None, None) if row.clicked() => RowEvent::Row,
            (None, None) => RowEvent::None,
        }
    }

    /// The name (15 px semibold) and the optional second line, left of `right`.
    fn paint_text(&self, ui: &Ui, rect: Rect, right: f32) {
        let p = theme::palette(ui);
        let text_left = rect.min.x + 68.0;
        let width = (right - text_left).max(40.0);
        let line = |text: String, font: FontId, color: Color32| {
            let mut job = crate::emoji_art::single_line(&text, font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            ui.painter().layout_job(job)
        };
        let name = line(self.name.to_owned(), theme::semibold(15.0), p.text);
        let sub = self
            .subtitle
            .as_ref()
            .map(|s| line(s.clone(), theme::regular(13.0), p.text_secondary));
        let total = name.size().y + sub.as_ref().map_or(0.0, |s| s.size().y + 2.0);
        let mut y = rect.center().y - total / 2.0;
        let name_h = name.size().y;
        crate::emoji_art::paint_galley(ui.painter(), Pos2::new(text_left, y), &name, p.text);
        y += name_h + 2.0;
        if let Some(sub) = sub {
            crate::emoji_art::paint_galley(
                ui.painter(),
                Pos2::new(text_left, y),
                &sub,
                p.text_secondary,
            );
        }
    }
}

/// The "…" icon at the right edge of a row (its right edge at `right`, centred on `y`) and its
/// menu. Returns the icon's left edge and the entry chosen, if any.
fn more_menu(
    ui: &mut Ui,
    row_id: egui::Id,
    right: f32,
    y: f32,
    menu: &[MenuItem<'_>],
) -> (f32, Option<usize>) {
    let p = theme::palette(ui);
    let more = Rect::from_center_size(Pos2::new(right - 16.0 - 8.0, y), vec2(32.0, 32.0));
    let response = ui
        .interact(more, row_id.with("more"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("common.more"));
    if response.hovered() {
        ui.painter()
            .rect_filled(more, CornerRadius::same(4), p.row_selected);
    }
    ui.painter().text(
        more.center(),
        Align2::CENTER_CENTER,
        icons::DOTS_THREE,
        FontId::proportional(22.0),
        p.text,
    );
    let mut chosen = None;
    egui::Popup::menu(&response)
        .align(egui::RectAlign::BOTTOM_END)
        .show(|ui| {
            ui.set_min_width(160.0);
            for (i, item) in menu.iter().enumerate() {
                let color = if item.danger { p.error } else { p.text };
                let button = egui::Button::new(egui::RichText::new(item.label).color(color))
                    .frame(false)
                    .min_size(vec2(ui.available_width(), 28.0));
                if ui.add(button).clicked() {
                    chosen = Some(i);
                    ui.close();
                }
            }
        });
    (more.min.x, chosen)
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
