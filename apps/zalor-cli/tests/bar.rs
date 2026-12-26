//! `zalor bar --follow` against a stand-in for the app on a private session bus: not running,
//! started, changed, quit, started again. Never the user's own bus.
#![cfg(target_os = "linux")]

use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const INSIDE: &str = "ZALOR_TEST_PRIVATE_BUS";
const NAME: &str = "io.github.tnowad.Zalor.Status";
const PATH: &str = "/io/github/tnowad/Zalor/Status";

struct App(String);

#[zbus::interface(name = "io.github.tnowad.Zalor.Status1")]
impl App {
    #[zbus(name = "Status")]
    fn status(&self) -> String {
        self.0.clone()
    }

    #[zbus(signal)]
    async fn changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        json: &str,
    ) -> zbus::Result<()>;
}

fn status(unread: u32) -> String {
    format!(r#"{{"signed_in":true,"unread":{unread},"locked":false,"chats":[]}}"#)
}

fn start_app(unread: u32) -> zbus::blocking::Connection {
    zbus::blocking::connection::Builder::session()
        .unwrap()
        .serve_at(PATH, App(status(unread)))
        .unwrap()
        .name(NAME)
        .unwrap()
        .build()
        .unwrap()
}

fn next(lines: &Receiver<String>) -> String {
    lines.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[test]
fn follows_the_app_through_a_restart() {
    if std::env::var_os(INSIDE).is_none() {
        let out = Command::new("dbus-run-session")
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args([
                "follows_the_app_through_a_restart",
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
        return;
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_zalor"))
        .args(["bar", "--follow"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let run = std::panic::catch_unwind(|| {
        assert_eq!(next(&lines), "");
        let app = start_app(2);
        assert_eq!(next(&lines), "2");
        let object = app.object_server().interface::<_, App>(PATH).unwrap();
        object.get_mut().0 = status(5);
        zbus::block_on(App::changed(object.signal_emitter(), &status(5))).unwrap();
        assert_eq!(next(&lines), "5");
        app.close().unwrap();
        assert_eq!(next(&lines), "");
        let _again = start_app(1);
        assert_eq!(next(&lines), "1");
    });
    child.kill().unwrap();
    child.wait().unwrap();
    run.unwrap();
}
