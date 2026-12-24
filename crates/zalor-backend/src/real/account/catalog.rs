//! Reading the account's own product catalogs (`zalo_client::api::catalog`, unverified).

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::catalog::{self as api, ListCatalogs, ListProducts};
use zalor_model::{Catalog, CatalogCommand, CatalogEvent, ClientEvent, Product};

use super::Live;

/// A runaway `has_more` stops here.
const MAX_PAGES: u32 = 10;

pub fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: CatalogCommand) {
    tokio::spawn(async move {
        let event = match command {
            CatalogCommand::List => CatalogEvent::Listed(catalogs(&live).await),
            CatalogCommand::Products { catalog } => {
                let items = products(&live, &catalog).await;
                CatalogEvent::Products { catalog, items }
            }
        };
        live.emit(ClientEvent::Catalog(event));
    });
}

async fn catalogs<T: Transport + 'static>(live: &Live<T>) -> Option<Vec<Catalog>> {
    let mut all = Vec::new();
    for page in 0..MAX_PAGES {
        let data = live
            .api
            .call_api(&ListCatalogs { page }, &live.codec)
            .await
            .map_err(|e| log::warn!("catalog list failed: {e}"))
            .ok()?;
        all.extend(api::catalogs(&data)?.into_iter().map(|c| Catalog {
            id: c.id,
            name: c.name,
        }));
        if !api::has_more(&data) {
            break;
        }
    }
    Some(all)
}

async fn products<T: Transport + 'static>(live: &Live<T>, catalog: &str) -> Option<Vec<Product>> {
    let mut all: Vec<Product> = Vec::new();
    for page in 0..MAX_PAGES {
        let call = ListProducts {
            catalog_id: catalog.to_owned(),
            page,
            last_product_id: all.last().map(|p| p.id.clone()).unwrap_or_default(),
        };
        let data = live
            .api
            .call_api(&call, &live.codec)
            .await
            .map_err(|e| log::warn!("product list failed: {e}"))
            .ok()?;
        all.extend(api::products(&data)?.into_iter().map(|p| Product {
            id: p.id,
            name: p.name,
            price: p.price,
            currency: p.currency,
            description: p.description,
            photos: p.photos,
        }));
        if !api::has_more(&data) {
            break;
        }
    }
    Some(all)
}
