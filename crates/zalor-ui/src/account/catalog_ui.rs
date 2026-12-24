//! The account's own product catalogs, to look at: a tab per catalog, the products under it.
//! Creating and editing them stays on the phone.

use crate::components::empty_state::EmptyState;
use crate::components::{loading, tabs};
use crate::tokens::{pad, size, space};
use egui::{Context, Id, ScrollArea, Ui};
use zalor_model::{Fetched, Product, State};

use crate::components::scroll::finger_scroll;
use crate::i18n::t;
use crate::model::ModelCore;
use crate::{icons, media, modal, theme};

const BUS: &str = "zalor-catalog";
const PHOTO: f32 = 64.0;

/// Asks [`CatalogUi`] to open.
pub(crate) fn request(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(BUS), true));
}

#[derive(Default)]
pub(crate) struct CatalogUi {
    open: bool,
    selected: Option<String>,
}

fn product(ui: &mut Ui, state: &State, item: &Product) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(PHOTO), egui::Sense::hover());
        match item
            .photos
            .first()
            .and_then(|url| media::texture(ui, state, url))
        {
            Some(texture) => crate::message_parts::paint_cover(ui, &texture, rect, 6.0),
            None => crate::message_parts::placeholder(ui, rect, icons::IMAGE, 6),
        }
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(&item.name).font(theme::semibold(size::ICON_SMALL)));
            if !item.price.is_empty() {
                let price = format!("{} {}", item.price, item.currency);
                ui.label(egui::RichText::new(price.trim()).color(p.primary));
            }
            if !item.description.is_empty() {
                let text = egui::RichText::new(&item.description).color(p.text_secondary);
                ui.add(egui::Label::new(text).wrap());
            }
        });
    });
}

impl CatalogUi {
    /// Call every frame.
    pub(crate) fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::NULL.with(BUS)))
            .is_some()
        {
            self.open = true;
            self.selected = None;
            let command = core.state_mut().request_catalogs();
            core.dispatch_all(command);
        }
        if !self.open || core.state().account().is_none() {
            self.open = false;
            return;
        }
        if self.selected.is_none()
            && let Some(Fetched::Ready(list)) = core.state().catalogs().list()
        {
            self.selected = list.first().map(|c| c.id.clone());
        }
        if let Some(id) = self.selected.clone()
            && core.state().catalogs().products(&id).is_none()
        {
            let command = core.state_mut().request_catalog_products(&id);
            core.dispatch_all(command);
        }
        let state = core.state();
        let selected = &mut self.selected;
        let ((), closed) = modal::show(ctx, "catalogs", t("catalog.title"), 460.0, true, |ui| {
            egui::Frame::new()
                .inner_margin(pad::XL)
                .show(ui, |ui| match state.catalogs().list() {
                    None | Some(Fetched::Loading) => loading::show(ui, None),
                    Some(Fetched::Failed) => EmptyState::new(t("catalog.failed")).show(ui),
                    Some(Fetched::Ready(list)) if list.is_empty() => {
                        EmptyState::new(t("catalog.empty")).show(ui);
                    }
                    Some(Fetched::Ready(list)) => {
                        let tabs: Vec<(usize, &str)> = list
                            .iter()
                            .map(|c| {
                                if c.name.is_empty() {
                                    t("catalog.default")
                                } else {
                                    &c.name
                                }
                            })
                            .enumerate()
                            .collect();
                        let at = |id: &str| list.iter().position(|c| c.id == id);
                        let mut on = selected.as_deref().and_then(at).unwrap_or(usize::MAX);
                        if tabs::show_wrapped(ui, "catalog-tabs", &tabs, &mut on) {
                            *selected = list.get(on).map(|c| c.id.clone());
                        }
                        ui.separator();
                        let items = selected
                            .as_deref()
                            .and_then(|id| state.catalogs().products(id));
                        let scrolled =
                            ScrollArea::vertical()
                                .max_height(360.0)
                                .show(ui, |ui| match items {
                                    None | Some(Fetched::Loading) => loading::show(ui, None),
                                    Some(Fetched::Failed) => {
                                        EmptyState::new(t("catalog.failed")).show(ui);
                                    }
                                    Some(Fetched::Ready(items)) if items.is_empty() => {
                                        EmptyState::new(t("catalog.no_products")).show(ui);
                                    }
                                    Some(Fetched::Ready(items)) => {
                                        for item in items {
                                            product(ui, state, item);
                                            ui.add_space(space::M);
                                        }
                                    }
                                });
                        finger_scroll(ui, &scrolled);
                    }
                });
        });
        if closed {
            self.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::{Account, ClientEvent, Command, State, UserId};

    use super::*;

    #[test]
    fn asks_for_the_list_once_and_keeps_the_answer() {
        let mut state = State::default();
        assert!(state.request_catalogs().is_none(), "signed out");
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(matches!(
            state.request_catalogs(),
            Some(Command::Catalog(_))
        ));
        assert!(state.request_catalogs().is_none(), "still loading");
        state.apply(ClientEvent::Catalog(zalor_model::CatalogEvent::Listed(
            None,
        )));
        assert_eq!(state.catalogs().list(), Some(&Fetched::Failed));
    }

    #[test]
    fn the_catalogs_fit_a_finger() {
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let mut core = model.lock();
        let catalog = |id: &str, name: &str| zalor_model::Catalog {
            id: id.into(),
            name: name.into(),
        };
        core.state_mut()
            .apply(ClientEvent::Catalog(zalor_model::CatalogEvent::Listed(
                Some(vec![
                    catalog("1", ""),
                    catalog("2", "Winter clothes and accessories"),
                ]),
            )));
        let mut ui_state = CatalogUi {
            open: true,
            selected: None,
        };
        crate::responsive_tests::fits_a_finger("catalogs", |ui| {
            ui_state.show(ui.ctx(), &mut core);
        });
    }
}
