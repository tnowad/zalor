//! Auto-download: a file or voice message that arrives in real time is downloaded in the
//! background, up to 30 MB, so opening it later needs no wait (`docs/re/storage-management.md`).
//!
//! It goes where "open" puts files, `<data>/media/<uid>/ZaloDownloads/`, and into the download
//! index, so [`super::files::download`] reuses it, the 7-day shelf life applies and the storage
//! page counts it under the conversation. Pictures need nothing here (they are fetched to be
//! shown), videos are only prefetched when
//! turned on (the player then copies that file). Groups of more than 20 members are left alone.
//!
//! Only messages from others that arrive live are fetched: history loaded when a conversation
//! opens, and the account's own sends, are not.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use tokio::sync::Semaphore;
use zalo_client::Transport;
use zalo_realtime::ThreadKind;
use zalor_model::storage::{AUTO_DOWNLOAD_GROUP_MEMBERS, FilePrefs};
use zalor_model::{AttachmentKind, ClientEvent, MessageBody};

use super::{Live, download_index, file_prefs, files};

/// Downloads running at once.
const PARALLEL: usize = 2;

/// The URL and file name to prefetch for `body`, if the rules say so.
pub(in crate::real) fn wanted(prefs: &FilePrefs, body: &MessageBody) -> Option<(String, String)> {
    let MessageBody::Attachment(a) = body else {
        return None;
    };
    if !matches!(
        a.kind,
        AttachmentKind::File | AttachmentKind::Voice | AttachmentKind::Video { .. }
    ) {
        return None;
    }
    let url = a.url.clone().filter(|u| u.starts_with("http"))?;
    prefs
        .should_auto_download(&a.kind, &a.name, a.size)
        .then(|| (url, name_for(a)))
}

fn name_for(a: &zalor_model::Attachment) -> String {
    if a.name.trim().is_empty() {
        match a.kind {
            AttachmentKind::Voice => "voice.m4a".to_owned(),
            AttachmentKind::Video { .. } => "video.mp4".to_owned(),
            _ => "file".to_owned(),
        }
    } else {
        a.name.clone()
    }
}

/// Whether the chat is one auto-download applies to: not a group known to be large.
fn small_chat<T: Transport + 'static>(live: &Live<T>, thread: ThreadKind, id: &str) -> bool {
    thread == ThreadKind::User
        || live
            .list_cache()
            .groups
            .get(id)
            .is_none_or(|g| g.total_member <= AUTO_DOWNLOAD_GROUP_MEMBERS)
}

/// Starts the download of an incoming message, when auto-download wants it.
pub(in crate::real) fn consider<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    thread: ThreadKind,
    id: &str,
    body: &MessageBody,
) {
    if !small_chat(live, thread, id) {
        return;
    }
    let Some((url, name)) = wanted(&file_prefs::current(), body) else {
        return;
    };
    if live.sync_root.is_none() {
        return;
    }
    let live = live.clone();
    tokio::spawn(async move {
        static SLOTS: OnceLock<Semaphore> = OnceLock::new();
        let task = async {
            let Ok(_slot) = SLOTS
                .get_or_init(|| Semaphore::new(PARALLEL))
                .acquire()
                .await
            else {
                return;
            };
            if let Err(reason) = prefetch(&live, &url, &name).await {
                log::debug!("an auto-download failed: {reason}");
            }
        };
        live.fence.run(task).await;
    });
}

/// [`zalor_model::Command::KeepFile`]: [`prefetch`], with the end of it reported.
pub(in crate::real) fn keep<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    url: String,
    name: String,
) {
    let live = live.clone();
    tokio::spawn(async move {
        let task = async {
            if let Err(reason) = prefetch(&live, &url, &name).await {
                log::debug!("a download for keeping failed: {reason}");
            }
            let path = files::known_file(&live, &url)
                .await
                .map(|p| p.to_string_lossy().into_owned());
            live.emit(ClientEvent::FileKept {
                url: url.clone(),
                path,
            });
        };
        live.fence.run(task).await;
    });
}

async fn prefetch<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    url: &str,
    name: &str,
) -> Result<(), String> {
    let root = live.sync_root.clone().ok_or("no data directory")?;
    let dir = download_index::downloads_dir(&root, &live.uid).ok_or("bad account id")?;
    // Held until the file is indexed, so that opening it meanwhile waits instead of downloading.
    let claim = live.in_flight.claim(url).await;
    if files::known_file(live, url).await.is_some() {
        return Ok(());
    }
    let max = file_prefs::current().auto_download_max_bytes();
    let bytes = files::fetch_unasked(live, url, max).await?;
    if bytes.len() as u64 > max {
        return Err(format!("{} bytes is over the limit", bytes.len()));
    }
    let (live, url, name) = (live.clone(), url.to_owned(), files::safe_name(name));
    // The claim goes with the write: it outlives this future if that is dropped.
    tokio::task::spawn_blocking(move || {
        let written = live.fence.write(|| write(&live, &dir, &url, &name, &bytes));
        drop(claim);
        written.unwrap_or(Ok(()))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn write<T>(live: &Live<T>, dir: &Path, url: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = files::write_new(dir, name, bytes)?;
    files::remember(live, url, &path, bytes.len() as u64, false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::Attachment;

    fn body(kind: AttachmentKind, name: &str, size: u64, url: Option<&str>) -> MessageBody {
        MessageBody::Attachment(Attachment {
            kind,
            name: name.into(),
            size,
            url: url.map(str::to_owned),
            ..Attachment::default()
        })
    }

    #[test]
    fn files_and_voice_messages_under_the_limit_are_wanted() {
        let p = FilePrefs::default();
        let got = |b: MessageBody| wanted(&p, &b);
        assert_eq!(
            got(body(AttachmentKind::File, "a.pdf", 10, Some("https://f/a"))),
            Some(("https://f/a".into(), "a.pdf".into()))
        );
        assert_eq!(
            got(body(AttachmentKind::Voice, "", 0, Some("https://f/v"))),
            Some(("https://f/v".into(), "voice.m4a".into()))
        );
        assert!(
            got(body(
                AttachmentKind::File,
                "a.pdf",
                31 << 20,
                Some("https://f/a")
            ))
            .is_none()
        );
        assert!(got(body(AttachmentKind::File, "a.zip", 10, Some("https://f/a"))).is_none());
        assert!(got(body(AttachmentKind::File, "a.pdf", 10, None)).is_none());
        assert!(
            got(body(
                AttachmentKind::Image {
                    width: 1,
                    height: 1
                },
                "p",
                10,
                Some("https://f/p")
            ))
            .is_none()
        );
        assert!(got(MessageBody::Text("hi".into())).is_none());
        let off = FilePrefs {
            auto_download: false,
            ..FilePrefs::default()
        };
        assert!(
            wanted(
                &off,
                &body(AttachmentKind::File, "a.pdf", 10, Some("https://f/a"))
            )
            .is_none()
        );
    }
}
