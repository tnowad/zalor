//! Quitting cleanly when asked by a signal.
//!
//! `SIGTERM` (`systemctl stop`, `rc-service stop`, `sv down`, `s6-svc -d`, `kill`, the session
//! ending at logout), `SIGINT` (Ctrl+C in a terminal) and `SIGHUP` (the terminal closed) all
//! take the same path as Quit in the tray: [`ShellRequest::Quit`], so the window state, the
//! settings and the chat cache are written and the client signs off the realtime socket. The
//! shell's quit watchdog ends the process if the window does not take the request in time.
//!
//! A second signal while quitting exits at once, with the shell's conventional status
//! (128 + the signal number), for whoever is impatient or for a stop that hangs.
//!
//! The signals are taken on a thread with a small tokio runtime of its own (tokio is already
//! here for the client; its `signal` feature installs ordinary handlers through
//! `signal-hook-registry`). Child processes (`xdg-open`, `makoctl`) are not affected: handlers
//! reset to the default on `exec`, unlike a blocked signal mask.

use zalor_ui::{ShellRequest, ShellSender};

/// Starts listening. Without Unix signals (Windows) nothing happens.
pub fn spawn(shell: ShellSender) {
    #[cfg(unix)]
    unix::spawn(shell);
    #[cfg(not(unix))]
    let _ = shell;
}

/// The exit status a shell reports for death by signal `number`.
pub fn exit_status(number: i32) -> i32 {
    128 + number
}

/// What to do with a signal: the first asks the app to quit, any later one exits at once.
#[derive(Debug, Default)]
pub struct Policy {
    asked: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Quit,
    ExitNow,
}

impl Policy {
    pub fn on_signal(&mut self) -> Step {
        if std::mem::replace(&mut self.asked, true) {
            Step::ExitNow
        } else {
            Step::Quit
        }
    }
}

/// Handles one signal: quits, or exits on a repeat.
fn handle(policy: &mut Policy, name: &str, number: i32, shell: &ShellSender) {
    match policy.on_signal() {
        Step::Quit => {
            log::info!("{name} received; quitting");
            crate::service::stopping();
            if !shell.send(ShellRequest::Quit) {
                // The window side is gone already; nothing would act on the request.
                zalor_ui::diagnostics::crash::clean_exit();
                std::process::exit(exit_status(number));
            }
        }
        Step::ExitNow => {
            log::warn!("{name} received again while quitting; exiting now");
            zalor_ui::diagnostics::crash::clean_exit();
            std::process::exit(exit_status(number));
        }
    }
}

#[cfg(unix)]
mod unix {
    use tokio::signal::unix::{SignalKind, signal};
    use zalor_ui::ShellSender;

    use super::{Policy, handle};

    // The numbers are the same on every Unix zalor builds for.
    const SIGHUP: i32 = 1;
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;

    pub(super) fn spawn(shell: ShellSender) {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
        {
            Ok(runtime) => runtime,
            Err(e) => {
                log::warn!("signals are not handled: {e}");
                return;
            }
        };
        // Registered here, before the thread starts, so a signal right after start-up is not
        // missed (the default action would kill the process without saving anything).
        let streams = runtime.block_on(async {
            Ok::<_, std::io::Error>((
                signal(SignalKind::terminate())?,
                signal(SignalKind::interrupt())?,
                signal(SignalKind::hangup())?,
            ))
        });
        let (mut term, mut int, mut hup) = match streams {
            Ok(streams) => streams,
            Err(e) => {
                log::warn!("signals are not handled: {e}");
                return;
            }
        };
        let started = std::thread::Builder::new()
            .name("zalor-signals".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut policy = Policy::default();
                    loop {
                        tokio::select! {
                            _ = term.recv() => handle(&mut policy, "SIGTERM", SIGTERM, &shell),
                            _ = int.recv() => handle(&mut policy, "SIGINT", SIGINT, &shell),
                            _ = hup.recv() => handle(&mut policy, "SIGHUP", SIGHUP, &shell),
                        }
                    }
                });
            });
        if let Err(e) = started {
            log::warn!("signals are not handled: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_signal_quits_and_the_next_exits() {
        let mut policy = Policy::default();
        assert_eq!(policy.on_signal(), Step::Quit);
        assert_eq!(policy.on_signal(), Step::ExitNow);
        assert_eq!(policy.on_signal(), Step::ExitNow);
    }

    #[test]
    fn exit_statuses_follow_the_shell() {
        assert_eq!(exit_status(15), 143);
        assert_eq!(exit_status(2), 130);
    }
}
