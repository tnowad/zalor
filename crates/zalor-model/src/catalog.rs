//! The account's own product catalogs (zBusiness), for reading.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    pub id: String,
    /// Empty for the default catalog.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub price: String,
    pub currency: String,
    pub description: String,
    pub photos: Vec<String>,
}

/// A list being fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched<T> {
    Loading,
    Ready(Vec<T>),
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogCommand {
    List,
    Products { catalog: String },
}

/// Answers; `None` when the call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogEvent {
    Listed(Option<Vec<Catalog>>),
    Products {
        catalog: String,
        items: Option<Vec<Product>>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Catalogs {
    list: Option<Fetched<Catalog>>,
    products: HashMap<String, Fetched<Product>>,
}

fn fetched<T>(items: Option<Vec<T>>) -> Fetched<T> {
    items.map_or(Fetched::Failed, Fetched::Ready)
}

impl Catalogs {
    pub fn list(&self) -> Option<&Fetched<Catalog>> {
        self.list.as_ref()
    }

    pub fn products(&self, catalog: &str) -> Option<&Fetched<Product>> {
        self.products.get(catalog)
    }

    /// Asks for the list again (the dialog was opened).
    pub(crate) fn request_list(&mut self) -> Option<CatalogCommand> {
        if self.list == Some(Fetched::Loading) {
            return None;
        }
        self.products.clear();
        self.list = Some(Fetched::Loading);
        Some(CatalogCommand::List)
    }

    /// Asks for a catalog's products unless they are loading or loaded.
    pub(crate) fn request_products(&mut self, catalog: &str) -> Option<CatalogCommand> {
        if matches!(
            self.products.get(catalog),
            Some(Fetched::Loading | Fetched::Ready(_))
        ) {
            return None;
        }
        self.products.insert(catalog.to_owned(), Fetched::Loading);
        Some(CatalogCommand::Products {
            catalog: catalog.to_owned(),
        })
    }

    pub(crate) fn apply(&mut self, event: CatalogEvent) {
        match event {
            CatalogEvent::Listed(items) => self.list = Some(fetched(items)),
            CatalogEvent::Products { catalog, items } => {
                self.products.insert(catalog, fetched(items));
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}
