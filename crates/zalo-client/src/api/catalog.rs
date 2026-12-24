//! The account's own product catalogs, read only: `POST {catalog}/api/prodcatalog/catalog/list`
//! (12038) and `product/list` (12039).
//!
//! **Unverified** (behind `unverified-api`): params and field names are the Zalo PC bundle's
//! (`getAllCatalog`, `getAllProductById`, its `product_db` table); never captured. Neither call
//! takes an owner, so they only read the signed-in account's catalogs.

use serde_json::Value;

use super::ApiCall;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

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
}
