//! The unread status that status bars read (Waybar, Polybar, i3blocks: `zalor bar`,
//! docs/bars.md), published on the session bus by the running app.
//!
//! The name `io.github.tnowad.Zalor.Status` is owned only while the app runs, so a reader never
//! sees a count left over from an earlier run: it watches the name's owner and asks the new one.
//! One object, one interface: `Status() -> s` and the signal `Changed(s)` carry the same JSON,
//! `Toggle()` shows or hides the window.
//!
//! ```text
//! {"signed_in":true,"unread":3,"locked":false,"chats":[{"name":"...","count":3}]}
//! ```
//!
//! No message text is ever published. Any program of the session can read this, so chat names are
//! there only while every message preview switch is on, and never behind the app lock.

use zalor_ui::{ShellSender, ShellStatus};

/// The name, path and interface; `apps/zalor-cli/src/bar.rs` uses the same ones. A Flatpak may
/// own the name without a permission, being below the app's id.
#[cfg(target_os = "linux")]
pub const BUS_NAME: &str = "io.github.tnowad.Zalor.Status";
#[cfg(target_os = "linux")]
pub const PATH: &str = "/io/github/tnowad/Zalor/Status";
#[cfg(all(test, target_os = "linux"))]
const INTERFACE: &str = "io.github.tnowad.Zalor.Status1";

/// The JSON of `status`; `names` says whether chat names may be in it.
fn payload(status: &ShellStatus, names: bool) -> String {
    let signed_in = status.signed_in;
    let chats: Vec<serde_json::Value> = if names && signed_in && !status.locked {
        status
            .top_unread
            .iter()
            .map(|c| serde_json::json!({ "name": c.name, "count": c.count }))
            .collect()
    } else {
        Vec::new()
    };
    serde_json::json!({
        "signed_in": signed_in,
        "unread": if signed_in { status.unread } else { 0 },
        "locked": status.locked,
        "chats": chats,
    })
    .to_string()
}

/// The publishing side, fed by the desktop integration.
pub struct BarStatus {
    updates: std::sync::mpsc::Sender<String>,
    status: Option<ShellStatus>,
    names: bool,
    sent: String,
}

impl BarStatus {
    /// Serves on a thread of its own. The name is taken with the first status, so a reader never
    /// sees a made-up "signed out". `None` where there is no session bus to serve on (not Linux,
    /// or no thread).
    pub fn spawn(shell: ShellSender) -> Option<Self> {
        let (updates, rx) = std::sync::mpsc::channel();
        #[cfg(target_os = "linux")]
        {
            std::thread::Builder::new()
                .name("zalor-bar".into())
                .spawn(move || {
                    if let Err(e) = imp::serve(&rx, shell) {
                        log::debug!("the status for bars is not offered: {e}");
                    }
                })
                .map_err(|e| log::debug!("cannot start the bar status thread: {e}"))
                .ok()?;
            Some(Self {
                updates,
                status: None,
                names: false,
                sent: String::new(),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (shell, rx, updates);
            None
        }
    }

    /// The app's status changed.
    pub fn update(&mut self, status: &ShellStatus, names: bool) {
        self.status = Some(status.clone());
        self.names = names;
        self.publish();
    }

    /// The preview settings changed.
    pub fn set_names(&mut self, names: bool) {
        self.names = names;
        self.publish();
    }

    fn publish(&mut self) {
        let Some(status) = &self.status else {
            return;
        };
        let json = payload(status, self.names);
        if json != self.sent {
            self.sent.clone_from(&json);
            // The thread is gone where there is no bus: nothing to tell then.
            let _ = self.updates.send(json);
        }
    }
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::needless_pass_by_value,
    clippy::unused_self,
    reason = "zbus passes arguments by value and by name"
)]
mod imp {
    use std::sync::mpsc::Receiver;

    use zalor_ui::{ShellRequest, ShellSender};

    use super::{BUS_NAME, PATH};

    struct Status {
        json: String,
        shell: ShellSender,
    }

    #[zbus::interface(name = "io.github.tnowad.Zalor.Status1")]
    impl Status {
        #[zbus(name = "Status")]
        fn status(&self) -> String {
            self.json.clone()
        }

        /// What the tray's icon does when clicked.
        fn toggle(&self) {
            self.shell.send(ShellRequest::ToggleVisible);
        }

        #[zbus(signal)]
        async fn changed(
            emitter: &zbus::object_server::SignalEmitter<'_>,
            json: &str,
        ) -> zbus::Result<()>;
    }

    /// Returns when the publishing side is dropped.
    pub(super) fn serve(updates: &Receiver<String>, shell: ShellSender) -> zbus::Result<()> {
        let Ok(json) = updates.recv() else {
            return Ok(());
        };
        let conn = zbus::blocking::connection::Builder::session()?
            .serve_at(PATH, Status { json, shell })?
            .name(BUS_NAME)?
            .build()?;
        let object = conn.object_server().interface::<_, Status>(PATH)?;
        for json in updates {
            object.get_mut().json.clone_from(&json);
            zbus::block_on(Status::changed(object.signal_emitter(), &json))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::ConvId;
    use zalor_ui::UnreadConv;

    use super::*;
    #[cfg(target_os = "linux")]
    use zalor_ui::ShellRequest;

    fn status() -> ShellStatus {
        ShellStatus {
            signed_in: true,
            unread: 3,
            top_unread: std::sync::Arc::from([UnreadConv {
                conv: ConvId::new("g1"),
                name: "A & B".into(),
                count: 3,
            }]),
            ..ShellStatus::default()
        }
    }

    fn parsed(status: &ShellStatus, names: bool) -> serde_json::Value {
        serde_json::from_str(&payload(status, names)).unwrap()
    }

    #[test]
    fn names_only_where_previews_allow_and_the_app_is_not_locked() {
        assert_eq!(parsed(&status(), true)["chats"][0]["name"], "A & B");
        assert_eq!(parsed(&status(), false)["chats"], serde_json::json!([]));
        let locked = ShellStatus {
            locked: true,
            ..status()
        };
        assert_eq!(parsed(&locked, true)["chats"], serde_json::json!([]));
        assert_eq!(parsed(&locked, true)["unread"], 3);
        let out = ShellStatus {
            signed_in: false,
            ..status()
        };
        assert_eq!(parsed(&out, true)["unread"], 0);
        assert_eq!(parsed(&out, true)["chats"], serde_json::json!([]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_name_answers_signals_changes_and_toggles() {
        crate::test_bus::on_a_private_bus(
            "bar_status::tests::the_name_answers_signals_changes_and_toggles",
            || {
                let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
                let mut bar = BarStatus::spawn(shell).unwrap();
                bar.update(&status(), true);
                let conn = zbus::blocking::Connection::session().unwrap();
                let proxy = zbus::blocking::Proxy::new(&conn, BUS_NAME, PATH, INTERFACE).unwrap();
                let read = || {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    loop {
                        match proxy.call::<_, _, String>("Status", &()) {
                            Ok(json) => return json,
                            Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
                        }
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                };
                assert_eq!(read(), payload(&status(), true));
                let mut changes = proxy.receive_signal("Changed").unwrap();
                bar.set_names(false);
                let body = changes.next().unwrap().body();
                assert_eq!(
                    body.deserialize::<String>().unwrap(),
                    payload(&status(), false)
                );
                assert_eq!(read(), payload(&status(), false));
                proxy.call::<_, _, ()>("Toggle", &()).unwrap();
                assert_eq!(requests.try_recv().unwrap(), ShellRequest::ToggleVisible);
            },
        );
    }
}
