//! The account's own product catalogs, to look at: a tab per catalog, the products under it.
//! Creating and editing them stays on the phone.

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
            ui.label(egui::RichText::new(&item.name).font(theme::semibold(14.0)));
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
                .inner_margin(16)
                .show(ui, |ui| match state.catalogs().list() {
                    None | Some(Fetched::Loading) => {
                        ui.spinner();
                    }
                    Some(Fetched::Failed) => {
                        ui.label(t("catalog.failed"));
                    }
                    Some(Fetched::Ready(list)) if list.is_empty() => {
                        ui.label(t("catalog.empty"));
                    }
                    Some(Fetched::Ready(list)) => {
                        ui.horizontal_wrapped(|ui| {
                            for c in list {
                                let name = if c.name.is_empty() {
                                    t("catalog.default")
                                } else {
                                    &c.name
                                };
                                let on = selected.as_ref() == Some(&c.id);
                                if ui.selectable_label(on, name).clicked() {
                                    *selected = Some(c.id.clone());
                                }
                            }
                        });
                        ui.separator();
                        let items = selected
                            .as_deref()
                            .and_then(|id| state.catalogs().products(id));
                        let scrolled =
                            ScrollArea::vertical()
                                .max_height(360.0)
                                .show(ui, |ui| match items {
                                    None | Some(Fetched::Loading) => {
                                        ui.spinner();
                                    }
                                    Some(Fetched::Failed) => {
                                        ui.label(t("catalog.failed"));
                                    }
                                    Some(Fetched::Ready(items)) if items.is_empty() => {
                                        ui.label(t("catalog.no_products"));
                                    }
                                    Some(Fetched::Ready(items)) => {
                                        for item in items {
                                            product(ui, state, item);
                                            ui.add_space(8.0);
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
}
