//! The account's own product catalogs: a tab per catalog, the products under it, and the forms
//! to create, edit, copy, move and delete both ([`forms`]). Unverified against Zalo.

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::{loading, menu_body, tabs};
use crate::tokens::{pad, size, space};
use egui::{Context, Id, ScrollArea, Ui};
use std::collections::BTreeSet;
use zalor_model::catalog::{MAX_CATALOGS, MAX_PRODUCTS};
use zalor_model::{Catalog, CatalogCommand, Fetched, Product, State};

use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::{icons, media, modal, theme};

mod forms;
use forms::Form;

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
    /// The form in place of the list.
    form: Option<Form>,
    /// The products ticked, while picking several.
    picked: Option<BTreeSet<String>>,
}

/// What a frame of the list asked for.
enum Act {
    Open(Form),
    Send(CatalogCommand),
    Pick(bool),
}

fn title(catalog: &Catalog) -> &str {
    if catalog.name.is_empty() {
        t("catalog.default")
    } else {
        &catalog.name
    }
}

fn product(ui: &mut Ui, state: &State, item: &Product) {
    let p = theme::palette(ui);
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
}

/// One product with its checkbox (while picking) or its menu.
fn row(
    ui: &mut Ui,
    state: &State,
    catalog: &str,
    item: &Product,
    picked: Option<&mut BTreeSet<String>>,
) -> Option<Act> {
    let mut act = None;
    ui.horizontal(|ui| {
        if let Some(picked) = picked {
            let on = picked.contains(&item.id);
            let id = Id::NULL.with(("catalog-pick", &item.id));
            if Checkbox::new(id, on, "").show(ui).clicked() && !picked.remove(&item.id) {
                picked.insert(item.id.clone());
            }
        } else {
            let menu = IconButton::new(icons::DOTS_THREE, t("common.more")).show(ui);
            egui::Popup::menu(&menu).show(|ui| {
                menu_body(ui, |ui| {
                    if crate::components::menu::entry(
                        ui,
                        crate::icons::PENCIL_SIMPLE,
                        t("catalog.edit_product"),
                    )
                    .clicked()
                    {
                        act = Some(Act::Open(Form::edit(catalog, item)));
                        ui.close();
                    }
                    if crate::components::menu::entry(
                        ui,
                        crate::icons::PLUS,
                        t("catalog.duplicate"),
                    )
                    .clicked()
                    {
                        act = Some(Act::Send(CatalogCommand::Copy {
                            items: vec![item.clone()],
                            from: None,
                            to: catalog.to_owned(),
                        }));
                        ui.close();
                    }
                    if crate::components::menu::entry(
                        ui,
                        crate::icons::ARROW_BEND_UP_LEFT,
                        t("catalog.move"),
                    )
                    .clicked()
                    {
                        act = Some(Act::Open(Form::move_from(catalog, vec![item.clone()])));
                        ui.close();
                    }
                    if crate::components::menu::danger(
                        ui,
                        crate::icons::X,
                        t("catalog.delete_product"),
                    )
                    .clicked()
                    {
                        act = Some(Act::Open(Form::delete_products(
                            catalog,
                            vec![item.id.clone()],
                        )));
                        ui.close();
                    }
                });
            });
        }
        product(ui, state, item);
    });
    act
}

impl CatalogUi {
    /// Call every frame.
    pub(crate) fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::NULL.with(BUS)))
            .is_some()
        {
            *self = Self {
                open: true,
                ..Self::default()
            };
            let command = core.state_mut().request_catalogs();
            core.dispatch_all(command);
        }
        if !self.open || core.state().account().is_none() {
            self.open = false;
            return;
        }
        if core.state().catalogs().stale() {
            let command = core.state_mut().request_catalogs();
            core.dispatch_all(command);
            self.picked = None;
        }
        if let Some(Fetched::Ready(list)) = core.state().catalogs().list()
            && !list.iter().any(|c| Some(&c.id) == self.selected.as_ref())
        {
            self.selected = list.first().map(|c| c.id.clone());
        }
        if let Some(id) = self.selected.clone()
            && core.state().catalogs().products(&id).is_none()
        {
            let command = core.state_mut().request_catalog_products(&id);
            core.dispatch_all(command);
        }
        if let Some(form) = &mut self.form {
            let done = form.show(ctx, core.state());
            if let Some(done) = done {
                self.form = None;
                if let Some(command) = done.and_then(|c| core.state_mut().change_catalogs(c)) {
                    core.dispatch(command);
                }
            }
            return;
        }
        let state = core.state();
        let (act, closed) = modal::show(ctx, "catalogs", t("catalog.title"), 460.0, true, |ui| {
            egui::Frame::new()
                .inner_margin(pad::XL)
                .show(ui, |ui| self.body(ui, state))
                .inner
        });
        if closed {
            self.open = false;
        }
        match act {
            Some(Act::Open(form)) => self.form = Some(form),
            Some(Act::Send(command)) => {
                if let Some(command) = core.state_mut().change_catalogs(command) {
                    core.dispatch(command);
                }
            }
            Some(Act::Pick(on)) => self.picked = on.then(BTreeSet::new),
            None => {}
        }
    }

    fn body(&mut self, ui: &mut Ui, state: &State) -> Option<Act> {
        let list = match state.catalogs().list() {
            None | Some(Fetched::Loading) => {
                loading::show(ui, None);
                return None;
            }
            Some(Fetched::Failed) => {
                EmptyState::new(t("catalog.failed")).show(ui);
                return None;
            }
            Some(Fetched::Ready(list)) => list,
        };
        let mut act = None;
        let busy = state.catalogs().busy();
        if busy {
            loading::compact(ui, Some(t("catalog.saving")));
        }
        if state.catalogs().change_failed() {
            crate::components::note::error(ui, t("catalog.change_failed"));
        }
        let new_catalog = Button::secondary(t("catalog.new"))
            .enabled(!busy && list.len() < MAX_CATALOGS)
            .show(ui);
        if new_catalog.clicked() {
            act = Some(Act::Open(Form::name(None, "")));
        }
        if list.is_empty() {
            EmptyState::new(t("catalog.empty")).show(ui);
            return act;
        }
        ui.add_space(space::S);
        let tabs: Vec<(usize, &str)> = list.iter().map(title).enumerate().collect();
        let at = |id: &str| list.iter().position(|c| c.id == id);
        let mut on = self.selected.as_deref().and_then(at).unwrap_or(usize::MAX);
        if tabs::show_wrapped(ui, "catalog-tabs", &tabs, &mut on) {
            self.selected = list.get(on).map(|c| c.id.clone());
            self.picked = None;
        }
        ui.separator();
        let catalog = self.selected.as_deref().and_then(at).map(|i| &list[i])?;
        let items = state.catalogs().products(&catalog.id);
        let ready: &[Product] = match items {
            Some(Fetched::Ready(items)) => items,
            _ => &[],
        };
        let loaded = matches!(items, Some(Fetched::Ready(_)));
        ui.add_enabled_ui(!busy, |ui| {
            self.toolbar(ui, list, catalog, ready, loaded, &mut act);
        });
        let scrolled = ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| match items {
                None | Some(Fetched::Loading) => loading::show(ui, None),
                Some(Fetched::Failed) => EmptyState::new(t("catalog.failed")).show(ui),
                Some(Fetched::Ready(items)) if items.is_empty() => {
                    EmptyState::new(t("catalog.no_products")).show(ui);
                }
                Some(Fetched::Ready(items)) => {
                    for item in items {
                        let asked = row(ui, state, &catalog.id, item, self.picked.as_mut());
                        act = asked.or_else(|| act.take());
                        ui.add_space(space::M);
                    }
                }
            });
        finger_scroll(ui, &scrolled);
        act.filter(|_| !busy)
    }

    /// The actions of the open catalog, or of the products picked.
    fn toolbar(
        &self,
        ui: &mut Ui,
        list: &[Catalog],
        catalog: &Catalog,
        items: &[Product],
        loaded: bool,
        act: &mut Option<Act>,
    ) {
        ui.horizontal_wrapped(|ui| {
            if let Some(picked) = &self.picked {
                let chosen: Vec<Product> = items
                    .iter()
                    .filter(|i| picked.contains(&i.id))
                    .cloned()
                    .collect();
                ui.label(tf(
                    "catalog.picked",
                    &[("count", &chosen.len().to_string())],
                ));
                let some = !chosen.is_empty();
                if Button::text(t("catalog.move"))
                    .enabled(some)
                    .show(ui)
                    .clicked()
                {
                    *act = Some(Act::Open(Form::move_from(&catalog.id, chosen.clone())));
                }
                if Button::text(t("catalog.delete_product"))
                    .enabled(some)
                    .show(ui)
                    .clicked()
                {
                    let ids = chosen.iter().map(|i| i.id.clone()).collect();
                    *act = Some(Act::Open(Form::delete_products(&catalog.id, ids)));
                }
                if Button::text(t("common.cancel")).show(ui).clicked() {
                    *act = Some(Act::Pick(false));
                }
                return;
            }
            if Button::text(t("catalog.add_product"))
                .enabled(loaded && items.len() < MAX_PRODUCTS)
                .show(ui)
                .clicked()
            {
                *act = Some(Act::Open(Form::add(&catalog.id)));
            }
            if Button::text(t("catalog.select"))
                .enabled(!items.is_empty())
                .show(ui)
                .clicked()
            {
                *act = Some(Act::Pick(true));
            }
            // Sends the first product's photo as the cover, so the products are needed.
            if Button::text(t("catalog.rename"))
                .enabled(loaded)
                .show(ui)
                .clicked()
            {
                *act = Some(Act::Open(Form::name(Some((catalog, items)), &catalog.name)));
            }
            if Button::text(t("catalog.duplicate_catalog"))
                .enabled(loaded && list.len() < MAX_CATALOGS)
                .show(ui)
                .clicked()
            {
                let name = tf("catalog.copy_name", &[("name", title(catalog))]);
                *act = Some(Act::Send(CatalogCommand::Duplicate {
                    name: name
                        .chars()
                        .take(zalor_model::catalog::MAX_CATALOG_NAME)
                        .collect(),
                    items: items.to_vec(),
                }));
            }
            if Button::text(t("catalog.delete")).show(ui).clicked() {
                *act = Some(Act::Open(Form::delete_catalog(catalog)));
            }
        });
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
            ..CatalogUi::default()
        };
        crate::responsive_tests::fits_a_finger("catalogs", |ui| {
            ui_state.show(ui.ctx(), &mut core);
        });
    }

    #[test]
    fn the_forms_draw_and_a_draft_is_cleaned() {
        let draft = zalor_model::ProductDraft {
            name: "  Hat ".into(),
            price: "12.500 đ".into(),
            ..zalor_model::ProductDraft::default()
        }
        .cleaned()
        .unwrap();
        assert_eq!(
            (draft.name.as_str(), draft.price.as_str()),
            ("Hat", "12500")
        );
        assert!(zalor_model::ProductDraft::default().cleaned().is_none());

        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let core = model.lock();
        let catalog = zalor_model::Catalog {
            id: "1".into(),
            name: "A".into(),
        };
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        for mut form in [
            Form::name(None, ""),
            Form::add("1"),
            Form::move_from("1", Vec::new()),
            Form::delete_catalog(&catalog),
        ] {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(form.show(ui.ctx(), core.state()), None);
            });
            out.textures_delta.clear();
        }
    }

    /// A frame of `screen`; returns what was painted as text, and where.
    fn painted(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        screen: &mut dyn FnMut(&mut egui::Ui),
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| screen(ui));
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()).center(),
                )),
                _ => None,
            })
            .collect()
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        ctx
    }

    #[test]
    fn the_delete_confirmations_say_delete_not_delete_conversation() {
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let core = model.lock();
        let catalog = zalor_model::Catalog {
            id: "1".into(),
            name: "A".into(),
        };
        for mut form in [
            Form::delete_catalog(&catalog),
            Form::delete_products("1", vec!["p".into()]),
        ] {
            let ctx = context();
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = painted(&ctx, Vec::new(), &mut |ui| {
                    form.show(ui.ctx(), core.state());
                });
            }
            let said = |want: &str| texts.iter().any(|(t, _)| t == want);
            assert!(said(t("common.delete")), "{texts:?}");
            assert!(!said(t("list.delete")), "{texts:?}");
        }
    }

    /// Renaming sends the first product's photo as the cover: before the products have
    /// arrived, the button does nothing.
    #[test]
    fn a_catalog_is_renamed_only_once_its_products_are_loaded() {
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let mut core = model.lock();
        core.state_mut()
            .apply(ClientEvent::Catalog(zalor_model::CatalogEvent::Listed(
                Some(vec![zalor_model::Catalog {
                    id: "1".into(),
                    name: "A".into(),
                }]),
            )));
        let mut catalogs = CatalogUi {
            open: true,
            ..CatalogUi::default()
        };
        let ctx = context();
        let click_rename = |catalogs: &mut CatalogUi, core: &mut ModelCore| {
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = painted(&ctx, Vec::new(), &mut |ui| catalogs.show(ui.ctx(), core));
            }
            let at = texts.iter().find(|(s, _)| s == t("catalog.rename"));
            let pos = at.expect("the rename button").1;
            for pressed in [true, false] {
                let events = vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ];
                painted(&ctx, events, &mut |ui| catalogs.show(ui.ctx(), core));
            }
        };
        click_rename(&mut catalogs, &mut core);
        assert!(catalogs.form.is_none(), "the products are still loading");
        core.state_mut()
            .apply(ClientEvent::Catalog(zalor_model::CatalogEvent::Products {
                catalog: "1".into(),
                items: Some(Vec::new()),
            }));
        click_rename(&mut catalogs, &mut core);
        assert!(matches!(catalogs.form, Some(Form::Name { .. })));
    }

    #[test]
    fn the_menu_of_a_catalog_fits() {
        let menus = crate::menu_check::menus_fit("catalog", 1, || {
            let (model, commands) = crate::responsive_tests::signed_in_model();
            model.lock().state_mut().apply(ClientEvent::Catalog(
                zalor_model::CatalogEvent::Listed(Some(vec![zalor_model::Catalog {
                    id: "1".into(),
                    name: "Winter clothes".into(),
                }])),
            ));
            // Products are only taken for a catalog that was asked about.
            let _asked = model.lock().state_mut().request_catalog_products("1");
            model.lock().state_mut().apply(ClientEvent::Catalog(
                zalor_model::CatalogEvent::Products {
                    catalog: "1".into(),
                    items: Some(vec![zalor_model::Product {
                        id: "p".into(),
                        name: "Hat".into(),
                        price: "12500".into(),
                        currency: "VND".into(),
                        description: String::new(),
                        photos: Vec::new(),
                        create_time: 0,
                    }]),
                },
            ));
            let mut catalogs = CatalogUi {
                open: true,
                selected: Some("1".into()),
                ..CatalogUi::default()
            };
            move |ui: &mut egui::Ui| {
                let _kept = &commands;
                catalogs.show(ui.ctx(), &mut model.lock());
            }
        });
        crate::menu_check::assert_opens(&menus, "Duplicate");
    }
}
