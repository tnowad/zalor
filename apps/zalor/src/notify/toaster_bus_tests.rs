//! The toaster against a made-up notification service on a private bus: one that signals only
//! the connection that sent `Notify`, as GNOME and dunst do, and one that signals everybody.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use zalor_model::ConvId;
use zalor_ui::desktop_prefs::SoundChoice;
use zalor_ui::{CallNotice, ShellRequest};
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::OwnedValue;

use super::SystemToaster;
use crate::notify::testing::notice;
use crate::notify::{ShowOptions, Toast, Toaster};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const INSIDE: &str = "ZALOR_TEST_PRIVATE_BUS";

/// One `Notify` as the service got it.
struct Sent {
    sender: String,
    id: u32,
    replaces: u32,
    actions: Vec<String>,
    hints: Vec<String>,
}

type NotifyBody = (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<String, OwnedValue>,
    i32,
);

struct Server {
    conn: Connection,
    sent: Receiver<Sent>,
    /// The ids it was told to close.
    closed: Receiver<u32>,
    /// Signals go to the sender of the notification alone.
    only_sender: bool,
}

impl Server {
    fn start(only_sender: bool) -> Self {
        let conn = Connection::session().unwrap();
        let messages = MessageIterator::from(&conn);
        conn.request_name(NAME).unwrap();
        let (tx, sent) = mpsc::channel();
        let (closing, closed) = mpsc::channel();
        let answering = conn.clone();
        thread::spawn(move || {
            let mut next = 0;
            for message in messages {
                let Ok(message) = message else { return };
                let header = message.header();
                match header.member().map(zbus::names::MemberName::as_str) {
                    Some("GetCapabilities") => {
                        let caps = ["actions", "body", "inline-reply"];
                        answering.reply(&header, &(&caps[..],)).unwrap();
                    }
                    Some("CloseNotification") => {
                        let (id,): (u32,) = message.body().deserialize().unwrap();
                        let _ = closing.send(id);
                        answering.reply(&header, &()).unwrap();
                    }
                    Some("Notify") => {
                        let body: NotifyBody = message.body().deserialize().unwrap();
                        let id = if body.1 == 0 {
                            next += 1;
                            next
                        } else {
                            body.1
                        };
                        answering.reply(&header, &(id,)).unwrap();
                        let _ = tx.send(Sent {
                            sender: header.sender().unwrap().to_string(),
                            id,
                            replaces: body.1,
                            actions: body.5,
                            hints: body.6.into_keys().collect(),
                        });
                    }
                    _ => {}
                }
            }
        });
        Self {
            conn,
            sent,
            closed,
            only_sender,
        }
    }

    fn notified(&self) -> Sent {
        self.sent.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn emit<B>(&self, to: &Sent, member: &str, body: &B)
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let dest = self.only_sender.then_some(to.sender.as_str());
        self.conn
            .emit_signal(dest, PATH, NAME, member, body)
            .unwrap();
    }

    fn invoke(&self, to: &Sent, action: &str) {
        self.emit(to, "ActionInvoked", &(to.id, action));
    }

    /// Goes away, as a shell that is restarted does.
    fn stop(self) {
        self.conn.release_name(NAME).unwrap();
    }
}

fn next(requests: &Receiver<ShellRequest>) -> ShellRequest {
    requests.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn everything(only_sender: bool) {
    let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
    let mut toaster = SystemToaster::new(shell);
    let server = Server::start(only_sender);
    let options = ShowOptions {
        preview: true,
        sound: SoundChoice::Off,
    };
    let toast = |conv| Toast::Conversation {
        latest: notice(conv, "hi"),
        count: 1,
    };
    let (a, b) = (ConvId::new("g1"), ConvId::new("g2"));

    toaster.show(&toast("g1"), options);
    let first = server.notified();
    assert!(first.actions.iter().any(|x| x == "inline-reply"));
    for hint in ["x-canonical-private-synchronous", "desktop-entry"] {
        assert!(first.hints.iter().any(|h| h == hint), "{hint}");
    }
    // A click, with the token that lets the window take focus.
    server.emit(&first, "ActivationToken", &(first.id, "token-1"));
    // Another thread takes it in: on a busy machine it needs a head start.
    thread::sleep(Duration::from_secs(1));
    server.invoke(&first, "default");
    assert_eq!(
        next(&requests),
        ShellRequest::ActivationToken("token-1".into())
    );
    assert_eq!(next(&requests), ShellRequest::OpenConversation(a.clone()));
    server.invoke(&first, "mark-read");
    assert_eq!(next(&requests), ShellRequest::MarkRead(a.clone()));
    server.emit(&first, "NotificationReplied", &(first.id, "typed"));
    assert_eq!(
        next(&requests),
        ShellRequest::Reply {
            conv: a.clone(),
            text: "typed".into()
        }
    );
    // A new message replaces it; closing it makes the next one new.
    toaster.show(&toast("g1"), options);
    assert_eq!(server.notified().replaces, first.id);
    server.emit(&first, "NotificationClosed", &(first.id, 2u32));
    // Signals are handled in order: once this click arrives, the closing was seen.
    toaster.show(&toast("g2"), options);
    let second = server.notified();
    server.invoke(&second, "default");
    assert_eq!(next(&requests), ShellRequest::OpenConversation(b.clone()));
    toaster.show(&toast("g1"), options);
    assert_eq!(server.notified().replaces, 0);

    // An id zalor did not send is nobody's.
    server.emit(&second, "ActionInvoked", &(4_000u32, "default"));

    for (call_id, action, want) in [
        (1, "accept", ShellRequest::AnswerCall { call_id: 1 }),
        (2, "decline", ShellRequest::DeclineCall { call_id: 2 }),
    ] {
        toaster.call(&CallNotice::Incoming {
            call_id,
            conv: a.clone(),
            peer_name: "Lan".into(),
            video: false,
            group: false,
        });
        let ringing = server.notified();
        server.invoke(&ringing, action);
        assert_eq!(next(&requests), want);
    }

    // The restarted service counts from 1 again, and is the one listened to.
    server.stop();
    let server = Server::start(only_sender);
    toaster.show(&toast("g3"), options);
    let again = server.notified();
    server.invoke(&again, "default");
    assert_eq!(
        next(&requests),
        ShellRequest::OpenConversation(ConvId::new("g3"))
    );
}

/// A restarted service gives the ringing call the number a chat's notification had before.
#[test]
fn after_a_restart_a_message_does_not_take_a_ringing_calls_place() {
    on_a_private_bus(
        "after_a_restart_a_message_does_not_take_a_ringing_calls_place",
        || {
            let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
            let mut toaster = SystemToaster::new(shell);
            let options = ShowOptions {
                preview: true,
                sound: SoundChoice::Off,
            };
            let toast = Toast::Conversation {
                latest: notice("g1", "hi"),
                count: 1,
            };
            let server = Server::start(true);
            toaster.show(&toast, options);
            let before = server.notified();
            let ring = |toaster: &mut SystemToaster, server: &Server, call_id| {
                toaster.call(&CallNotice::Incoming {
                    call_id,
                    conv: ConvId::new("a"),
                    peer_name: "Lan".into(),
                    video: false,
                    group: false,
                });
                let ringing = server.notified();
                assert_eq!(ringing.id, before.id, "the number is taken again");
                ringing
            };
            // A new message must not replace the call that has the old number now.
            server.stop();
            let server = Server::start(true);
            let ringing = ring(&mut toaster, &server, 1);
            toaster.show(&toast, options);
            assert_eq!(server.notified().replaces, 0);
            server.invoke(&ringing, "accept");
            assert_eq!(next(&requests), ShellRequest::AnswerCall { call_id: 1 });
            // Nor may reading the chat close it.
            server.stop();
            let server = Server::start(true);
            toaster.show(&toast, options);
            assert_eq!(server.notified().id, before.id);
            server.stop();
            let server = Server::start(true);
            ring(&mut toaster, &server, 2);
            toaster.close_read(&[ConvId::new("g1")]);
            assert_eq!(server.closed.try_recv().ok(), None);
        },
    );
}

/// Runs `name` again inside `dbus-run-session`, never on the user's own bus.
fn on_a_private_bus(name: &str, run: impl FnOnce()) {
    if std::env::var_os(INSIDE).is_some() {
        run();
        return;
    }
    let out = std::process::Command::new("dbus-run-session")
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args([
            &format!("notify::toaster::bus_tests::{name}"),
            "--exact",
            "--nocapture",
        ])
        .env(INSIDE, "1")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output();
    let Ok(out) = out else {
        eprintln!("skipped: no dbus-run-session here");
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_service_that_never_answers_does_not_hang_the_notifier() {
    on_a_private_bus(
        "a_service_that_never_answers_does_not_hang_the_notifier",
        || {
            let silent = Connection::session().unwrap();
            silent.request_name(NAME).unwrap();
            let (done, returned) = mpsc::channel();
            thread::spawn(move || {
                let (shell, _requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
                let toast = Toast::Conversation {
                    latest: notice("g1", "hi"),
                    count: 1,
                };
                let options = ShowOptions {
                    preview: true,
                    sound: SoundChoice::Off,
                };
                let mut toaster = SystemToaster::new(shell);
                toaster.show(&toast, options);
                // A ringing call stops ringing too: the thread comes back from each call.
                toaster.call(&CallNotice::Incoming {
                    call_id: 1,
                    conv: ConvId::new("g1"),
                    peer_name: "Lan".into(),
                    video: false,
                    group: false,
                });
                toaster.ring(None);
                toaster.update_available("9.9.9");
                let _ = done.send(());
            });
            returned.recv_timeout(Duration::from_secs(120)).unwrap();
        },
    );
}

#[test]
fn a_service_that_signals_only_the_sender() {
    on_a_private_bus("a_service_that_signals_only_the_sender", || {
        everything(true);
    });
}

#[test]
fn a_service_that_signals_everybody() {
    on_a_private_bus("a_service_that_signals_everybody", || everything(false));
}
