//! The account's own product catalogs: `POST {catalog}/api/prodcatalog/...` and the product
//! photo upload `POST {file}/api/product/upload/photo` (12036).
//!
//! **Unverified** (behind `unverified-api`): params and field names are the Zalo PC bundle's
//! (docs/re/product-catalog.md); never captured. No call takes an owner, so they only touch the
//! signed-in account's catalogs.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::ApiCall;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, Method, Multipart, Part};

/// One page of catalogs, `page` from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListCatalogs {
    pub page: u32,
}

impl ApiCall for ListCatalogs {
    const COMMAND_ID: u32 = 12038;
    const DOMAIN: DomainType = DomainType::Catalog;
    const PATH: &'static str = "/api/prodcatalog/catalog/list";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("version_list_catalog", -1)
                .with("limit", 20)
                .with("last_product_id", -1)
                .with("page", self.page),
        )
    }
}

/// One page of a catalog's products; `last_product_id` is empty for the first.
#[derive(Clone, PartialEq, Eq)]
pub struct ListProducts {
    pub catalog_id: String,
    pub page: u32,
    pub last_product_id: String,
}

zalo_redact::redacted_debug!(struct ListProducts { page });

impl ApiCall for ListProducts {
    const COMMAND_ID: u32 = 12039;
    const DOMAIN: DomainType = DomainType::Catalog;
    const PATH: &'static str = "/api/prodcatalog/product/list";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let p = Params::new()
            .with("catalog_id", self.catalog_id.as_str())
            .with("limit", 100)
            .with("version_catalog", 0)
            .with("page", self.page);
        Some(if self.last_product_id.is_empty() {
            p.with("last_product_id", -1)
        } else {
            p.with("last_product_id", self.last_product_id.as_str())
        })
    }
}

/// The currency the PC sends with every product (`getCurrencyUnitDefault`).
pub const CURRENCY: &str = "\u{20ab}";

macro_rules! post_call {
    ($name:ty, $command:literal, $path:literal, |$me:ident| $params:expr) => {
        impl ApiCall for $name {
            const COMMAND_ID: u32 = $command;
            const DOMAIN: DomainType = DomainType::Catalog;
            const PATH: &'static str = $path;
            const METHOD: Method = Method::Post;
            type Response = Value;

            fn params(&self, _: &ClientInfo) -> Option<Params> {
                let $me = self;
                Some($params)
            }
        }
    };
}

#[derive(Clone, PartialEq, Eq)]
pub struct CreateCatalog {
    pub name: String,
}
post_call!(
    CreateCatalog,
    12073,
    "/api/prodcatalog/catalog/create",
    |c| Params::new()
        .with("catalog_name", c.name.as_str())
        .with("catalog_photo", "")
);

#[derive(Clone, PartialEq, Eq)]
pub struct UpdateCatalog {
    pub id: String,
    pub name: String,
    /// The catalog's cover: the first product's photo, or empty.
    pub photo: String,
}
post_call!(
    UpdateCatalog,
    12078,
    "/api/prodcatalog/catalog/update",
    |c| Params::new()
        .with("catalog_id", c.id.as_str())
        .with("catalog_name", c.name.as_str())
        .with("catalog_photo", c.photo.as_str())
);

#[derive(Clone, PartialEq, Eq)]
pub struct DeleteCatalog {
    pub id: String,
}
post_call!(
    DeleteCatalog,
    12079,
    "/api/prodcatalog/catalog/delete",
    |c| Params::new().with("catalog_id", c.id.as_str())
);

/// What a product is saved with.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProductFields {
    pub catalog_id: String,
    pub name: String,
    /// Digits only, or empty.
    pub price: String,
    pub description: String,
    pub photos: Vec<String>,
    pub create_time: i64,
}

impl ProductFields {
    fn add_to(&self, p: Params) -> Params {
        p.with("product_name", self.name.as_str())
            .with("price", self.price.as_str())
            .with("description", self.description.as_str())
            .with("product_photos", self.photos.clone())
            .with("catalog_id", self.catalog_id.as_str())
            .with("currency_unit", CURRENCY)
            .with("create_time", self.create_time)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CreateProduct(pub ProductFields);
post_call!(
    CreateProduct,
    12040,
    "/api/prodcatalog/product/create",
    |c| c.0.add_to(Params::new())
);

#[derive(Clone, PartialEq, Eq)]
pub struct UpdateProduct {
    pub id: String,
    pub fields: ProductFields,
}
post_call!(
    UpdateProduct,
    12041,
    "/api/prodcatalog/product/update",
    |c| c
        .fields
        .add_to(Params::new().with("product_id", c.id.as_str()))
);

#[derive(Clone, PartialEq, Eq)]
pub struct DeleteProduct {
    pub id: String,
    pub catalog_id: String,
}
post_call!(
    DeleteProduct,
    12042,
    "/api/prodcatalog/product/delete",
    |c| Params::new()
        .with("product_id", c.id.as_str())
        .with("catalog_id", c.catalog_id.as_str())
);

#[derive(Clone, PartialEq, Eq)]
pub struct DeleteProducts {
    pub ids: Vec<String>,
    pub catalog_id: String,
}
post_call!(
    DeleteProducts,
    12127,
    "/api/prodcatalog/product/mdelete",
    |c| Params::new()
        .with("product_ids", c.ids.clone())
        .with("catalog_id", c.catalog_id.as_str())
);

/// One chunk of a product photo (PC upload feature `UploadPersist`, `featureId` 2: no
/// destination, no `type`, and no control to wait for: the URL is in the last chunk's answer).
#[derive(Clone)]
pub struct PhotoChunk {
    pub file_name: String,
    pub client_id: i64,
    pub total_size: u64,
    pub total_chunk: u32,
    /// 1-based.
    pub chunk_id: u32,
    pub data: Arc<[u8]>,
}

impl PhotoChunk {
    pub fn params(&self, info: &ClientInfo) -> Params {
        Params::new()
            .with("totalChunk", self.total_chunk)
            .with("fileName", self.file_name.as_str())
            .with("clientId", self.client_id)
            .with("totalSize", self.total_size)
            .with("imei", info.imei.as_str())
            .with("chunkId", self.chunk_id)
            .with("featureId", 2)
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        let body = Multipart::new().part(Part::file(
            "chunkContent",
            self.file_name.as_str(),
            "application/octet-stream",
            self.data.clone(),
        ));
        ApiRequest::post(DomainType::File, "/api/product/upload/photo")
            .params(self.params(info))
            .multipart(body)
            .timeout(Duration::from_mins(1))
    }
}

zalo_redact::redacted_debug!(
    struct CreateCatalog {}
);
zalo_redact::redacted_debug!(
    struct UpdateCatalog {}
);
zalo_redact::redacted_debug!(
    struct DeleteCatalog {}
);
zalo_redact::redacted_debug!(
    struct ProductFields {}
);
zalo_redact::redacted_debug!(
    struct CreateProduct {}
);
zalo_redact::redacted_debug!(
    struct UpdateProduct {}
);
zalo_redact::redacted_debug!(
    struct DeleteProduct {}
);
zalo_redact::redacted_debug!(
    struct DeleteProducts {}
);
zalo_redact::redacted_debug!(struct PhotoChunk { client_id, total_size, total_chunk, chunk_id });

/// The uploaded photo's URL from a chunk's answer (`normalUrl`).
pub fn photo_url(data: &Value) -> Option<String> {
    ["normalUrl", "hdUrl"]
        .iter()
        .find_map(|k| data.get(*k)?.as_str())
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_owned)
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub id: String,
    pub name: String,
}

zalo_redact::redacted_debug!(
    struct Catalog {}
);

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub price: String,
    pub currency: String,
    pub description: String,
    pub photos: Vec<String>,
    /// `create_time`, sent back when the product is edited.
    pub create_time: i64,
}

zalo_redact::redacted_debug!(
    struct Product {}
);

fn text(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| match v.get(*k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

fn rows(data: &Value) -> Option<&Vec<Value>> {
    data.get("items")
        .or_else(|| data.get("products"))
        .unwrap_or(data)
        .as_array()
}

/// Whether the answer says there is another page.
pub fn has_more(data: &Value) -> bool {
    data.get("has_more")
        .is_some_and(|v| v.as_bool() == Some(true) || v.as_i64() == Some(1))
}

/// The catalogs of an answer; `None` when it is not the expected shape.
pub fn catalogs(data: &Value) -> Option<Vec<Catalog>> {
    Some(
        rows(data)?
            .iter()
            .map(|r| Catalog {
                id: text(r, &["id", "catalog_id"]),
                name: text(r, &["name", "catalog_name"]),
            })
            .filter(|c| !c.id.is_empty())
            .collect(),
    )
}

/// The products of an answer; `None` when it is not the expected shape.
pub fn products(data: &Value) -> Option<Vec<Product>> {
    Some(
        rows(data)?
            .iter()
            .map(|r| Product {
                id: text(r, &["product_id", "id"]),
                name: text(r, &["product_name", "name"]),
                price: text(r, &["price"]),
                currency: text(r, &["currency_unit"]),
                description: text(r, &["description"]),
                photos: r
                    .get("product_photos")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                    .map(str::to_owned)
                    .collect(),
                create_time: r
                    .get("create_time")
                    .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .unwrap_or(0),
            })
            .filter(|p| !p.id.is_empty())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_catalogs_and_products() {
        let list = json!({"items":[{"id":7,"name":"Áo"},{"name":"x"}],"has_more":1});
        assert!(has_more(&list));
        assert_eq!(
            catalogs(&list).unwrap(),
            [Catalog {
                id: "7".into(),
                name: "Áo".into()
            }]
        );
        let page = json!({"items":[{"product_id":"p","product_name":"Mũ","price":"5",
            "currency_unit":"đ","product_photos":["https://x/a.jpg","javascript:1"]}]});
        let p = products(&page).unwrap().remove(0);
        assert_eq!((p.name.as_str(), p.price.as_str()), ("Mũ", "5"));
        assert_eq!(p.photos, ["https://x/a.jpg"]);
        assert!(!has_more(&page));
        assert!(catalogs(&json!({"err":1})).is_none());
    }

    #[test]
    fn a_product_is_saved_with_the_clients_keys() {
        let info = ClientInfo::new("imei", "box");
        let call = UpdateProduct {
            id: "p".into(),
            fields: ProductFields {
                catalog_id: "7".into(),
                name: "Hat".into(),
                price: "5000".into(),
                photos: vec!["https://x/a.jpg".into()],
                create_time: 3,
                ..ProductFields::default()
            },
        };
        let params = ApiCall::params(&call, &info).unwrap().to_json();
        let got: Value = serde_json::from_str(&params).unwrap();
        assert_eq!(
            got,
            json!({"product_id":"p","product_name":"Hat","price":"5000","description":"",
                "product_photos":["https://x/a.jpg"],"catalog_id":"7","currency_unit":CURRENCY,
                "create_time":3})
        );
        assert_eq!(
            photo_url(&json!({"normalUrl":"https://x/b.jpg"})).as_deref(),
            Some("https://x/b.jpg")
        );
        assert_eq!(photo_url(&json!({"normalUrl":"file:///etc/passwd"})), None);
    }
}
