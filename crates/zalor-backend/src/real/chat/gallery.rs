//! What the gallery asks ([`zalor_model::gallery`]): the shared items of the history on this
//! device, look-alike pictures among the downloaded files, and forwarding or deleting a
//! selection that spans chats.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use md5::{Digest, Md5};
use zalo_client::Transport;
use zalor_model::gallery::{
    Checked, Fingerprint, GalleryCommand, GalleryEvent, GalleryIndex, GalleryItem, MAX_ITEMS,
    SimilarGroup, SimilarPicture, group_similar, items_of,
};
use zalor_model::{ClientEvent, ConvId, MsgId};

use super::{Live, actions, local_history, map};
use crate::real::download_index;

/// The most files compared, newest first.
const MAX_LOOKED: usize = 20_000;
/// The largest file read for comparing.
const MAX_FILE: u64 = 30 * 1024 * 1024;
/// The most groups and pictures answered, each picture with a small copy.
const MAX_GROUPS: usize = 200;
const MAX_PREVIEWS: usize = 600;
const PREVIEW_SIDE: u32 = 160;

pub(in crate::real) fn command<T: Transport + 'static>(
    live: Arc<Live<T>>,
    command: GalleryCommand,
) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: GalleryCommand) {
    match command {
        GalleryCommand::Load => load(&live).await,
        GalleryCommand::FindSimilar => find_similar(&live).await,
        GalleryCommand::Check { picks } => check(&live, picks).await,
        GalleryCommand::Forward {
            picks,
            targets,
            note,
        } => forward(&live, picks, &targets, note).await,
        GalleryCommand::DeleteForMe { picks } => {
            for (conv, msgs) in picks {
                know(&live, &conv).await;
                for msg in msgs {
                    actions::delete(live.clone(), conv.clone(), msg, true).await;
                }
            }
        }
    }
}

/// The chats of `picks` one after another, then the note once to everyone who got anything:
/// the last chat failing must not lose it.
async fn forward<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    picks: Vec<(ConvId, Vec<MsgId>)>,
    targets: &[ConvId],
    note: Option<String>,
) {
    let mut sent: Vec<ConvId> = Vec::new();
    let mut failed: Vec<(ConvId, String)> = Vec::new();
    for (conv, msgs) in picks {
        know(live, &conv).await;
        let (ok, bad) =
            actions::forward_each(live, &conv, &msgs, targets, false, note.is_some()).await;
        for c in ok {
            if !sent.contains(&c) {
                sent.push(c);
            }
        }
        for (c, reason) in bad {
            if !failed.iter().any(|(f, _)| *f == c) {
                failed.push((c, reason));
            }
        }
    }
    failed.retain(|(c, _)| !sent.contains(c));
    if let Some(note) = note {
        for c in &sent {
            actions::send_note(live, c, &note).await;
        }
    }
    live.emit(ClientEvent::Forwarded { sent, failed });
}

/// Which of `picks` this device knows enough of. Nothing is asked of Zalo: a message that is
/// only in the local history lacks what deleting or forwarding it takes.
async fn check<T: Transport + 'static>(live: &Arc<Live<T>>, picks: Vec<(ConvId, Vec<MsgId>)>) {
    let mut checked = Checked::default();
    for (conv, msgs) in picks {
        know(live, &conv).await;
        for msg in msgs {
            let known = live.known().get(&conv, msg.as_str()).cloned();
            let key = (conv.clone(), msg);
            if known.is_none() && live.e2ee.sent_client_id(key.1.as_str()).is_none() {
                checked.no_delete.insert(key.clone());
            }
            if known.as_ref().and_then(actions::forwardable).is_none() {
                checked.no_forward.insert(key.clone());
            }
            checked.asked.insert(key);
        }
    }
    live.emit(ClientEvent::Gallery(GalleryEvent::Checked(Box::new(
        checked,
    ))));
}

/// The wire details of a synced chat, which forwarding and deleting need.
async fn know<T: Transport + 'static>(live: &Arc<Live<T>>, conv: &ConvId) {
    if let Some((kind, thread)) = map::parse_conv(conv) {
        let group = kind == zalo_realtime::ThreadKind::Group;
        local_history::take_synced(live, conv, group, thread).await;
    }
}

async fn load<T: Transport + 'static>(live: &Live<T>) {
    let now = map::now().millis();
    let read = local_history::with_pauses(live, move |history, pause| {
        let mut items: Vec<GalleryItem> = Vec::new();
        let mut truncated = false;
        let unread = history.scan_ttl_pausing(now, pause, |conv, m, ttl| {
            items.extend(items_of(conv, &m.server_id, &m.sender, m.ts, &m.body, ttl));
            if items.len() >= MAX_ITEMS + MAX_ITEMS / 4 {
                newest(&mut items);
                truncated = true;
            }
        })?;
        // Chats that are sealed and cannot be read now are missing from the list.
        truncated |= unread.0 > 0 || items.len() > MAX_ITEMS;
        newest(&mut items);
        Ok((items, truncated))
    })
    .await;
    let (items, truncated) = read.unwrap_or_default();
    // Sorted and indexed here, not where the screen is drawn.
    let index = tokio::task::spawn_blocking(move || GalleryIndex::from_items(items))
        .await
        .unwrap_or_default();
    live.emit(ClientEvent::Gallery(GalleryEvent::Loaded {
        index: Box::new(index),
        truncated,
    }));
}

fn newest(items: &mut Vec<GalleryItem>) {
    if items.len() > MAX_ITEMS {
        items.sort_by_key(|i| std::cmp::Reverse(i.ts));
        items.truncate(MAX_ITEMS);
    }
}

async fn find_similar<T: Transport + 'static>(live: &Live<T>) {
    let found = match live.sync_root.clone() {
        Some(root) => {
            let uid = live.uid.clone();
            tokio::task::spawn_blocking(move || {
                let index = download_index::load(&root, &uid);
                // Only zalor's own downloads, unchanged since: what a delete job removes.
                let mut files: Vec<(String, PathBuf, u64, u64)> = index
                    .entries()
                    .filter(|(_, e)| !e.saved && e.size <= MAX_FILE)
                    .filter(|(_, e)| unchanged(&e.path, e.size, e.at_ms))
                    .map(|(url, e)| (url.to_owned(), PathBuf::from(&e.path), e.size, e.at_ms))
                    .collect();
                files.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
                let mut seen = HashSet::new();
                files.retain(|f| seen.insert(f.1.clone()));
                files.truncate(MAX_LOOKED);
                compare(&files)
            })
            .await
            .unwrap_or_default()
        }
        None => (Vec::new(), 0),
    };
    let (groups, looked) = found;
    live.emit(ClientEvent::Gallery(GalleryEvent::Similar {
        groups,
        looked,
    }));
}

/// Whether the file is still what was downloaded.
fn unchanged(path: &str, size: u64, at_ms: u64) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| {
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        meta.is_file()
            && meta.len() == size
            && modified.is_some_and(|m| m.as_millis() <= u128::from(at_ms) + 10_000)
    })
}

/// The difference hash: which of two neighbours on a 9 by 8 grey copy is brighter.
fn look(picture: &image::DynamicImage) -> u64 {
    let small = picture
        .resize_exact(9, 8, image::imageops::FilterType::Triangle)
        .to_luma8();
    let mut bits = 0;
    for y in 0..8 {
        for x in 0..8 {
            bits = bits << 1 | u64::from(small.get_pixel(x, y)[0] < small.get_pixel(x + 1, y)[0]);
        }
    }
    bits
}

/// The groups among `files` (url, path, size), and how many of them were pictures.
fn compare(files: &[(String, PathBuf, u64, u64)]) -> (Vec<SimilarGroup>, usize) {
    let mut prints = Vec::new();
    let mut of = Vec::new();
    for (at, (_, path, size, _)) in files.iter().enumerate() {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        // Anything that is not a picture, or is too large a one, is passed over.
        let Ok(picture) = zalor_ui::picture::decode(&bytes) else {
            continue;
        };
        prints.push(Fingerprint {
            content: Md5::digest(&bytes).into(),
            look: look(&picture),
            pixels: u64::from(picture.width()) * u64::from(picture.height()),
            bytes: *size,
        });
        of.push(at);
    }
    let mut groups = Vec::new();
    let mut previews = 0;
    for (exact, members) in group_similar(&prints) {
        if groups.len() >= MAX_GROUPS || previews >= MAX_PREVIEWS {
            break;
        }
        let pictures: Vec<_> = members
            .iter()
            .take(MAX_PREVIEWS - previews)
            .filter_map(|&i| {
                let (url, path, size, _) = &files[of[i]];
                let picture = zalor_ui::picture::decode(&std::fs::read(path).ok()?).ok()?;
                let small = picture.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE).to_rgba8();
                Some(SimilarPicture {
                    url: url.clone(),
                    size: *size,
                    width: picture.width(),
                    height: picture.height(),
                    preview_width: small.width(),
                    preview_height: small.height(),
                    preview: small.into_raw().into(),
                })
            })
            .collect();
        previews += pictures.len();
        if pictures.len() > 1 {
            groups.push(SimilarGroup { exact, pictures });
        }
    }
    (groups, prints.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(shift: u32, side: u32) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(side, side, |x, y| {
            let v = ((x * 7 / side + y * 3 / side + shift) % 5 * 50) as u8;
            image::Rgb([v, v, v])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn copies_are_found_and_what_is_no_picture_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            (name.to_owned(), path, bytes.len() as u64, 0)
        };
        let files = [
            file("a", &png(0, 90)),
            file("b", &png(0, 90)),
            file("c", b"not a picture"),
            ("gone".into(), dir.path().join("gone"), 1, 0),
        ];
        let (groups, looked) = compare(&files);
        assert_eq!(looked, 2);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].exact);
        let urls: Vec<_> = groups[0].pictures.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(urls, ["a", "b"]);
        let preview = &groups[0].pictures[0];
        assert_eq!(
            preview.preview.len(),
            (preview.preview_width * preview.preview_height * 4) as usize
        );
    }

    #[test]
    fn a_changed_file_is_not_compared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, b"1234").unwrap();
        let at = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let path = path.to_str().unwrap();
        assert!(unchanged(path, 4, at));
        assert!(!unchanged(path, 5, at));
        assert!(!unchanged(path, 4, at - 3_600_000));
    }
}
