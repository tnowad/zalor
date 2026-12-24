//! The demo's business features: product catalog and auto-replies.

use std::sync::{Arc, Mutex, PoisonError};

use zalor_model::{
    AutoReplyCommand, AutoReplyEvent, Catalog, CatalogCommand, CatalogEvent, ClientEvent, Product,
    ReplyRule,
};

use crate::fake::Shared;

// The demo's product catalog.

pub(crate) fn catalog_reply(command: CatalogCommand) -> ClientEvent {
    ClientEvent::Catalog(match command {
        CatalogCommand::List => CatalogEvent::Listed(Some(vec![Catalog {
            id: "demo".into(),
            name: "Demo".into(),
        }])),
        CatalogCommand::Create { .. }
        | CatalogCommand::Rename { .. }
        | CatalogCommand::Delete { .. }
        | CatalogCommand::Save { .. }
        | CatalogCommand::DeleteProducts { .. }
        | CatalogCommand::Copy { .. }
        | CatalogCommand::Duplicate { .. } => CatalogEvent::Changed { ok: true },
        CatalogCommand::Products { catalog } => CatalogEvent::Products {
            catalog,
            items: Some(vec![Product {
                id: "p1".into(),
                name: "Cà phê".into(),
                price: "25000".into(),
                currency: "₫".into(),
                description: "Rang xay".into(),
                photos: Vec::new(),
                create_time: 0,
            }]),
        },
    })
}

// The scripted backend's auto-replies: kept in memory, answered at once.

static RULES: Mutex<Vec<ReplyRule>> = Mutex::new(Vec::new());

pub(crate) fn auto_reply(shared: &Arc<Shared>, command: AutoReplyCommand) {
    let mut rules = RULES.lock().unwrap_or_else(PoisonError::into_inner);
    match command {
        AutoReplyCommand::Load => {}
        AutoReplyCommand::Save(mut rule) => {
            if let Some(old) = rules.iter_mut().find(|r| r.id == rule.id) {
                *old = rule;
            } else {
                rule.id = (rules.len() + 1).to_string();
                rules.push(rule);
            }
        }
        AutoReplyCommand::Delete { id } => rules.retain(|r| r.id != id),
    }
    shared.emit(ClientEvent::AutoReply(AutoReplyEvent::Loaded(
        rules.clone(),
    )));
}
