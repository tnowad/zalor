//! Privacy settings intents on [`State`] (`crate::privacy`).
//!
//! Product catalog intents on [`State`] (`crate::catalog`).

use super::State;
use crate::catalog::Catalogs;
use crate::event::Command;
use crate::privacy::{Privacy, PrivacyKey};

impl State {
    pub fn privacy(&self) -> &Privacy {
        &self.privacy
    }

    /// Asks for the settings; `None` when signed out or already loaded or asked for.
    pub fn request_privacy(&mut self) -> Option<Command> {
        self.account()?;
        self.privacy.request().map(Command::Privacy)
    }

    /// Shows `value` for `key` at once and returns the update to send.
    pub fn set_privacy(&mut self, key: PrivacyKey, value: i64) -> Option<Command> {
        self.account()?;
        self.privacy.set(key, value).map(Command::Privacy)
    }

    /// Reads the settings again after a failure.
    pub fn retry_privacy(&mut self) -> Option<Command> {
        self.privacy.retry();
        self.request_privacy()
    }

    pub fn dismiss_privacy_error(&mut self) {
        self.privacy.dismiss_error();
    }
}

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

    /// Sends a change to the catalogs, one at a time.
    pub fn change_catalogs(&mut self, command: crate::catalog::CatalogCommand) -> Option<Command> {
        self.account()?;
        self.catalogs
            .start_change()
            .then_some(Command::Catalog(command))
    }
}
