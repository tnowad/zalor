//! What the desktop app tells the diagnostics page ([`zalor_ui::diagnostics`]): the system's
//! name and the checks only the app can make.

use std::sync::Arc;

use zalor_ui::diagnostics::checks::{Check, CheckId, Probe, Status, set_probe};

use crate::settings::SharedSettings;

/// Keeps the log and crash records beside the app's other data.
pub(crate) fn keep() {
    match zalo_client::session::data_dir() {
        Ok(data) => zalor_ui::diagnostics::install(&data.join(zalo_redact::report::FOLDER)),
        Err(e) => log::warn!("diagnostics are not kept: {e}"),
    }
}

/// Answers the self-checks.
pub(crate) fn probe(settings: SharedSettings) {
    set_probe(Arc::new(Desktop(settings)));
}

struct Desktop(SharedSettings);

impl Probe for Desktop {
    fn system(&self) -> String {
        // The distribution's name, the session type and the desktop: nothing of this machine.
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let name = release
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| v.trim_matches('"').to_owned());
        let env = |key| std::env::var(key).unwrap_or_default();
        format!(
            "{} {} {} {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            name.unwrap_or_default(),
            env("XDG_SESSION_TYPE"),
            env("XDG_CURRENT_DESKTOP"),
        )
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
    }

    fn checks(&self) -> Vec<Check> {
        let settings = self.0.get();
        let keyring = if !settings.store_in_keyring {
            Status::Limited
        } else if zalo_client::session::keyring_failed() {
            Status::Problem
        } else {
            Status::Ok
        };
        // Without the tray, closing the window ends zalor.
        let background = if settings.close_to_tray {
            Status::Ok
        } else {
            Status::Limited
        };
        #[cfg(target_os = "linux")]
        let notifications = if !settings.notifications {
            Status::Limited
        } else if notify_rust::get_capabilities().is_ok() {
            Status::Ok
        } else {
            Status::Problem
        };
        #[cfg(not(target_os = "linux"))]
        let notifications = if settings.notifications {
            Status::Unknown
        } else {
            Status::Limited
        };
        vec![
            Check::new(CheckId::Keyring, keyring),
            Check::new(CheckId::Notifications, notifications),
            Check::new(CheckId::Background, background),
        ]
    }
}
