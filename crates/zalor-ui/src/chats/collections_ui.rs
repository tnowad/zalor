//! The Collections dialog ([`zalor_model::organizer::collections`]): the list of collections,
//! the messages of one with a search, and "Add to collection".

use egui::{Context, Id, Ui};
use zalor_model::organizer::collections::{Collection, MAX_NAME};
use zalor_model::starred::StarredMessage;
use zalor_model::text::matches_search;
use zalor_model::{ConvId, MsgId, State};

use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::{pad, space};
use crate::{icons, modal, theme};

const WIDTH: f32 = 420.0;

/// What the dialog shows.
enum View {
    List,
    One(u64),
    /// Choosing where a message goes.
    Add(Box<StarredMessage>),
}

#[derive(Default)]
pub struct CollectionsUi {
    view: Option<View>,
    /// The name being typed: a new collection's, or the open one's while renaming.
    name: String,
    renaming: bool,
    deleting: Option<u64>,
    search: String,
    /// The message picked was in the chosen collection already.
    already: bool,
}

/// What a frame of the body asked for.
enum Act {
    Open(u64),
    Back,
    Create,
    Rename(u64),
    Ask(u64),
    AddTo(u64),
    Remove(u64, ConvId, MsgId),
    Jump(ConvId, MsgId),
}

/// Whether the message of `item` may still be copied: it is in its chat and not recalled, or
/// it is starred (a star goes with its message).
fn still_there(state: &State, item: &StarredMessage) -> bool {
    state
        .messages(&item.conv)
        .and_then(|w| w.by_server_id(&item.server_id))
        .map_or_else(
            || state.is_starred(&item.conv, &item.server_id),
            |m| m.body != zalor_model::MessageBody::Recalled,
        )
}

/// The messages of `collection` that may be shown and match `query` (text or sender). A hidden
/// chat's messages stay with it.
/// Who said it and when, and that it came from an encrypted chat.
fn title(state: &State, item: &StarredMessage) -> String {
    let title = format!(
        "{} - {}",
        state.display_name(&item.sender),
        crate::starred_list::sent_label(item.ts)
    );
    if item.encrypted {
        format!("{title} \u{b7} {}", t("e2ee.collected"))
    } else {
        title
    }
}

fn matching<'a>(
    state: &'a State,
    collection: &'a Collection,
    query: &'a str,
) -> impl Iterator<Item = &'a StarredMessage> {
    let query = query.trim();
    collection.items.iter().filter(move |item| {
        !state.is_hidden(&item.conv)
            && (query.is_empty()
                || matches_search(&crate::system_line::body_line(&item.body), query)
                || matches_search(state.display_name(&item.sender), query))
    })
}

impl CollectionsUi {
    pub fn open(&mut self) {
        *self = Self {
            view: Some(View::List),
            ..Self::default()
        };
    }

    /// Asks which collection `item` goes to.
    pub fn add(&mut self, item: StarredMessage) {
        *self = Self {
            view: Some(View::Add(Box::new(item))),
            ..Self::default()
        };
    }

    /// Draws the dialog. Returns the message to jump to.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) -> Option<(ConvId, MsgId)> {
        self.view.as_ref()?;
        if let Some(id) = self.deleting {
            self.confirm_delete(ctx, core, id);
            return None;
        }
        let title = match &self.view {
            Some(View::Add(_)) => t("collections.add"),
            Some(View::One(id)) => core
                .state()
                .organizer()
                .collections
                .get(*id)
                .map_or(t("collections.title"), |c| c.name.as_str()),
            _ => t("collections.title"),
        }
        .to_owned();
        let (act, closed) = modal::show(ctx, "zalor-collections", &title, WIDTH, true, |ui| {
            egui::Frame::new()
                .inner_margin(pad::XL)
                .show(ui, |ui| self.body(ui, core.state()))
                .inner
        });
        if closed {
            self.view = None;
            return None;
        }
        self.act(core, act?)
    }

    fn act(&mut self, core: &mut ModelCore, act: Act) -> Option<(ConvId, MsgId)> {
        match act {
            Act::Open(id) => {
                self.view = Some(View::One(id));
                self.search.clear();
                self.renaming = false;
            }
            Act::Back => {
                self.view = Some(View::List);
                self.name.clear();
                self.renaming = false;
            }
            Act::Create => {
                let name = std::mem::take(&mut self.name);
                core.state_mut()
                    .organize(|o| o.collections.create(&name).is_some());
            }
            Act::Rename(id) => {
                if self.renaming {
                    let name = std::mem::take(&mut self.name);
                    core.state_mut()
                        .organize(|o| o.collections.rename(id, &name));
                } else if let Some(c) = core.state().organizer().collections.get(id) {
                    self.name.clone_from(&c.name);
                }
                self.renaming = !self.renaming;
            }
            Act::Ask(id) => self.deleting = Some(id),
            Act::AddTo(id) => {
                let Some(View::Add(item)) = &self.view else {
                    return None;
                };
                let item = (**item).clone();
                if !still_there(core.state(), &item) {
                    // Recalled or deleted while the dialog was open.
                    self.view = None;
                } else if core.state_mut().organize(|o| o.collections.add(id, item)) {
                    self.view = None;
                } else {
                    self.already = true;
                }
            }
            Act::Remove(id, conv, msg) => {
                core.state_mut()
                    .organize(|o| o.collections.remove(id, &conv, &msg));
            }
            Act::Jump(conv, msg) => {
                self.view = None;
                return Some((conv, msg));
            }
        }
        None
    }

    fn confirm_delete(&mut self, ctx: &Context, core: &mut ModelCore, id: u64) {
        let Some(name) = core
            .state()
            .organizer()
            .collections
            .get(id)
            .map(|c| c.name.clone())
        else {
            self.deleting = None;
            return;
        };
        let (choice, ()) = ConfirmDialog::new(
            "zalor-collection-delete",
            t("collections.delete"),
            t("common.delete"),
        )
        .danger()
        .show(ctx, |ui| {
            ui.label(tf("collections.delete_body", &[("name", &name)]));
        });
        if choice == Some(Choice::Confirm) {
            core.state_mut().organize(|o| o.collections.delete(id));
            self.view = Some(View::List);
        }
        if choice.is_some() {
            self.deleting = None;
        }
    }

    fn body(&mut self, ui: &mut Ui, state: &State) -> Option<Act> {
        match &self.view {
            Some(View::One(id)) => {
                let id = *id;
                match state.organizer().collections.get(id) {
                    Some(c) => self.one(ui, state, c),
                    None => Some(Act::Back),
                }
            }
            _ => self.list(ui, state),
        }
    }

    /// The name field with its button, for a new collection or a new name.
    fn name_row(&mut self, ui: &mut Ui, button: &str) -> bool {
        let field = TextField::new("zalor-collection-name", &mut self.name)
            .hint(t("collections.name"))
            .char_limit(MAX_NAME)
            .show(ui);
        let entered = crate::components::text_field::entered(ui, &field);
        ui.add_space(space::S);
        let ready = !self.name.trim().is_empty();
        let pressed = Button::secondary(button).enabled(ready).show(ui).clicked();
        ready && (pressed || entered)
    }

    fn list(&mut self, ui: &mut Ui, state: &State) -> Option<Act> {
        let adding = matches!(self.view, Some(View::Add(_)));
        let p = theme::palette(ui);
        ui.add(
            egui::Label::new(egui::RichText::new(t("collections.local")).color(p.text_secondary))
                .wrap(),
        );
        ui.add_space(space::S);
        let mut act = None;
        let all = state.organizer().collections.all();
        if all.is_empty() {
            EmptyState::new(t("collections.empty")).compact().show(ui);
        }
        for c in all {
            let shown = matching(state, c, "").count();
            let count = tf("collections.count", &[("count", &shown.to_string())]);
            let row = ListRow::new(Id::NULL.with(("zalor-collection", c.id)), &c.name)
                .subtitle(&count)
                .icon(icons::FOLDER);
            if row.show(ui).clicked() {
                act = Some(if adding {
                    Act::AddTo(c.id)
                } else {
                    Act::Open(c.id)
                });
            }
        }
        if self.already {
            ui.label(egui::RichText::new(t("collections.added")).color(p.text_secondary));
        }
        ui.add_space(space::M);
        if self.name_row(ui, t("collections.create")) {
            act = Some(Act::Create);
        }
        act
    }

    fn one(&mut self, ui: &mut Ui, state: &State, collection: &Collection) -> Option<Act> {
        let id = collection.id;
        let mut act = None;
        ui.horizontal_wrapped(|ui| {
            if Button::text(t("collections.all")).show(ui).clicked() {
                act = Some(Act::Back);
            }
            if Button::text(t("collections.rename")).show(ui).clicked() {
                act = Some(Act::Rename(id));
            }
            if Button::text(t("collections.delete")).show(ui).clicked() {
                act = Some(Act::Ask(id));
            }
        });
        if self.renaming {
            if self.name_row(ui, t("collections.rename")) {
                act = Some(Act::Rename(id));
            }
            ui.add_space(space::S);
        }
        TextField::search("zalor-collection-search", &mut self.search)
            .hint(t("collections.search"))
            .clearable()
            .show(ui);
        ui.add_space(space::S);
        let mut any = false;
        for item in matching(state, collection, &self.search) {
            any = true;
            let title = title(state, item);
            let line = crate::system_line::body_line(&item.body);
            let row_id =
                Id::NULL.with(("zalor-collected", id, item.conv.as_str(), &item.server_id));
            let row = ListRow::new(row_id, &title).subtitle(&line);
            let mut removed = false;
            let response = row.show_with(ui, |ui| {
                removed = IconButton::new(icons::X, t("collections.remove"))
                    .show(ui)
                    .clicked();
            });
            if removed {
                act = Some(Act::Remove(id, item.conv.clone(), item.server_id.clone()));
            } else if response.clicked() {
                act = Some(Act::Jump(item.conv.clone(), item.server_id.clone()));
            }
        }
        if !any {
            let empty = if self.search.trim().is_empty() {
                "collections.empty_items"
            } else {
                "collections.no_match"
            };
            EmptyState::new(t(empty)).compact().show(ui);
        }
        act
    }
}

#[cfg(test)]
#[path = "collections_ui_tests.rs"]
mod tests;

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_collections_fit() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut collections = CollectionsUi {
            view: Some(View::List),
            ..CollectionsUi::default()
        };
        fits_a_finger("zalor-collections", |ui| {
            collections.show(ui.ctx(), &mut core);
        });
    }

    #[test]
    fn deleting_a_collection_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut collections = CollectionsUi::default();
        let mut id = 0;
        core.state_mut().organize(|o| {
            id = o
                .collections
                .create(crate::test_support::LONG)
                .expect("made");
            true
        });
        fits_a_finger("zalor-collection-delete", |ui| {
            collections.confirm_delete(ui.ctx(), &mut core, id);
        });
    }
}
