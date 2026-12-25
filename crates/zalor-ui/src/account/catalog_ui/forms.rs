//! The catalog dialog's forms: a catalog's name, a product, where to move, and "delete?".

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use egui::{Context, Id};
use zalor_model::catalog::{
    MAX_CATALOG_NAME, MAX_DESCRIPTION, MAX_PHOTO_BYTES, MAX_PRODUCT_NAME, ProductDraft,
};
use zalor_model::{Catalog, CatalogCommand, Fetched, Product, State};

use super::title;
use crate::attach::pick::{PickKind, spawn_dialog};
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::list_row::ListRow;
use crate::components::text_area::TextArea;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::{icons, theme};

/// The photo of a product being edited: one being picked, or picked (its name and bytes).
#[derive(Default)]
pub(super) struct Photo {
    pick: Option<Receiver<Vec<PathBuf>>>,
    chosen: Option<(String, Vec<u8>)>,
    refused: bool,
}

impl Photo {
    fn poll(&mut self, ctx: &Context, platform: Option<&dyn crate::platform::Platform>) {
        let Some(rx) = &self.pick else { return };
        let Ok(paths) = rx.try_recv() else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        self.pick = None;
        let Some(path) = paths.first() else {
            return;
        };
        let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= MAX_PHOTO_BYTES);
        let data = small.then(|| std::fs::read(path).ok()).flatten();
        let data = data.filter(|d| image::guess_format(d).is_ok());
        self.refused = data.is_none();
        if let Some(data) = data {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            self.chosen = Some((name, data));
        }
        // Android hands out a copy of what was picked.
        if let Some(platform) = platform {
            platform.discard(&paths);
        }
    }
}

pub(super) enum Form {
    Name {
        /// The catalog renamed and its cover; `None` makes a new one.
        of: Option<(String, String)>,
        name: String,
    },
    Product {
        catalog: String,
        product: Option<String>,
        draft: ProductDraft,
        photo: Photo,
    },
    Move {
        from: String,
        items: Vec<Product>,
    },
    DeleteProducts {
        catalog: String,
        ids: Vec<String>,
    },
    DeleteCatalog {
        catalog: String,
        name: String,
    },
}

/// `Some(None)` closes the form, `Some(Some(_))` sends it.
pub(super) type Done = Option<Option<CatalogCommand>>;

impl Form {
    pub(super) fn name(of: Option<(&Catalog, &[Product])>, name: &str) -> Self {
        Self::Name {
            of: of.map(|(c, items)| {
                let cover = items.first().and_then(|p| p.photos.first());
                (c.id.clone(), cover.cloned().unwrap_or_default())
            }),
            name: name.to_owned(),
        }
    }

    pub(super) fn add(catalog: &str) -> Self {
        Self::Product {
            catalog: catalog.to_owned(),
            product: None,
            draft: ProductDraft::default(),
            photo: Photo::default(),
        }
    }

    pub(super) fn edit(catalog: &str, item: &Product) -> Self {
        Self::Product {
            catalog: catalog.to_owned(),
            product: Some(item.id.clone()),
            draft: ProductDraft {
                name: item.name.clone(),
                price: item.price.clone(),
                description: item.description.clone(),
                photos: item.photos.clone(),
                create_time: item.create_time,
            },
            photo: Photo::default(),
        }
    }

    pub(super) fn move_from(catalog: &str, items: Vec<Product>) -> Self {
        Self::Move {
            from: catalog.to_owned(),
            items,
        }
    }

    pub(super) fn delete_products(catalog: &str, ids: Vec<String>) -> Self {
        Self::DeleteProducts {
            catalog: catalog.to_owned(),
            ids,
        }
    }

    pub(super) fn delete_catalog(catalog: &Catalog) -> Self {
        Self::DeleteCatalog {
            catalog: catalog.id.clone(),
            name: title(catalog).to_owned(),
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State) -> Done {
        match self {
            Self::Name { of, name } => name_form(ctx, of.as_ref(), name),
            Self::Product {
                catalog,
                product,
                draft,
                photo,
            } => {
                photo.poll(ctx, crate::platform::get().as_deref());
                product_form(ctx, catalog, product.as_deref(), draft, photo)
            }
            Self::Move { from, items } => move_form(ctx, state, from, items),
            Self::DeleteProducts { catalog, ids } => {
                let body = tf(
                    "catalog.delete_products_body",
                    &[("count", &ids.len().to_string())],
                );
                confirm(ctx, t("catalog.delete_product"), &body).map(|yes| {
                    yes.then(|| CatalogCommand::DeleteProducts {
                        catalog: catalog.clone(),
                        ids: ids.clone(),
                    })
                })
            }
            Self::DeleteCatalog { catalog, name } => {
                let body = tf("catalog.delete_body", &[("name", name)]);
                confirm(ctx, t("catalog.delete"), &body).map(|yes| {
                    yes.then(|| CatalogCommand::Delete {
                        catalog: catalog.clone(),
                    })
                })
            }
        }
    }
}

/// Whether the user said yes, once they answered.
fn confirm(ctx: &Context, title: &str, body: &str) -> Option<bool> {
    let (choice, ()) = ConfirmDialog::new("zalor-catalog-delete", title, t("common.delete"))
        .danger()
        .show(ctx, |ui| {
            ui.label(body);
        });
    choice.map(|c| c == Choice::Confirm)
}

fn name_form(ctx: &Context, of: Option<&(String, String)>, name: &mut String) -> Done {
    let ready = !name.trim().is_empty();
    let heading = t(if of.is_some() {
        "catalog.rename"
    } else {
        "catalog.new"
    });
    let (choice, ()) = ConfirmDialog::new("zalor-catalog-name", heading, t("catalog.save"))
        .enabled(ready)
        .show(ctx, |ui| {
            TextField::new("zalor-catalog-name-field", name)
                .autofocus()
                .submits()
                .hint(t("catalog.name"))
                .char_limit(MAX_CATALOG_NAME)
                .show(ui);
        });
    let choice = choice?;
    Some((choice == Choice::Confirm && ready).then(|| {
        let name = name.trim().to_owned();
        match of {
            Some((catalog, photo)) => CatalogCommand::Rename {
                catalog: catalog.clone(),
                name,
                photo: photo.clone(),
            },
            None => CatalogCommand::Create { name },
        }
    }))
}

fn product_form(
    ctx: &Context,
    catalog: &str,
    product: Option<&str>,
    draft: &mut ProductDraft,
    photo: &mut Photo,
) -> Done {
    let cleaned = draft.clone().cleaned();
    let heading = t(if product.is_some() {
        "catalog.edit_product"
    } else {
        "catalog.add_product"
    });
    let (choice, ()) = ConfirmDialog::new("zalor-catalog-product", heading, t("catalog.save"))
        .enabled(cleaned.is_some() && photo.pick.is_none())
        .show(ctx, |ui| {
            let p = theme::palette(ui);
            TextField::new("zalor-product-name", &mut draft.name)
                .autofocus()
                .submits()
                .hint(t("catalog.product_name"))
                .char_limit(MAX_PRODUCT_NAME)
                .show(ui);
            TextField::new("zalor-product-price", &mut draft.price)
                .submits()
                .hint(t("catalog.price"))
                .show(ui);
            TextArea::new(
                "zalor-product-description",
                t("catalog.description"),
                &mut draft.description,
            )
            .hint(t("catalog.description"))
            .char_limit(MAX_DESCRIPTION)
            .show(ui);
            if Button::secondary(t("catalog.photo")).show(ui).clicked() && photo.pick.is_none() {
                photo.pick = Some(spawn_dialog(PickKind::Photos));
            }
            if let Some((name, _)) = &photo.chosen {
                ui.label(tf("catalog.photo_chosen", &[("name", name)]));
            } else if !draft.photos.is_empty() {
                ui.label(egui::RichText::new(t("catalog.photo_kept")).color(p.text_secondary));
            }
            if photo.refused {
                crate::components::note::error(ui, t("catalog.photo_large"));
            }
        });
    let choice = choice?;
    if choice != Choice::Confirm {
        return Some(None);
    }
    Some(cleaned.map(|draft| CatalogCommand::Save {
        catalog: catalog.to_owned(),
        product: product.map(str::to_owned),
        draft,
        photo: photo.chosen.take().map(|(_, data)| data),
    }))
}

fn move_form(ctx: &Context, state: &State, from: &str, items: &[Product]) -> Done {
    let (picked, closed) = crate::modal::show(
        ctx,
        "zalor-catalog-move",
        t("catalog.move_to"),
        360.0,
        true,
        |ui| {
            let mut picked = None;
            let list = match state.catalogs().list() {
                Some(Fetched::Ready(list)) => list.as_slice(),
                _ => &[],
            };
            let others: Vec<&Catalog> = list.iter().filter(|c| c.id != from).collect();
            if others.is_empty() {
                ui.label(t("catalog.move_none"));
            }
            for c in others {
                let row = ListRow::new(Id::NULL.with(("zalor-catalog-to", &c.id)), title(c))
                    .icon(icons::FOLDER);
                if row.show(ui).clicked() {
                    picked = Some(c.id.clone());
                }
            }
            picked
        },
    );
    if let Some(to) = picked {
        return Some(Some(CatalogCommand::Copy {
            items: items.to_vec(),
            from: Some(from.to_owned()),
            to,
        }));
    }
    closed.then_some(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::tests::Recorder;

    /// Android hands out a private copy of what was picked: it goes, whether it was taken
    /// into the form or refused.
    #[test]
    fn a_picked_photo_copy_is_discarded() {
        let dir = std::env::temp_dir().join(format!("zalor-catalog-photo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png: &[u8] = b"\x89PNG\r\n\x1a\n";
        for (name, bytes, refused) in [("a.png", png, false), ("b.txt", b"text", true)] {
            let file = dir.join(name);
            std::fs::write(&file, bytes).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(vec![file]).unwrap();
            let mut photo = Photo {
                pick: Some(rx),
                ..Photo::default()
            };
            let recorder = Recorder::default();
            photo.poll(&Context::default(), Some(&recorder));
            assert_eq!(recorder.calls(), ["discard 1"], "{name}");
            assert_eq!(photo.refused, refused, "{name}");
            assert_eq!(photo.chosen.is_some(), !refused, "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;
    use zalor_model::catalog::Catalog;

    #[test]
    fn the_catalog_name_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut form = Form::name(None, "Đồ uống");
        fits_a_finger("zalor-catalog-name", |ui| {
            form.show(ui.ctx(), core.state());
        });
    }

    #[test]
    fn the_product_form_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut form = Form::add("c");
        fits_a_finger("zalor-catalog-product", |ui| {
            form.show(ui.ctx(), core.state());
        });
    }

    #[test]
    fn moving_products_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut form = Form::move_from("c", Vec::new());
        fits_a_finger("zalor-catalog-move", |ui| {
            form.show(ui.ctx(), core.state());
        });
    }

    #[test]
    fn deleting_a_catalog_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut form = Form::delete_catalog(&Catalog {
            id: "c".into(),
            name: crate::test_support::LONG.into(),
        });
        fits_a_finger("zalor-catalog-delete", |ui| {
            form.show(ui.ctx(), core.state());
        });
    }
}
