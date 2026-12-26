//! The settings as surfaces see them.

use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use crate::app_prefs::AppPrefs;

static SHARED: LazyLock<HostPrefs> = LazyLock::new(HostPrefs::default);

/// The app's settings, published by the window that loads and changes them, for the surfaces
/// that only read them. Cloning shares them.
#[derive(Clone, Default)]
pub struct HostPrefs(Arc<RwLock<Option<Published>>>);

#[derive(Clone)]
struct Published {
    revision: u64,
    prefs: Arc<AppPrefs>,
}

impl HostPrefs {
    /// The process's own. It outlives the window that published.
    pub fn shared() -> Self {
        SHARED.clone()
    }

    pub fn publish(&self, prefs: &AppPrefs) {
        if self.read().is_some_and(|(_, held)| *held == *prefs) {
            return;
        }
        let mut slot = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let revision = slot.as_ref().map_or(1, |p| p.revision + 1);
        *slot = Some(Published {
            revision,
            prefs: Arc::new(prefs.clone()),
        });
        drop(slot);
        super::poke();
    }

    /// The settings and a number that moves when they change; nothing before the first.
    pub(crate) fn read(&self) -> Option<(u64, Arc<AppPrefs>)> {
        let slot = self.0.read().unwrap_or_else(PoisonError::into_inner);
        slot.as_ref().map(|p| (p.revision, Arc::clone(&p.prefs)))
    }
}

impl std::fmt::Debug for HostPrefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostPrefs(..)")
    }
}
