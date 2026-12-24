//! Product catalog intents on [`State`] (`crate::catalog`).

use super::State;
use crate::catalog::Catalogs;
use crate::event::Command;

impl State {
    pub fn catalogs(&self) -> &Catalogs {
        &self.catalogs
    }

    pub fn request_catalogs(&mut self) -> Option<Command> {
        self.account()?;
        self.catalogs.request_list().map(Command::Catalog)
    }

    pub fn request_catalog_products(&mut self, catalog: &str) -> Option<Command> {
        self.account()?;
        self.catalogs
            .request_products(catalog)
            .map(Command::Catalog)
    }
}
