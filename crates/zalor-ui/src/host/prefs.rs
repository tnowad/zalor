//! The settings as surfaces see them.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

use super::SurfaceChange;
use crate::app_prefs::AppPrefs;

static SHARED: LazyLock<HostPrefs> = LazyLock::new(HostPrefs::default);

/// The app's settings, published by the window that loads and changes them, for the surfaces
/// that read them. What a surface changes goes back to whoever saves them. Cloning shares them.
#[derive(Clone, Default)]
pub struct HostPrefs {
    held: Arc<RwLock<Option<Published>>>,
    owner: Arc<OnceLock<Owner>>,
    /// The user's UI zoom, as the bits of an `f32`; 0 before it is known.
    zoom: Arc<AtomicU32>,
}

/// Saves a surface's change.
type Owner = Box<dyn Fn(&SurfaceChange) + Send + Sync>;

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
        let mut slot = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let revision = slot.as_ref().map_or(1, |p| p.revision + 1);
        *slot = Some(Published {
            revision,
            prefs: Arc::new(prefs.clone()),
        });
        drop(slot);
        super::poke();
    }

    /// The user's UI zoom, which the app's window keeps.
    pub fn publish_zoom(&self, zoom: f32) {
        if self.zoom.swap(zoom.to_bits(), Ordering::Relaxed) != zoom.to_bits() {
            super::poke();
        }
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn zoom(&self) -> f32 {
        let zoom = f32::from_bits(self.zoom.load(Ordering::Relaxed));
        if zoom > 0.0 { zoom } else { 1.0 }
    }

    /// Who saves what surfaces change: the one owner of the preferences, which keeps it with no
    /// window as well. Only the first counts.
    pub fn on_change(&self, owner: impl Fn(&SurfaceChange) + Send + Sync + 'static) {
        let _ = self.owner.set(Box::new(owner));
    }

    /// Puts a surface's change into the published settings, so that the other surfaces see it
    /// with no window drawing.
    pub(crate) fn amend(&self, change: &SurfaceChange) {
        let mut slot = self.held.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = slot.as_mut() {
            change.apply(Arc::make_mut(&mut held.prefs));
            held.revision += 1;
        }
        drop(slot);
        super::poke();
    }

    /// Hands `change` to the owner. Call with no lock held.
    pub(crate) fn changed(&self, change: &SurfaceChange) {
        match self.owner.get() {
            Some(owner) => owner(change),
            None => log::warn!("surface: nothing saves this setting"),
        }
    }

    /// The settings and a number that moves when they change; nothing before the first.
    pub(crate) fn read(&self) -> Option<(u64, Arc<AppPrefs>)> {
        let slot = self.held.read().unwrap_or_else(PoisonError::into_inner);
        slot.as_ref().map(|p| (p.revision, Arc::clone(&p.prefs)))
    }
}

impl std::fmt::Debug for HostPrefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostPrefs(..)")
    }
}
