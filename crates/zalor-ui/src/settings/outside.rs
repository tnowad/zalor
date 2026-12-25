//! What leaves this device, as Settings > Privacy lists it.
//!
//! The list is checked against the code by the tests below: an address written anywhere in the
//! shipped sources has to belong to one of these entries, and only the files named there may
//! open network connections. A change that adds either fails until the list says what it sends.

use crate::dialogs::Page;

/// One kind of thing that leaves the device.
pub(crate) struct Outside {
    pub(crate) title: &'static str,
    pub(crate) body: &'static str,
    /// The hosts it goes to, each with its subdomains. Empty where the hosts are not written in
    /// the code (they are named by Zalo, or are whatever a message links to).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "what the tests check the code against")
    )]
    pub(crate) hosts: &'static [&'static str],
    /// The switch or setting that turns it off or limits it: its label and page.
    pub(crate) setting: Option<(&'static str, Page)>,
}

const fn entry(
    title: &'static str,
    body: &'static str,
    hosts: &'static [&'static str],
    setting: Option<(&'static str, Page)>,
) -> Outside {
    Outside {
        title,
        body,
        hosts,
        setting,
    }
}

/// The entry for new versions; only shown where zalor can look for one.
pub(crate) const UPDATES: &str = "leaves.update";
/// The entry for translation, which has a permission per chat instead of a switch.
pub(crate) const TRANSLATION: &str = "leaves.translate";

pub(crate) const LIST: &[Outside] = &[
    entry(
        "leaves.zalo",
        "leaves.zalo_desc",
        &["zalo.me", "zaloapp.com", "zdn.vn", "zadn.vn"],
        None,
    ),
    entry(
        "leaves.notices",
        "leaves.notices_desc",
        &[],
        Some(("privacy.show_seen", Page::Privacy)),
    ),
    entry("leaves.link", "leaves.link_desc", &[], None),
    entry(
        "leaves.stickers",
        "leaves.stickers_desc",
        &[],
        Some(("settings.sticker_suggest", Page::General)),
    ),
    entry(TRANSLATION, "leaves.translate_desc", &[], None),
    entry(
        "leaves.voice",
        "leaves.voice_desc",
        &[],
        Some(("settings.auto_voice_text", Page::General)),
    ),
    entry(
        "leaves.pictures",
        "leaves.pictures_desc",
        &[],
        Some(("settings.foreign_pictures", Page::General)),
    ),
    entry("leaves.calls", "leaves.calls_desc", &[], None),
    // To a device of the user, over the local network.
    entry("leaves.move", "leaves.move_desc", &[], None),
    entry(
        UPDATES,
        "leaves.update_desc",
        &["api.github.com", "github.com"],
        Some(("desktop.check_auto", Page::About)),
    ),
    entry(
        "leaves.browser",
        "leaves.browser_desc",
        &["openstreetmap.org", "www.google.com"],
        None,
    ),
    entry("leaves.reports", "leaves.reports_desc", &[], None),
];

#[cfg(test)]
mod tests;
