//! The command palette (Ctrl/Cmd+K): jump to a chat, a person, a settings page or an action by
//! typing a few letters, with or without the Vietnamese accents. What was used last and the
//! newest chats come first. Hidden chats are never listed.

use std::collections::HashSet;

use egui::{Context, Key, Modifiers, Ui};
use zalor_model::search::Query;
use zalor_model::{ConvId, ConversationKind, State, UserId, direct_conv_id};

use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::text_field::TextField;
use crate::dialogs::Page;
use crate::i18n::t;
use crate::keyboard::Kind;
use crate::rail::Section;
use crate::shortcuts::{self, Action};
use crate::tokens::space;

/// Rows listed at most.
const MAX: usize = 40;
/// Picks remembered as "recent".
const RECENT: usize = 12;
const WIDTH: f32 = 520.0;

/// What a row does.
#[derive(Clone, PartialEq, Eq)]
pub enum Pick {
    Chat(ConvId),
    /// A person with no chat yet.
    Person {
        user: UserId,
        name: String,
        avatar: Option<String>,
    },
    Action(Action),
    Section(Section),
    Settings(Page),
}

zalo_redact::redacted_debug!(
    enum Pick {
        Chat,
        Person,
        Action,
        Section,
        Settings,
    }
);

struct Item {
    title: String,
    /// What kind of thing it is, or the action's keys.
    detail: String,
    pick: Pick,
}

/// The actions offered.
const ACTIONS: &[Action] = &[
    Action::NewGroup,
    Action::OpenWindow,
    Action::FocusSearch,
    Action::CatchUp,
    Action::FilterUnread,
    Action::OpenFilters,
    Action::ToggleSidebar,
    Action::OpenSettings,
    Action::ShowShortcuts,
    Action::LockApp,
];

const SECTIONS: &[(Section, &str)] = &[
    (Section::Messages, "rail.messages"),
    (Section::Contacts, "rail.contacts"),
    (Section::Todo, "rail.todo"),
    (Section::Cloud, "rail.storage"),
    (Section::Gallery, "gal.title"),
    (Section::Starred, "rail.starred"),
];

pub(crate) const PAGES: &[(Page, &str)] = &[
    (Page::General, "settings.page_general"),
    (Page::Notifications, "settings.page_notifications"),
    (Page::Privacy, "settings.page_privacy"),
    (Page::Shortcuts, "settings.page_shortcuts"),
    (Page::Calls, "settings.page_calls"),
    (Page::Storage, "settings.page_storage"),
    (Page::Sync, "settings.page_sync"),
    (Page::Help, "settings.page_help"),
    (Page::About, "settings.page_about"),
];

#[derive(Default)]
pub struct Palette {
    open: bool,
    query: String,
    selected: usize,
    /// An input method is composing in the field: Enter and the arrows are its own.
    composing: bool,
    /// Just opened: the field takes the cursor.
    fresh: bool,
    /// The last picks, newest first.
    recent: Vec<Pick>,
    /// The rows, and the query and model they were made for.
    rows: Option<((String, u64), Vec<Item>)>,
}

/// How well `name` matches: [`Query::score`], or its words' first letters ("gd" for "Gia
/// đình").
fn score(query: &Query, raw: &str, name: &str) -> Option<u32> {
    query.score(name).or_else(|| {
        let initials: String = zalor_model::text::fold_vietnamese(name)
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .collect();
        let wanted = zalor_model::text::fold_vietnamese(raw.trim());
        (wanted.chars().count() > 1 && initials.starts_with(&wanted)).then_some(10)
    })
}

/// Every row for `raw`, best first: by match, then last used, then the order given (newest
/// chats first, then settings and actions, then other people).
#[expect(clippy::too_many_lines, reason = "one block per kind of row")]
fn rows(state: &State, raw: &str, recent: &[Pick], ctx: &Context) -> Vec<Item> {
    let query = Query::new(raw);
    let mut found: Vec<(u32, usize, Item)> = Vec::new();
    let mut add = |title: &str, detail: &dyn Fn() -> String, pick: Pick| {
        let rank = recent.iter().position(|r| *r == pick);
        let points = match &query {
            Some(q) => match score(q, raw, title) {
                Some(s) => s,
                None => return,
            },
            // Nothing typed: what was used, the chats, then what can be done.
            None if matches!(pick, Pick::Person { .. }) => return,
            None => 0,
        };
        let rank = rank.unwrap_or(RECENT + found.len());
        found.push((
            points,
            rank,
            Item {
                title: title.to_owned(),
                detail: detail(),
                pick,
            },
        ));
    };
    let mut with_chat: HashSet<&UserId> = HashSet::new();
    // Behind a list of hidden chats that is not known yet, no chat or person is named.
    let listed = !state.hidden_withheld();
    for c in state
        .conversations()
        .filter(|c| listed && !state.is_hidden(&c.id))
    {
        if let ConversationKind::Direct { peer } = &c.kind {
            with_chat.insert(peer);
        }
        let kind = if c.is_group() {
            "palette.group"
        } else {
            "palette.chat"
        };
        add(&c.name, &|| t(kind).to_owned(), Pick::Chat(c.id.clone()));
    }
    for &(section, key) in SECTIONS {
        add(
            t(key),
            &|| t("palette.go_to").to_owned(),
            Pick::Section(section),
        );
    }
    let android = cfg!(target_os = "android");
    for &action in ACTIONS.iter().filter(|a| shortcuts::offered(**a, android)) {
        add(
            shortcuts::label(action),
            &|| shortcuts::keys_text(ctx, action),
            Pick::Action(action),
        );
    }
    for &(page, key) in PAGES {
        add(
            t(key),
            &|| t("palette.settings").to_owned(),
            Pick::Settings(page),
        );
    }
    if query.is_some() {
        // Single settings, found by their own names, lead to their page.
        for (label, page) in crate::settings_search::matches(raw) {
            add(
                label,
                &|| t("palette.settings").to_owned(),
                Pick::Settings(page),
            );
        }
        for p in state.profiles().filter(|_| listed) {
            if with_chat.contains(&p.user_id)
                || state.is_hidden(&direct_conv_id(&p.user_id))
                || state.account().is_some_and(|a| a.user_id == p.user_id)
            {
                continue;
            }
            add(
                &p.display_name,
                &|| t("palette.person").to_owned(),
                Pick::Person {
                    user: p.user_id.clone(),
                    name: p.display_name.clone(),
                    avatar: p.avatar_url.clone(),
                },
            );
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut seen: Vec<&Pick> = Vec::new();
    let mut keep = Vec::new();
    for (i, (_, _, item)) in found.iter().enumerate() {
        if keep.len() < MAX && !seen.contains(&&item.pick) {
            seen.push(&item.pick);
            keep.push(i);
        }
    }
    let mut keep = keep.into_iter().peekable();
    found
        .into_iter()
        .enumerate()
        .filter_map(|(i, (_, _, item))| keep.next_if_eq(&i).map(|_| item))
        .collect()
}

impl Palette {
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open = true;
            self.fresh = true;
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.selected = 0;
        self.rows = None;
    }

    /// Draws the palette when open and returns what was picked, which closes it.
    pub fn show(&mut self, ctx: &Context, state: &State) -> Option<Pick> {
        if !self.open {
            return None;
        }
        let (mut up, mut down, mut enter) = (false, false, false);
        let composing = self.composing;
        ctx.input_mut(|i| {
            if composing {
                return;
            }
            up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
            down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
            enter = i.consume_key(Modifiers::NONE, Key::Enter);
        });
        let (picked, closed) = crate::modal::show(
            ctx,
            "zalor-palette",
            t("shortcuts.palette"),
            WIDTH,
            true,
            |ui| self.body(ui, state, up, down, enter),
        );
        if let Some(pick) = picked {
            self.recent.retain(|r| *r != pick);
            self.recent.insert(0, pick.clone());
            self.recent.truncate(RECENT);
            self.close();
            return Some(pick);
        }
        if closed {
            self.close();
        }
        None
    }

    fn body(
        &mut self,
        ui: &mut Ui,
        state: &State,
        up: bool,
        down: bool,
        enter: bool,
    ) -> Option<Pick> {
        let mut picked = None;
        egui::Frame::new()
            .inner_margin(crate::tokens::pad::L)
            .show(ui, |ui| {
                let field = TextField::search("zalor-palette-field", &mut self.query)
                    .hint(t("palette.hint"))
                    .kind(Kind::Search)
                    .show(ui);
                if std::mem::take(&mut self.fresh) || enter {
                    field.request_focus();
                }
                self.composing = egui::text_edit::TextEditState::load(ui.ctx(), field.id)
                    .is_some_and(|s| s.preedit().is_some());
            });
        let key = (self.query.clone(), state.changes());
        if self.rows.as_ref().is_none_or(|(k, _)| *k != key) {
            // Typing starts at the best match again; a model change keeps the place.
            if self.rows.as_ref().is_none_or(|(k, _)| k.0 != key.0) {
                self.selected = 0;
            }
            let found = rows(state, &self.query, &self.recent, ui.ctx());
            self.rows = Some((key, found));
        }
        let Some((_, rows)) = &self.rows else {
            return None;
        };
        if rows.is_empty() {
            EmptyState::new(t("common.no_matches")).show(ui);
            return None;
        }
        let last = rows.len() - 1;
        self.selected = self.selected.min(last);
        if down {
            self.selected = if self.selected == last {
                0
            } else {
                self.selected + 1
            };
        }
        if up {
            self.selected = self.selected.checked_sub(1).unwrap_or(last);
        }
        for (n, item) in rows.iter().enumerate() {
            // A settings page and one of its settings can share a name.
            let row = ListRow::new(egui::Id::unique(("palette", n)), &item.title)
                .note(Some(&item.detail))
                .selected(n == self.selected);
            let response = row.show(ui);
            // Enter takes the highlighted row: the one the keyboard is on.
            if response.gained_focus() {
                self.selected = n;
            }
            if (up || down) && n == self.selected {
                response.scroll_to_me(None);
            }
            if response.clicked() || (enter && n == self.selected) {
                picked = Some(item.pick.clone());
            }
        }
        ui.add_space(space::M);
        picked
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_palette_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut palette = Palette::default();
        palette.toggle();
        fits_a_finger("zalor-palette", |ui| {
            palette.show(ui.ctx(), core.state());
        });
    }
}
