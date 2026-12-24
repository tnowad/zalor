//! Changing product catalogs: the calls a move and a failed move make.

use zalo_client::api::catalog::{CreateProduct, DeleteProduct};
use zalor_model::{CatalogCommand, Product};

use super::*;

fn item(id: &str) -> Product {
    Product {
        id: id.into(),
        name: "Hat".into(),
        price: "5".into(),
        currency: String::new(),
        description: String::new(),
        photos: Vec::new(),
        create_time: 1,
    }
}

fn move_to(h: &mut Harness) {
    let command = h
        .state
        .change_catalogs(CatalogCommand::Copy {
            items: vec![item("p1")],
            from: Some("1".into()),
            to: "2".into(),
        })
        .unwrap();
    h.send(command);
}

#[test]
fn a_move_creates_the_copy_before_deleting() {
    let (mut h, _conn) = restored();
    h.http
        .push_ok(&url::<CreateProduct>(), 200, &encrypted(&json!({})));
    h.http
        .push_ok(&url::<DeleteProduct>(), 200, &encrypted(&json!({})));
    move_to(&mut h);
    h.run_until("the move", |s, _| !s.catalogs().busy());
    assert!(!h.state.catalogs().change_failed());
    let created = h.requests_to(&url::<CreateProduct>(), 1);
    assert_eq!(params(&created[0])["catalog_id"], "2");
    let deleted = h.requests_to(&url::<DeleteProduct>(), 1);
    assert_eq!(params(&deleted[0])["product_id"], "p1");
    assert_eq!(params(&deleted[0])["catalog_id"], "1");
}

#[test]
fn a_refused_copy_deletes_nothing() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<CreateProduct>(),
        200,
        &json!({"error_code": 1, "error_message": "no", "data": null}).to_string(),
    );
    move_to(&mut h);
    h.run_until("the answer", |s, _| !s.catalogs().busy());
    assert!(h.state.catalogs().change_failed());
    assert!(h.requests_to(&url::<DeleteProduct>(), 0).is_empty());
}
