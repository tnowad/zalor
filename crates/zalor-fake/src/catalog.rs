//! The demo's product catalog.

use zalor_model::{Catalog, CatalogCommand, CatalogEvent, ClientEvent, Product};

pub(crate) fn reply(command: CatalogCommand) -> ClientEvent {
    ClientEvent::Catalog(match command {
        CatalogCommand::List => CatalogEvent::Listed(Some(vec![Catalog {
            id: "demo".into(),
            name: "Demo".into(),
        }])),
        CatalogCommand::Products { catalog } => CatalogEvent::Products {
            catalog,
            items: Some(vec![Product {
                id: "p1".into(),
                name: "Cà phê".into(),
                price: "25000".into(),
                currency: "₫".into(),
                description: "Rang xay".into(),
                photos: Vec::new(),
            }]),
        },
    })
}
