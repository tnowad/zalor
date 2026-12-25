//! The signed-in account: signing in, its profile and catalogs, its password and the app lock.

pub mod account_prefs;
pub(crate) mod account_security_ui;
mod app_lock_tries;
pub mod app_lock_ui;
pub(crate) mod catalog_ui;
pub(crate) mod idle_lock;
pub(crate) mod login;
pub(crate) mod my_profile_ui;
pub(crate) mod ownerless;
pub(crate) mod password_ui;
pub(crate) mod profile_media_ui;
pub mod restored_lock;
pub(crate) mod switcher;
