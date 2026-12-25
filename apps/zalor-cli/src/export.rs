//! `zalor export`: the app's chat export from the command line, from what is on this device.

use std::io::{IsTerminal as _, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, bail};
use zalo_client::Transport as _;
use zalor_export::{
    Chat, Formats, Include, Options, Target, Watch, is_cancelled, run as write_export,
    wanted_download,
};
use zalor_model::UserId;
use zalor_model::storage::FilePrefs;
use zalor_ui::export_ui::UiWords;

use crate::chat::Ctx;
use crate::cli::{ExportArgs, Format, Language};
use crate::exit::{EXIT_CANCELLED, EXIT_NOT_FOUND, Failure};
use crate::local::Local;
use crate::read::{now_ms, range};
use crate::secret;

/// Between two downloads.
const DOWNLOAD_GAP: Duration = Duration::from_secs(1);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(10);
/// The hosts of Zalo's media (docs/re/message-types.md §3).
const MEDIA_HOSTS: [&str; 4] = ["zdn.vn", "zadn.vn", "dlfl.vn", "dlmd.me"];

fn formats(chosen: &[Format]) -> Formats {
    if chosen.is_empty() {
        return Formats::default();
    }
    Formats {
        html: chosen.contains(&Format::Html),
        text: chosen.contains(&Format::Text),
        json: chosen.contains(&Format::Json),
    }
}

fn target(args: &ExportArgs) -> anyhow::Result<Target> {
    let zip = args
        .output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let elsewhere = args.ask_password || args.password_file.is_some();
    if !zip {
        // Said before anything is asked for or read.
        if args.password.is_some() || elsewhere {
            bail!("only a zip file can have a password: name the output something.zip");
        }
        return Ok(Target::Folder(args.output.clone()));
    }
    if args.output.exists() {
        bail!("{} exists already", args.output.display());
    }
    let password = if args.ask_password {
        Some(secret::ask_new("Password of the zip file", secret::ask)?)
    } else if let Some(file) = &args.password_file {
        Some(secret::from_file(file)?)
    } else {
        args.password.clone()
    };
    // `--password "$UNSET"` must not end in a file that is not encrypted.
    if password.as_deref() == Some("") {
        bail!("the password is empty");
    }
    Ok(Target::Zip {
        path: args.output.clone(),
        password,
    })
}

/// Whether `url` is a media address an export may fetch: Zalo's own, over HTTPS, not an
/// encrypted chat's file (this tool cannot decrypt those).
fn fetchable(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') || url.contains("e2esession") {
        return false;
    }
    let host = authority.split(':').next().unwrap_or_default();
    MEDIA_HOSTS
        .iter()
        .any(|h| host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.')))
}

/// Downloads the missing voice messages and files into `dir`, one at a time. Photos and videos
/// are left to the app, which knows in which chats sharing is blocked.
fn download(
    local: &mut Local,
    chats: &[Chat],
    options: &Options,
    dir: &std::path::Path,
    cancel: &AtomicBool,
) -> anyhow::Result<()> {
    let include = Include {
        pictures: false,
        videos: false,
        ..options.include
    };
    let prefs = FilePrefs::default();
    let mut wanted = Vec::new();
    for chat in chats {
        for m in local.history(&chat.id).iter() {
            let ts = m.ts.millis();
            if options.from.is_some_and(|f| ts < f) || options.to.is_some_and(|t| ts >= t) {
                continue;
            }
            if let Some((url, _)) = wanted_download(&m.body, include, &prefs, chat.protected)
                && fetchable(&url)
                && zalor_export::Source::local_file(local, &url).is_none()
                && !wanted.contains(&url)
            {
                wanted.push(url);
            }
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let ctx = Ctx::open()?;
    let runtime = crate::runtime()?;
    let limit = prefs.auto_download_max_bytes();
    let total = wanted.len();
    for (n, url) in wanted.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        eprintln!("Downloading {} of {total}...", n + 1);
        let parsed = url.parse().context("a media address")?;
        let got = runtime.block_on(ctx.client.transport().get_bytes_progress(
            parsed,
            DOWNLOAD_TIMEOUT,
            limit,
            &|_, _| {},
        ));
        match got {
            Ok((200..=299, bytes)) => {
                let path = dir.join(n.to_string());
                std::fs::write(&path, bytes).context("keeping a downloaded file")?;
                local.fetched.insert(url, path);
            }
            // The address is left out of the message: it can open the file.
            Ok((status, _)) => eprintln!("warning: a file is not available (HTTP {status})"),
            Err(_) => eprintln!("warning: a file could not be downloaded"),
        }
        std::thread::sleep(DOWNLOAD_GAP);
    }
    Ok(())
}

/// Where `--download` keeps media, which can be of private chats: the system's temporary
/// folder is everybody's, so this one is closed to others.
fn downloads_folder() -> std::io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    builder.tempdir()
}

/// Ctrl-C sets the flag instead of ending the process, so that a half export is removed. A
/// second one ends it at once: what is left then has partial names only.
fn cancel_on_ctrl_c() -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::spawn(move || {
        let Ok(runtime) = crate::runtime() else {
            return;
        };
        runtime.block_on(async {
            if tokio::signal::ctrl_c().await.is_ok() {
                flag.store(true, Ordering::Relaxed);
                if tokio::signal::ctrl_c().await.is_ok() {
                    std::process::exit(EXIT_CANCELLED.into());
                }
            }
        });
    });
    cancel
}

fn cancelled() -> anyhow::Error {
    Failure::err(EXIT_CANCELLED, "Cancelled; nothing was written.")
}

/// What `args` ask for, within what may leave this device.
fn options(args: &ExportArgs, local: &Local, range: (Option<i64>, Option<i64>)) -> Options {
    let mut options = Options::new(UserId::new(local.uid.as_str()), now_ms());
    options.formats = formats(&args.format);
    options.include = Include {
        pictures: !args.no_pictures,
        videos: !args.no_videos,
        voice: !args.no_voice,
        files: !args.no_files,
    };
    // A chat that blocks sharing keeps its photos and videos; unknown, they all stay.
    if !local.blocking_known() && (options.include.pictures || options.include.videos) {
        options.include.pictures = false;
        options.include.videos = false;
        eprintln!(
            "Note: in which chats sharing is blocked is not known on this device, so photos, \
             stickers and videos are left out. Add --online to include them."
        );
    }
    options.initials = args.initials;
    (options.from, options.to) = range;
    options
}

pub fn run(args: &ExportArgs) -> anyhow::Result<()> {
    let target = target(args)?;
    let (from, to) = range(&args.range)?;
    let mut local = Local::open(&args.access)?;
    if args.access.online {
        local.ask_blocking()?;
    }
    let chats: Vec<Chat> = if args.all {
        local
            .chats()?
            .into_iter()
            .map(|c| {
                let (group, id) = crate::local::parts(&c.conv);
                local.chat(group, id)
            })
            .collect::<anyhow::Result<_>>()?
    } else {
        args.user
            .iter()
            .map(|id| local.chat(false, id))
            .chain(args.group.iter().map(|id| local.chat(true, id)))
            .collect::<anyhow::Result<_>>()?
    };
    if chats.iter().all(|c| local.history(&c.id).is_empty()) {
        return Err(Failure::err(
            EXIT_NOT_FOUND,
            "No messages of those chats on this device.",
        ));
    }
    let options = options(args, &local, (from, to));
    let lang = match args.lang {
        Some(Language::En) => zalor_ui::Lang::En,
        Some(Language::Vi) => zalor_ui::Lang::Vi,
        None => zalor_ui::i18n::detect_system(),
    };
    if !matches!(
        &target,
        Target::Zip {
            password: Some(_),
            ..
        }
    ) {
        eprintln!(
            "Note: the export is not encrypted. Which chats are end-to-end encrypted is not \
             known to this command: their messages are readable in it like all others."
        );
    }
    let cancel = cancel_on_ctrl_c();
    let downloads = downloads_folder().context("making a folder for downloads")?;
    if args.download {
        download(&mut local, &chats, &options, downloads.path(), &cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
    }
    let show = std::io::stderr().is_terminal();
    let summary = write_export(
        &local,
        &UiWords(lang),
        &chats,
        &options,
        &target,
        Watch {
            cancel: &cancel,
            progress: &mut |p| {
                if show {
                    eprint!("\r{} messages written", p.done);
                    drop(std::io::stderr().flush());
                }
            },
        },
    );
    if show {
        eprintln!();
    }
    let summary = match summary {
        Ok(summary) => summary,
        Err(e) if is_cancelled(&e) => return Err(cancelled()),
        Err(e) => return Err(e).context("writing the export"),
    };
    println!(
        "{} message(s) of {} chat(s) and {} file(s) written to {}",
        summary.messages,
        chats.len(),
        summary.media,
        args.output.display()
    );
    if summary.missing > 0 {
        println!("{} file(s) are not on this device.", summary.missing);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_zalos_media_is_fetched() {
        assert!(fetchable("https://f1.zdn.vn/a.jpg"));
        assert!(fetchable("https://x.dlfl.vn:443/a?b=1"));
        for no in [
            "http://f1.zdn.vn/a",
            "https://zdn.vn.evil.example/a",
            "https://evilzdn.vn/a",
            "https://evil.example/?u=.zdn.vn",
            "https://f.zdn.vn@evil.example/a",
            "https://f.zdn.vn/a?e2esession=k",
        ] {
            assert!(!fetchable(no), "{no}");
        }
    }
}

#[cfg(all(test, unix))]
mod permission_tests {
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn the_folder_for_downloads_is_closed_to_others() {
        let dir = super::downloads_folder().expect("a folder");
        let mode = std::fs::metadata(dir.path())
            .expect("it exists")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}

#[cfg(test)]
mod password_tests {
    use clap::Parser as _;

    use super::*;
    use crate::cli::{Cli, Command};

    #[test]
    fn a_password_file_encrypts_the_zip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pw");
        std::fs::write(&file, "correct horse\n").unwrap();
        let target_of = |out: &str| {
            let out = dir.path().join(out).display().to_string();
            let file = file.display().to_string();
            let line = [
                "zalor",
                "export",
                "--all",
                "-o",
                &out,
                "--password-file",
                &file,
            ];
            let Command::Export(args) = Cli::try_parse_from(line).unwrap().command else {
                panic!("an export")
            };
            target(&args)
        };
        let Ok(Target::Zip { password, .. }) = target_of("a.zip") else {
            panic!("a zip")
        };
        assert_eq!(password.as_deref(), Some("correct horse"));
        // A folder cannot be encrypted: that is said, not passed over.
        assert!(target_of("folder").is_err());
        std::fs::write(&file, "\n").unwrap();
        assert!(target_of("b.zip").is_err());
    }
}
