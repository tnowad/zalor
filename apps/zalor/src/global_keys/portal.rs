//! The XDG global shortcuts portal, on a thread and a D-Bus connection of its own.

use std::sync::{Arc, Mutex, PoisonError};

use ashpd::desktop::CreateSessionOptions;
use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use ashpd::zbus;
use futures_util::StreamExt as _;
use futures_util::future::{Either, select};
use tokio::sync::oneshot;
use zalor_ui::desktop_prefs::ShortcutStatus;
use zalor_ui::{ShellSender, Waker};

use super::{GlobalKey, GlobalKeys};

/// The status, and the number of the registration it belongs to: a thread that was told to stop
/// does not write over a later one.
type Shared = Arc<Mutex<(u64, ShortcutStatus)>>;

pub(super) struct Portal {
    shell: ShellSender,
    waker: Waker,
    status: Shared,
    stop: Option<oneshot::Sender<()>>,
}

impl Portal {
    pub(super) fn new(shell: ShellSender, waker: Waker) -> Self {
        Self {
            shell,
            waker,
            status: Arc::default(),
            stop: None,
        }
    }
}

fn lock(status: &Shared) -> std::sync::MutexGuard<'_, (u64, ShortcutStatus)> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

impl GlobalKeys for Portal {
    fn set(&mut self, on: bool) {
        if on == self.stop.is_some() {
            return;
        }
        let number = {
            let mut status = lock(&self.status);
            status.0 += 1;
            status.1 = if on {
                ShortcutStatus::Starting
            } else {
                ShortcutStatus::Off
            };
            status.0
        };
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            return;
        }
        let (stop, stopped) = oneshot::channel();
        self.stop = Some(stop);
        let (shell, waker, status) = (self.shell.clone(), self.waker.clone(), self.status.clone());
        let report = move |new: ShortcutStatus| {
            let mut status = lock(&status);
            if status.0 == number {
                status.1 = new;
                drop(status);
                waker.wake();
            }
        };
        let spawned = std::thread::Builder::new()
            .name("zalor-shortcuts".into())
            .spawn(move || {
                if let Err(e) = pollster::block_on(listen(&shell, stopped, &report)) {
                    log::warn!("no global shortcuts: {e}");
                    report(ShortcutStatus::Unavailable);
                }
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the shortcuts thread: {e}");
            lock(&self.status).1 = ShortcutStatus::Unavailable;
        }
    }

    fn status(&self) -> ShortcutStatus {
        lock(&self.status).1.clone()
    }
}

/// Registers the shortcuts and passes their presses on until `stopped`.
async fn listen(
    shell: &ShellSender,
    mut stopped: oneshot::Receiver<()>,
    report: &dyn Fn(ShortcutStatus),
) -> ashpd::Result<()> {
    let connection = zbus::Connection::session().await?;
    // Outside a sandbox the portal learns who asks from this; older portals do not have it.
    if let Ok(id) = ashpd::AppID::try_from(crate::notify::DESKTOP_ENTRY)
        && let Err(e) = ashpd::register_host_app_with_connection(connection.clone(), id).await
    {
        log::debug!("cannot register with the portal: {e}");
    }
    let portal = GlobalShortcuts::with_connection(connection).await?;
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;
    let mut presses = portal.receive_activated().await?;
    let wanted: Vec<NewShortcut> = GlobalKey::ALL
        .into_iter()
        .map(|key| {
            let trigger = format!("CTRL+ALT+{}", key.letter().to_ascii_lowercase());
            NewShortcut::new(key.id(), key.description()).preferred_trigger(trigger.as_str())
        })
        .collect();
    let bound = portal
        .bind_shortcuts(&session, &wanted, None, BindShortcutsOptions::default())
        .await?
        .response()?;
    let lines: Vec<String> = bound
        .shortcuts()
        .iter()
        .map(|s| format!("{}: {}", s.description(), s.trigger_description()))
        .collect();
    report(if lines.is_empty() {
        ShortcutStatus::Unavailable
    } else {
        ShortcutStatus::On(lines)
    });
    loop {
        let press = match select(&mut stopped, presses.next()).await {
            Either::Left(_) | Either::Right((None, _)) => break,
            Either::Right((Some(press), _)) => press,
        };
        if let Some(key) = GlobalKey::from_id(press.shortcut_id()) {
            let token = press
                .options()
                .get("activation_token")
                .and_then(|v| v.downcast_ref::<&str>().ok())
                .map(str::to_owned);
            key.press(shell, token);
        }
    }
    session.close().await
}
