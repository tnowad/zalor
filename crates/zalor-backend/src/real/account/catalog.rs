//! The account's own product catalogs (`zalo_client::api::catalog`, unverified).

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::catalog::{self as api, ListCatalogs, ListProducts};
use zalo_client::api::upload::{chunk_count, chunk_range};
use zalor_model::catalog::MAX_PHOTO_BYTES;
use zalor_model::{Catalog, CatalogCommand, CatalogEvent, ClientEvent, Product, ProductDraft};

use super::Live;
use crate::real::attach::photo;

/// Between two writes of one change: a move or a copy of a whole catalog is up to 200 of them,
/// and they are not to arrive all at once.
const WRITE_GAP: std::time::Duration = std::time::Duration::from_millis(300);

/// Waits before the next write; `None` when this sign-in has ended meanwhile.
async fn pace<T: Transport + 'static>(live: &Live<T>) -> Option<()> {
    tokio::time::sleep(WRITE_GAP).await;
    live.fence.write(|| ())
}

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
            change => CatalogEvent::Changed {
                ok: apply(&live, change).await.is_some(),
            },
        };
        live.emit(ClientEvent::Catalog(event));
    });
}

/// Sends one call of a change; `None` (logged, without its content) when it failed.
async fn send<T, C>(live: &Live<T>, call: &C) -> Option<serde_json::Value>
where
    T: Transport + 'static,
    C: zalo_client::api::ApiCall<Response = serde_json::Value> + Sync,
{
    live.api
        .call_api(call, &live.codec)
        .await
        .map_err(|e| log::warn!("a catalog change failed: {e}"))
        .ok()
}

fn fields(catalog: &str, draft: ProductDraft) -> api::ProductFields {
    api::ProductFields {
        catalog_id: catalog.to_owned(),
        name: draft.name,
        price: draft.price,
        description: draft.description,
        photos: draft.photos,
        create_time: draft.create_time,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn copy_of(item: &Product) -> ProductDraft {
    ProductDraft {
        name: item.name.clone(),
        price: item.price.clone(),
        description: item.description.clone(),
        photos: item.photos.clone(),
        create_time: now_ms(),
    }
}

async fn create<T: Transport + 'static>(
    live: &Live<T>,
    catalog: &str,
    draft: ProductDraft,
) -> Option<()> {
    send(live, &api::CreateProduct(fields(catalog, draft))).await?;
    Some(())
}

async fn apply<T: Transport + 'static>(live: &Live<T>, change: CatalogCommand) -> Option<()> {
    match change {
        CatalogCommand::List | CatalogCommand::Products { .. } => {}
        CatalogCommand::Create { name } => {
            send(live, &api::CreateCatalog { name }).await?;
        }
        CatalogCommand::Rename {
            catalog,
            name,
            photo,
        } => {
            let call = api::UpdateCatalog {
                id: catalog,
                name,
                photo,
            };
            send(live, &call).await?;
        }
        CatalogCommand::Delete { catalog } => {
            send(live, &api::DeleteCatalog { id: catalog }).await?;
        }
        CatalogCommand::Save {
            catalog,
            product,
            mut draft,
            photo,
        } => {
            if let Some(picture) = photo {
                draft.photos = vec![upload_photo(live, picture).await?];
            }
            if let Some(id) = product {
                let call = api::UpdateProduct {
                    id,
                    fields: fields(&catalog, draft),
                };
                send(live, &call).await?;
            } else {
                draft.create_time = now_ms();
                create(live, &catalog, draft).await?;
            }
        }
        CatalogCommand::DeleteProducts { catalog, ids } => delete(live, catalog, ids).await?,
        CatalogCommand::Copy { items, from, to } => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    pace(live).await?;
                }
                create(live, &to, copy_of(item)).await?;
                // A move: the original goes only once its copy is there.
                if let Some(from) = &from {
                    pace(live).await?;
                    delete(live, from.clone(), vec![item.id.clone()]).await?;
                }
            }
        }
        CatalogCommand::Duplicate { name, items } => {
            let answer = send(live, &api::CreateCatalog { name }).await?;
            if items.is_empty() {
                return Some(());
            }
            let id = created_id(&answer)?;
            for item in &items {
                pace(live).await?;
                create(live, &id, copy_of(item)).await?;
            }
        }
    }
    Some(())
}

/// `item.id` of `catalog/create`'s answer.
fn created_id(answer: &serde_json::Value) -> Option<String> {
    match answer.get("item")?.get("id")? {
        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

async fn delete<T: Transport + 'static>(
    live: &Live<T>,
    catalog_id: String,
    mut ids: Vec<String>,
) -> Option<()> {
    if ids.len() == 1 {
        let id = ids.pop()?;
        send(live, &api::DeleteProduct { id, catalog_id }).await?;
    } else if !ids.is_empty() {
        send(live, &api::DeleteProducts { ids, catalog_id }).await?;
    }
    Some(())
}

/// Uploads a product photo, re-encoded as other photos are (which also drops its metadata).
async fn upload_photo<T: Transport + 'static>(live: &Live<T>, file: Vec<u8>) -> Option<String> {
    if file.len() as u64 > MAX_PHOTO_BYTES {
        return None;
    }
    let prepared =
        tokio::task::spawn_blocking(move || photo::prepare(&file, "product.jpg", false).ok())
            .await
            .ok()??;
    let data = prepared.data;
    let size = data.len();
    let chunk_size = live.chunk_size().await;
    let total_chunk = chunk_count(size, chunk_size);
    let client_id = now_ms();
    let mut url = None;
    for chunk_id in 1..=total_chunk {
        let (a, b) = chunk_range(size, chunk_size, chunk_id);
        let chunk = api::PhotoChunk {
            file_name: "product.jpg".to_owned(),
            client_id,
            total_size: size as u64,
            total_chunk,
            chunk_id,
            data: data[a..b].into(),
        };
        let answer = live
            .api
            .call(&chunk.request(live.api.info()), &live.codec)
            .await
            .map_err(|e| log::warn!("a product photo upload failed: {e}"))
            .ok()?;
        url = api::photo_url(&answer);
    }
    url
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
            create_time: p.create_time,
        }));
        if !api::has_more(&data) {
            break;
        }
    }
    Some(all)
}
