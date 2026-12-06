//! What [`super::RealBackend`] needs from the outside world, behind one trait so tests can run it
//! without a network, a keyring or the user's data directory.

use std::path::PathBuf;
use std::sync::Arc;

use zalo_client::imei::DeviceId;
use zalo_client::login::qr::QrOptions;
use zalo_client::realtime::FileQueueStore;
use zalo_client::session::default_store;
use zalo_client::{CookieJar, ReqwestTransport, Session, Transport};
use zalo_realtime::{
    Connector, MemoryQueueStore, QueueStore, RealtimeConfig, TungsteniteConnector,
};

/// The session store, device identity, HTTP transport and websocket connector.
///
/// The storage methods block (files, the OS keyring); the backend calls them through
/// `spawn_blocking`.
pub trait Platform: Send + Sync + 'static {
    type Transport: Transport + 'static;
    type Connector: Connector + Clone;

    fn load_session(&self) -> zalo_client::Result<Option<Session>>;
    fn save_session(&self, session: &Session) -> zalo_client::Result<()>;
    fn clear_session(&self) -> zalo_client::Result<()>;

    /// The device identity for a new login (loaded, or created and saved).
    fn login_device(&self) -> zalo_client::Result<DeviceId>;
    /// The device a stored session was made on.
    fn session_device(&self, session: &Session) -> DeviceId;
    fn save_device(&self, device: &DeviceId) -> zalo_client::Result<()>;

    /// An HTTP transport presenting `user_agent` and keeping cookies in `jar`.
    fn transport(&self, user_agent: &str, jar: CookieJar) -> Result<Self::Transport, String>;
    fn connector(&self) -> Self::Connector;

    /// Where the realtime queue cursors of account `uid` are kept.
    fn queue_store(&self, uid: &str) -> Arc<dyn QueueStore>;
    /// Forgets the stored queue cursors (logout).
    fn clear_queue_store(&self);

    /// Where Sync V2 keeps the account's identity key (`sync2.json`) and the synced history
    /// (`history/<uid>/`): the data directory, next to the session.
    fn sync_root(&self) -> zalo_client::Result<PathBuf>;

    /// Knobs for the QR flow on `device`.
    fn qr_options(&self, device: &DeviceId) -> QrOptions {
        QrOptions {
            server_hints: device.server_hints,
            ..QrOptions::default()
        }
    }

    /// A last change to the realtime config before connecting (tests shorten timers).
    fn tune_realtime(&self, _config: &mut RealtimeConfig) {}
}

/// The real thing: the default session store (keyring when available), the device file, reqwest
/// and tokio-tungstenite, and the queue cursors in a file next to the session.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemPlatform;

impl Platform for SystemPlatform {
    type Transport = ReqwestTransport;
    type Connector = TungsteniteConnector;

    fn load_session(&self) -> zalo_client::Result<Option<Session>> {
        default_store()?.load()
    }

    fn save_session(&self, session: &Session) -> zalo_client::Result<()> {
        default_store()?.save(session)
    }

    fn clear_session(&self) -> zalo_client::Result<()> {
        default_store()?.clear()
    }

    fn login_device(&self) -> zalo_client::Result<DeviceId> {
        DeviceId::load_or_create_default().map(|(device, _)| device)
    }

    fn session_device(&self, session: &Session) -> DeviceId {
        let stored = DeviceId::default_path()
            .ok()
            .and_then(|p| DeviceId::load(&p).ok().flatten());
        DeviceId::for_session(stored, session)
    }

    fn save_device(&self, device: &DeviceId) -> zalo_client::Result<()> {
        device.save(&DeviceId::default_path()?)
    }

    fn transport(&self, user_agent: &str, jar: CookieJar) -> Result<ReqwestTransport, String> {
        ReqwestTransport::new(user_agent, &[], jar).map_err(|e| e.to_string())
    }

    fn connector(&self) -> TungsteniteConnector {
        TungsteniteConnector::new()
    }

    fn queue_store(&self, uid: &str) -> Arc<dyn QueueStore> {
        match FileQueueStore::at_default_path(uid) {
            Ok(store) => Arc::new(store),
            Err(e) => {
                log::warn!("queue cursors are kept in memory only: {e}");
                Arc::new(MemoryQueueStore::new())
            }
        }
    }

    fn sync_root(&self) -> zalo_client::Result<PathBuf> {
        zalo_client::session::data_dir()
    }

    fn clear_queue_store(&self) {
        if let Ok(path) = FileQueueStore::default_path()
            && let Err(e) = FileQueueStore::remove(&path)
        {
            log::warn!("cannot remove the queue cursors: {e}");
        }
    }
}
