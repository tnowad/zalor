//! The account's own product catalogs (zBusiness). The limits are the PC client's
//! (`product_catalog` in its config).

use std::collections::HashMap;

pub const MAX_CATALOGS: usize = 10;
pub const MAX_PRODUCTS: usize = 100;
pub const MAX_CATALOG_NAME: usize = 36;
pub const MAX_PRODUCT_NAME: usize = 120;
pub const MAX_DESCRIPTION: usize = 3000;
pub const MAX_PRICE_DIGITS: usize = 9;
pub const MAX_PHOTO_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct Catalog {
    pub id: String,
    /// Empty for the default catalog.
    pub name: String,
}

zalo_redact::redacted_debug!(
    struct Catalog {}
);

#[derive(Clone, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub price: String,
    pub currency: String,
    pub description: String,
    pub photos: Vec<String>,
    pub create_time: i64,
}

/// A product as typed, to be saved.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProductDraft {
    pub name: String,
    pub price: String,
    pub description: String,
    /// The photo it keeps when no new one is uploaded.
    pub photos: Vec<String>,
    /// Kept by an edited product; 0 for a new one.
    pub create_time: i64,
}

zalo_redact::redacted_debug!(
    struct ProductDraft {}
);

impl ProductDraft {
    /// The draft as sent: trimmed and cut to the limits, the price as digits only. `None`
    /// without a name.
    pub fn cleaned(mut self) -> Option<Self> {
        let cut = |s: &str, n: usize| s.trim().chars().take(n).collect::<String>();
        self.name = cut(&self.name, MAX_PRODUCT_NAME);
        self.description = cut(&self.description, MAX_DESCRIPTION);
        self.price = self
            .price
            .chars()
            .filter(char::is_ascii_digit)
            .take(MAX_PRICE_DIGITS)
            .collect();
        (!self.name.is_empty()).then_some(self)
    }
}

zalo_redact::redacted_debug!(
    struct Product {}
);

/// A list being fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched<T> {
    Loading,
    Ready(Vec<T>),
    Failed,
}

#[derive(Clone, PartialEq, Eq)]
pub enum CatalogCommand {
    List,
    Products {
        catalog: String,
    },
    Create {
        name: String,
    },
    Rename {
        catalog: String,
        name: String,
        /// The cover sent along (the first product's photo).
        photo: String,
    },
    Delete {
        catalog: String,
    },
    /// Creates a product, or changes `product`. `photo` is a picture to upload for it.
    Save {
        catalog: String,
        product: Option<String>,
        draft: ProductDraft,
        photo: Option<Vec<u8>>,
    },
    DeleteProducts {
        catalog: String,
        ids: Vec<String>,
    },
    /// Creates copies of `items` in `to`; with `from`, deletes each original once its copy
    /// is there (a move).
    Copy {
        items: Vec<Product>,
        from: Option<String>,
        to: String,
    },
    /// A new catalog with copies of `items`.
    Duplicate {
        name: String,
        items: Vec<Product>,
    },
}

zalo_redact::redacted_debug!(
    enum CatalogCommand {
        List,
        Products,
        Create,
        Rename,
        Delete,
        Save,
        DeleteProducts,
        Copy,
        Duplicate,
    }
);

/// Answers; `None` when the call failed.
#[derive(Clone, PartialEq, Eq)]
pub enum CatalogEvent {
    Listed(Option<Vec<Catalog>>),
    Products {
        catalog: String,
        items: Option<Vec<Product>>,
    },
    /// A change was made, or not (in full).
    Changed {
        ok: bool,
    },
}

zalo_redact::redacted_debug!(
    enum CatalogEvent {
        Listed,
        Products,
        Changed,
    }
);

#[derive(Clone, Default)]
pub struct Catalogs {
    list: Option<Fetched<Catalog>>,
    products: HashMap<String, Fetched<Product>>,
    /// A change is being made.
    busy: bool,
    /// The last change failed.
    failed: bool,
    /// Something changed: the list is to be read again.
    stale: bool,
}

zalo_redact::redacted_debug!(
    struct Catalogs {}
);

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

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn change_failed(&self) -> bool {
        self.failed
    }

    pub fn stale(&self) -> bool {
        self.stale
    }

    /// Marks a change as under way; `false` while another still is.
    pub(crate) fn start_change(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.busy = true;
        self.failed = false;
        true
    }

    /// Asks for the list again (the dialog was opened).
    pub(crate) fn request_list(&mut self) -> Option<CatalogCommand> {
        if self.list == Some(Fetched::Loading) {
            return None;
        }
        self.products.clear();
        self.stale = false;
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
            CatalogEvent::Changed { ok } => {
                self.busy = false;
                self.failed = !ok;
                self.stale = true;
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}
