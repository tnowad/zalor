//! `zalor bar`: the running app's unread count, formatted for status bars (docs/bars.md).
//!
//! Reads only the session bus, where the app publishes it (`apps/zalor/src/bar_status.rs`):
//! no network, no session file, no account.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::json;

use crate::cli::{BarArgs, BarFormat};

#[derive(Clone, Debug, Default, Deserialize)]
struct Status {
    signed_in: bool,
    unread: u32,
    locked: bool,
    chats: Vec<Chat>,
}

#[derive(Clone, Debug, Deserialize)]
struct Chat {
    name: String,
    count: u32,
}

/// One line of output for `status`; `None` means the app is not running.
fn line(status: Option<&Status>, args: &BarArgs) -> String {
    let signed_in = status.filter(|s| s.signed_in);
    let unread = signed_in.map_or(0, |s| s.unread);
    let shown = signed_in.filter(|_| unread > 0 || !args.hide_zero);
    let prefix = args.prefix.as_deref().unwrap_or_default();
    let text = shown.map_or_else(String::new, |_| one_line(&format!("{prefix}{unread}")));
    let state = match status {
        None => "stopped",
        Some(s) if !s.signed_in => "signed-out",
        Some(s) if s.locked => "locked",
        Some(_) if unread > 0 => "unread",
        Some(_) => "read",
    };
    match args.format {
        BarFormat::Text | BarFormat::Polybar => text,
        BarFormat::I3blocks => json!({ "full_text": text, "short_text": text }).to_string(),
        BarFormat::Json => json!({
            "running": status.is_some(),
            "signed_in": signed_in.is_some(),
            "unread": unread,
            "locked": status.is_some_and(|s| s.locked),
            "chats": signed_in.map_or_else(Vec::new, |s| {
                s.chats
                    .iter()
                    .map(|c| json!({ "name": c.name, "count": c.count }))
                    .collect()
            }),
        })
        .to_string(),
        // Waybar reads Pango markup in both the text and the tooltip.
        BarFormat::Waybar => json!({
            "text": markup(&text),
            "alt": state,
            "class": state,
            "tooltip": markup(&tooltip(status)),
        })
        .to_string(),
    }
}

fn tooltip(status: Option<&Status>) -> String {
    let Some(status) = status else {
        return "zalor is not running".into();
    };
    if !status.signed_in {
        return "zalor is signed out".into();
    }
    let mut text = match status.unread {
        0 => "No unread messages".to_owned(),
        1 => "1 unread message".to_owned(),
        n => format!("{n} unread messages"),
    };
    for chat in &status.chats {
        text.push('\n');
        text.push_str(&one_line(&chat.name));
        let _ = write!(text, ": {}", chat.count);
    }
    text
}

/// A chat's name is someone else's text: it must not start a line of its own.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// i3blocks writes a click to a persistent block's input: the button's number, or with
/// `format=json` an object naming it.
fn is_left_click(input: &str) -> bool {
    let input = input.trim().trim_start_matches(',');
    input == "1"
        || serde_json::from_str::<serde_json::Value>(input)
            .is_ok_and(|v| v["button"].as_u64() == Some(1))
}

pub fn run(args: &BarArgs) -> anyhow::Result<()> {
    imp::run(args)
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub(super) fn run(_args: &crate::cli::BarArgs) -> anyhow::Result<()> {
        anyhow::bail!("`zalor bar` needs a Linux session bus")
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io::{BufRead as _, Write as _};

    use anyhow::Context as _;
    use zbus::MatchRule;
    use zbus::blocking::fdo::DBusProxy;
    use zbus::blocking::{Connection, MessageIterator};
    use zbus::message::Type;
    use zbus::names::{InterfaceName, MemberName};

    use super::{BarArgs, BarFormat, Status, is_left_click, line};

    const BUS_NAME: &str = "io.github.tnowad.Zalor.Status";
    const PATH: &str = "/io/github/tnowad/Zalor/Status";
    const INTERFACE: &str = "io.github.tnowad.Zalor.Status1";

    fn call(conn: &Connection, method: &str) -> zbus::Result<zbus::Message> {
        conn.call_method(Some(BUS_NAME), PATH, Some(INTERFACE), method, &())
    }

    /// `None` when the app is not running.
    fn current(conn: &Connection) -> Option<Status> {
        let reply = call(conn, "Status").ok()?;
        parse(&reply.body().deserialize::<String>().ok()?)
    }

    fn parse(json: &str) -> Option<Status> {
        serde_json::from_str(json).ok()
    }

    fn toggle(conn: &Connection) -> anyhow::Result<()> {
        call(conn, "Toggle")
            .map(drop)
            .context("zalor is not running")
    }

    /// Writes a line unless it repeats the last one. `false`: the reader is gone.
    fn print(last: &mut Option<String>, next: String) -> bool {
        if last.as_ref() == Some(&next) {
            return true;
        }
        let mut out = std::io::stdout().lock();
        let written = writeln!(out, "{next}").and_then(|()| out.flush());
        *last = Some(next);
        written.is_ok()
    }

    pub(super) fn run(args: &BarArgs) -> anyhow::Result<()> {
        let conn = Connection::session().context("no D-Bus session bus")?;
        if args.toggle {
            return toggle(&conn);
        }
        let mut last = None;
        if !args.follow {
            print(&mut last, line(current(&conn).as_ref(), args));
            return Ok(());
        }
        // Listening before the first question, so no change falls between the two.
        let messages = MessageIterator::from(&conn);
        let bus = DBusProxy::new(&conn)?;
        bus.add_match_rule(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender("org.freedesktop.DBus")?
                .interface("org.freedesktop.DBus")?
                .member("NameOwnerChanged")?
                .arg(0, BUS_NAME)?
                .build(),
        )?;
        bus.add_match_rule(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(BUS_NAME)?
                .path(PATH)?
                .interface(INTERFACE)?
                .member("Changed")?
                .build(),
        )?;
        if args.format == BarFormat::I3blocks {
            let conn = conn.clone();
            std::thread::spawn(move || {
                for input in std::io::stdin().lock().lines() {
                    let Ok(input) = input else { break };
                    if is_left_click(&input)
                        && let Err(e) = toggle(&conn)
                    {
                        log::warn!("{e:#}");
                    }
                }
            });
        }
        if !print(&mut last, line(current(&conn).as_ref(), args)) {
            return Ok(());
        }
        for message in messages {
            let message = message.context("the session bus went away")?;
            let header = message.header();
            if header.message_type() != Type::Signal {
                continue;
            }
            let interface = header.interface().map(InterfaceName::as_str);
            let member = header.member().map(MemberName::as_str);
            let status = match (interface, member) {
                (Some("org.freedesktop.DBus"), Some("NameOwnerChanged")) => {
                    let body = message.body();
                    let Ok((name, _, owner)) = body.deserialize::<(&str, &str, &str)>() else {
                        continue;
                    };
                    if name != BUS_NAME {
                        continue;
                    }
                    if owner.is_empty() {
                        None
                    } else {
                        current(&conn)
                    }
                }
                (Some(INTERFACE), Some("Changed")) => {
                    let Some(status) = message
                        .body()
                        .deserialize::<String>()
                        .ok()
                        .and_then(|json| parse(&json))
                    else {
                        continue;
                    };
                    Some(status)
                }
                _ => continue,
            };
            if !print(&mut last, line(status.as_ref(), args)) {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(format: BarFormat) -> BarArgs {
        BarArgs {
            format,
            follow: false,
            toggle: false,
            hide_zero: false,
            prefix: None,
        }
    }

    fn status(unread: u32) -> Status {
        Status {
            signed_in: true,
            unread,
            locked: false,
            chats: vec![Chat {
                name: "<b>A & B\nC".into(),
                count: unread,
            }],
        }
    }

    fn parsed(status: Option<&Status>, args: &BarArgs) -> serde_json::Value {
        serde_json::from_str(&line(status, args)).unwrap()
    }

    #[test]
    fn waybar_escapes_names_and_keeps_each_on_one_line() {
        let out = parsed(Some(&status(2)), &args(BarFormat::Waybar));
        assert_eq!(out["text"], "2");
        assert_eq!(out["class"], "unread");
        assert_eq!(out["tooltip"], "2 unread messages\n&lt;b&gt;A &amp; B C: 2");
    }

    #[test]
    fn nothing_is_shown_without_a_running_signed_in_app() {
        let out_of = Status::default();
        for status in [None, Some(&out_of)] {
            assert_eq!(line(status, &args(BarFormat::Text)), "");
            assert_eq!(line(status, &args(BarFormat::Polybar)), "");
            assert_eq!(parsed(status, &args(BarFormat::I3blocks))["full_text"], "");
            assert_eq!(parsed(status, &args(BarFormat::Waybar))["text"], "");
        }
        let json = parsed(None, &args(BarFormat::Json));
        assert_eq!(json["running"], false);
        assert_eq!(json["unread"], 0);
    }

    #[test]
    fn zero_can_be_hidden_and_the_prefix_goes_with_the_count() {
        let mut a = args(BarFormat::Text);
        a.prefix = Some("zalo ".into());
        assert_eq!(line(Some(&status(0)), &a), "zalo 0");
        a.hide_zero = true;
        assert_eq!(line(Some(&status(0)), &a), "");
        assert_eq!(line(Some(&status(4)), &a), "zalo 4");
    }

    #[test]
    fn i3blocks_clicks() {
        assert!(is_left_click("1"));
        assert!(is_left_click(r#"{"name":"zalor","button":1,"x":3}"#));
        assert!(!is_left_click("3"));
        assert!(!is_left_click(r#"{"button":4}"#));
        assert!(!is_left_click(""));
    }
}
