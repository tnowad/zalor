//! What a launch asks for besides "start": links, files and desktop actions.
//!
//! The command line of a second launch travels to the running instance
//! ([`crate::startup::single_instance`]) and goes through [`plan`] there, so the first launch and every
//! later one are read the same way. The desktop file wires them in (`packaging/linux`):
//!
//! - `%u` with `x-scheme-handler/zalo`: `zalo://...`, `https://zalo.me/g/<id>` (join a group),
//!   `https://zalo.me/<phone>` or `.../phone/<phone>` (look the number up, then Message or Add
//!   friend), `zalo://creategroup`. The original client reads the same forms (its
//!   `doActionWithUri`); `/alias/<name>` there needs the friend cache and is not handled.
//! - `%F` with file MIME types ("Open with" in a file manager): files open a "Send to..." picker.
//! - Desktop actions: `--new-message`, `--toggle-mute`, `--quit`.
//!
//! `--minimized` starts hidden in the tray. On a second launch it means "do not raise the
//! window" (that is what the autostart entry passes), unless it carries a link or file.

use std::path::{Path, PathBuf};

use crate::settings::SharedSettings;
use zalor_ui::{LaunchIntent, ShellRequest, ShellSender};

/// `--new-message`: the "New message" desktop action.
pub const NEW_MESSAGE_FLAG: &str = "--new-message";
/// `--toggle-mute`: the "Mute notifications for 1 hour" desktop action (a second one lifts it).
pub const TOGGLE_MUTE_FLAG: &str = "--toggle-mute";
/// `--quit`: the "Quit" desktop action.
pub const QUIT_FLAG: &str = "--quit";

/// How long the "mute" action silences message notifications.
pub const MUTE_FOR_MS: i64 = 60 * 60 * 1000;

/// What a command line decided. Order is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Window intents (links, files, new message).
    pub intents: Vec<LaunchIntent>,
    /// `--toggle-mute` was given.
    pub toggle_mute: bool,
    /// `--quit` was given.
    pub quit: bool,
    /// `--minimized` was given.
    pub minimized: bool,
}

impl Plan {
    /// Whether a second launch with this plan should bring the window forward: not for a bare
    /// `--minimized` (autostart), `--toggle-mute` or `--quit`.
    pub fn raises(&self) -> bool {
        !self.intents.is_empty() || !(self.minimized || self.toggle_mute || self.quit)
    }

    /// The window requests this plan makes, `Raise` first. `quit` and `toggle_mute` are not here:
    /// they are not window matters.
    pub fn requests(&self) -> Vec<ShellRequest> {
        let mut requests = Vec::new();
        if self.quit {
            return vec![ShellRequest::Quit];
        }
        if self.raises() {
            requests.push(ShellRequest::Raise);
        }
        requests.extend(self.intents.iter().cloned().map(ShellRequest::Launch));
        requests
    }

    /// What the very first launch asks of its own window: the intents only. It opens its window
    /// anyway (or stays in the tray for `--minimized`), so there is nothing to raise.
    pub fn own_requests(&self) -> Vec<ShellRequest> {
        self.intents
            .iter()
            .cloned()
            .map(ShellRequest::Launch)
            .collect()
    }
}

/// Carries out `requests` and the mute toggle of a plan: the window requests go to the UI, the
/// mute is stored in the settings (message notifications check it).
pub fn apply(
    plan: &Plan,
    requests: Vec<ShellRequest>,
    shell: &ShellSender,
    settings: &SharedSettings,
) {
    if plan.toggle_mute {
        let now_ms = crate::notify::Clock::now().now_ms;
        let muted = settings.update(|s| {
            s.toggle_pause(now_ms, MUTE_FOR_MS);
        });
        log::info!(
            "notifications muted for an hour: {}",
            muted.paused_at(now_ms)
        );
    }
    for request in requests {
        shell.send(request);
    }
}

/// Handles the launches that reach the running instance, on a thread of its own: the listener
/// thread of [`crate::startup::single_instance`] only queues them (the settings do not exist yet when it
/// starts).
pub fn spawn_worker(
    launches: std::sync::mpsc::Receiver<crate::startup::single_instance::Activation>,
    shell: ShellSender,
    settings: SharedSettings,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("zalor-launch".into())
        .spawn(move || {
            for launch in launches {
                let plan = plan(&launch.args);
                // The arguments can be chat links and file names; the token grants focus.
                log::info!(
                    "another launch: {} argument(s), token: {}",
                    launch.args.len(),
                    launch.token.is_some()
                );
                let mut requests = plan.requests();
                // The launcher's token goes right before the `Raise`, so the window takes focus.
                if let Some(token) = token_request(&plan, launch.token.as_deref()) {
                    requests.insert(0, token);
                }
                apply(&plan, requests, &shell, &settings);
            }
        })
        .map(drop)
}

/// The activation token a second launch brought, as the request that precedes its `Raise`; none
/// when the launch does not raise the window or came without a usable token.
pub fn token_request(plan: &Plan, token: Option<&str>) -> Option<ShellRequest> {
    let token = token.filter(|t| zalor_ui::usable_token(t))?;
    (plan.raises() && !plan.quit).then(|| ShellRequest::ActivationToken(token.to_owned()))
}

/// Reads a command line (without the program name).
pub fn plan(args: &[String]) -> Plan {
    let mut plan = Plan::default();
    let mut files = Vec::new();
    for arg in args {
        match arg.as_str() {
            crate::startup::autostart::MINIMIZED_FLAG => plan.minimized = true,
            NEW_MESSAGE_FLAG => plan.intents.push(LaunchIntent::NewMessage),
            TOGGLE_MUTE_FLAG => plan.toggle_mute = true,
            QUIT_FLAG => plan.quit = true,
            // The other flags (`--fake`, `--safe-mode`, ...) are for a fresh start.
            flag if flag.starts_with("--") => {}
            "" => {}
            other => {
                if let Some(intent) = link_intent(other) {
                    plan.intents.push(intent);
                } else if let Some(path) = file_arg(other) {
                    files.push(path);
                } else {
                    log::debug!("ignoring a launch argument");
                }
            }
        }
    }
    if !files.is_empty() {
        plan.intents.push(LaunchIntent::SendFiles(files));
    }
    plan
}

/// Makes relative file arguments absolute against `cwd`, so a second launch's paths mean the same
/// to the running instance, whose working directory is elsewhere. Flags and links stay as they
/// are.
pub fn absolutize(args: &[String], cwd: &Path) -> Vec<String> {
    args.iter()
        .map(|arg| {
            let is_path = !arg.is_empty()
                && !arg.starts_with('-')
                && !arg.contains("://")
                && !arg.starts_with("zalo:")
                && Path::new(arg).is_relative();
            if is_path {
                cwd.join(arg).to_string_lossy().into_owned()
            } else {
                arg.clone()
            }
        })
        .collect()
}

pub use zalor_model::links::{Link, parse_link};

fn link_intent(text: &str) -> Option<LaunchIntent> {
    Some(match parse_link(text)? {
        Link::Group(link) => LaunchIntent::JoinGroup(link),
        // The find page takes a username as it takes a number.
        Link::Phone(who) | Link::Username(who) => LaunchIntent::FindPhone(who),
        Link::CreateGroup => LaunchIntent::CreateGroup,
    })
}

/// A file argument: a path, or a `file://` URI as file managers and portals pass for `%u`.
/// Whether it is a readable file is checked when the picker opens.
fn file_arg(text: &str) -> Option<PathBuf> {
    if text.starts_with("file://") {
        return zalor_ui::path_from_uri(text);
    }
    if text.contains("://") {
        return None;
    }
    Path::new(text).is_absolute().then(|| PathBuf::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn links_in_every_spelling() {
        let group = Some(Link::Group("https://zalo.me/g/abcxyz".into()));
        for text in [
            "https://zalo.me/g/abcxyz",
            "http://zalo.me/g/abcxyz/",
            "https://www.zalo.me/g/abcxyz?x=1",
            "zalo://zalo.me/g/abcxyz",
            "zalo://g/abcxyz",
            "https://zaloapp.com/g/abcxyz",
        ] {
            assert_eq!(parse_link(text), group, "{text}");
        }
        for text in [
            "https://zalo.me/0912345678",
            "https://zalo.me/phone/0912345678",
            "zalo://phone/0912345678",
            "zalo://zalo.me/0912345678",
            "https://zalo.me/0%20912%20345%20678",
        ] {
            assert_eq!(
                parse_link(text),
                Some(Link::Phone("0912345678".into())),
                "{text}"
            );
        }
        assert_eq!(
            parse_link("https://zalo.me/+84912345678"),
            Some(Link::Phone("84912345678".into()))
        );
        assert_eq!(parse_link("zalo://creategroup"), Some(Link::CreateGroup));
        assert_eq!(
            parse_link("https://zalo.me/creategroup"),
            Some(Link::CreateGroup)
        );
    }

    #[test]
    fn things_that_are_not_zalo_links() {
        for text in [
            "https://example.com/g/abc",
            "https://zalo.me/",
            "https://zalo.me/g/",
            "https://zalo.me/alias/someone",
            "https://zalo.me/12345",
            "https://zalo.me.evil.com/g/abc",
            "https://evil.com/zalo.me/g/abc",
            "ftp://zalo.me/g/abc",
            "/home/me/a.txt",
            "",
        ] {
            assert_eq!(parse_link(text), None, "{text}");
        }
    }

    /// `path` (`/x/y`) as an absolute path of this system: Windows needs a drive.
    fn absolute(path: &str) -> String {
        if cfg!(windows) {
            format!("C:{path}")
        } else {
            path.to_owned()
        }
    }

    #[test]
    fn a_command_line_becomes_a_plan() {
        let a = absolute("/tmp/a.txt");
        let b_uri = if cfg!(windows) {
            "file:///C:/tmp/b%20c.txt"
        } else {
            "file:///tmp/b%20c.txt"
        };
        let p = plan(&args(&[
            "--fake",
            "https://zalo.me/g/abc",
            "zalo://phone/0912345678",
            &a,
            b_uri,
            "relative.txt",
            "https://example.com/x",
        ]));
        assert_eq!(
            p.intents,
            [
                LaunchIntent::JoinGroup("https://zalo.me/g/abc".into()),
                LaunchIntent::FindPhone("0912345678".into()),
                LaunchIntent::SendFiles(vec![a.clone().into(), absolute("/tmp/b c.txt").into()]),
            ]
        );
        assert!(p.raises());
        assert_eq!(
            p.requests().first(),
            Some(&ShellRequest::Raise),
            "a link raises the window first"
        );
    }

    #[test]
    fn relative_paths_are_made_absolute_before_the_hand_off() {
        let out = absolutize(
            &args(&[
                "a.txt",
                "--minimized",
                "https://zalo.me/g/x",
                "/abs",
                "zalo:g",
            ]),
            Path::new("/home/me"),
        );
        // The joined path has this system's separator.
        let joined = Path::new("/home/me").join("a.txt");
        assert_eq!(
            out,
            [
                joined.to_str().unwrap(),
                "--minimized",
                "https://zalo.me/g/x",
                "/abs",
                "zalo:g"
            ]
        );
    }

    #[test]
    fn a_second_launch_token_goes_before_the_raise_only_when_it_raises() {
        let tok = Some("tok_1");
        assert_eq!(
            token_request(&plan(&args(&[])), tok),
            Some(ShellRequest::ActivationToken("tok_1".into()))
        );
        assert_eq!(token_request(&plan(&args(&[])), None), None);
        assert_eq!(token_request(&plan(&args(&[])), Some("")), None);
        assert_eq!(token_request(&plan(&args(&["--minimized"])), tok), None);
        assert_eq!(token_request(&plan(&args(&[QUIT_FLAG])), tok), None);
        assert_eq!(token_request(&plan(&args(&[TOGGLE_MUTE_FLAG])), tok), None);
    }

    #[test]
    fn autostart_and_actions_do_not_raise() {
        assert!(!plan(&args(&["--minimized"])).raises());
        assert!(plan(&args(&[])).raises());
        assert!(!plan(&args(&[TOGGLE_MUTE_FLAG])).raises());
        assert!(plan(&args(&[TOGGLE_MUTE_FLAG])).toggle_mute);
        // A link on a minimized start still opens the window for it.
        assert!(plan(&args(&["--minimized", "zalo://creategroup"])).raises());
        assert_eq!(
            plan(&args(&[NEW_MESSAGE_FLAG])).requests(),
            [
                ShellRequest::Raise,
                ShellRequest::Launch(LaunchIntent::NewMessage)
            ]
        );
        assert_eq!(plan(&args(&[QUIT_FLAG])).requests(), [ShellRequest::Quit]);
        assert!(plan(&args(&["--minimized"])).requests().is_empty());
    }
}
