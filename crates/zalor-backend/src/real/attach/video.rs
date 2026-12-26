//! `SendVideos`: a video sent as a video message (`chat.video.msg`, `msgType` 5).
//!
//! PC `sendVideoMessage` (compact-app-pc `@3655800`): upload the video through
//! `{message|group}/video/file/upload`, upload its poster through `.../video/thumb/upload`, then
//! `forward` with `msgType` 5 and `msgInfo {videoUrl, thumbUrl, duration, width, height, fileSize,
//! title}`. The calls are unverified on the wire.
//!
//! A video that cannot go out as one falls back to a file message (the previous behaviour): a
//! file that is not an H.264 MP4 or MOV the player could open, one whose first
//! picture cannot be decoded, or a memory source.
//!
//! Either way the video goes without its location and device details
//! ([`zalor_video::scrub`]); one they cannot be removed from is not sent. Pictures that are not
//! re-encoded (HEIF, JPEG XL) and 3GP videos come the same way, to go as cleaned files.

use std::path::Path;
use std::sync::Arc;

use image::DynamicImage;
use zalo_client::Transport;
use zalo_client::api::upload::{
    CancelToken, Dest, SendVideo, UploadData, UploadJob, UploadKind, Uploaded, VIDEO_MAX_BYTES,
};
use zalo_e2ee::outgoing::Forward;
use zalor_model::{AttachEvent, ClientEvent, ConvId, MediaSource, OutgoingItem};
use zalor_video::Clip;

use super::{
    Live, Outcome, cleaned_source, client_id, dest, file_len, msg_id_of, progress, report,
    send_one_file,
};
use crate::real::outbox::failure_log::{self, Stage};

/// The poster's longest side in pixels.
const POSTER_MAX_SIDE: u32 = 640;
/// The poster's size cap in bytes.
const POSTER_MAX_BYTES: u64 = 512 * 1024;

/// What is read from a video before it is sent.
pub(super) struct Prepared {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub poster_jpeg: Vec<u8>,
}

/// Opens `path`, reads its size and length and encodes the picture at `cover_ms` as the poster.
pub(super) fn prepare(path: &Path, cover_ms: u32) -> Result<Prepared, String> {
    let mut clip = Clip::open(path).map_err(|e| e.to_string())?;
    let (w, h, rgba) =
        zalor_video::poster::frame_at(&mut clip, u64::from(cover_ms)).map_err(|e| e.to_string())?;
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("the poster has a bad size")?;
    let mut img = DynamicImage::ImageRgba8(img);
    if w.max(h) > POSTER_MAX_SIDE {
        img = img.thumbnail(POSTER_MAX_SIDE, POSTER_MAX_SIDE);
    }
    let poster_jpeg = super::super::photo::encode_jpeg_under(&img, POSTER_MAX_BYTES)?;
    Ok(Prepared {
        width: clip.info.width,
        height: clip.info.height,
        duration_ms: clip.info.duration_ms,
        poster_jpeg,
    })
}

pub(in crate::real) async fn send_videos<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    items: Vec<OutgoingItem>,
    cover_ms: u32,
) {
    for item in items {
        let token = live.attachments.start(item.local_id);
        let result = send_one(&live, &conv, &item, cover_ms, &token).await;
        live.attachments.finish(item.local_id);
        report(&live, &conv, item.local_id, result);
    }
}

pub(super) async fn send_one<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    item: &OutgoingItem,
    cover_ms: u32,
    cancel: &CancelToken,
) -> Result<Outcome, String> {
    super::not_cancelled(cancel)?;
    let dest = dest(conv).ok_or("unknown conversation")?;
    // A folder is zipped, its pictures and videos cleaned one by one.
    let folder = matches!(&item.source, MediaSource::Path(p) if p.is_dir());
    let MediaSource::Path(path) = &item.source else {
        return send_one_file(live, conv, item, cancel, true).await;
    };
    let size = file_len(path);
    if folder || size > VIDEO_MAX_BYTES {
        // `send_one_file` words the refusal.
        return send_one_file(live, conv, item, cancel, true).await;
    }
    // A HEIC picture or a 3GP also comes this way, to be cleaned: neither is a video message.
    let video_name = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["mp4", "mov", "m4v"]
            .iter()
            .any(|v| e.eq_ignore_ascii_case(v))
    });
    let prepared = if video_name {
        let p = path.clone();
        tokio::task::spawn_blocking(move || prepare(&p, cover_ms))
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
    } else {
        Err("not a video message's container".to_owned())
    };
    let prepared = match prepared {
        Ok(p) => p,
        Err(why) => {
            log::info!("a video is sent as a file: {why}");
            return send_one_file(live, conv, item, cancel, true).await;
        }
    };
    // Cleaned before either way out: encrypted or not, it goes without those details.
    let traces = &live.outbox.traces;
    let mime = failure_log::mime(&[], &item.source.name());
    traces.about(item.local_id.0, mime, item.size);
    traces.stage(item.local_id.0, Stage::Read);
    let plain = cleaned_source(&item.source).await?;
    let name = item.source.name();
    if super::super::e2ee::attach::encrypted(live, &dest) {
        return send_encrypted(live, conv, item, &dest, plain, prepared, cancel).await;
    }
    super::super::e2ee::attach::still_plain(live, conv)?;
    let data = match plain {
        super::Plain::Bytes(data) => data.into(),
        super::Plain::Clean(stream) => stream.upload_data().map_err(|e| e.to_string())?,
        super::Plain::Path(_) => return Err("the video was not read".into()),
    };
    let video_url = upload_video(live, conv, item, &dest, &name, data, cancel).await?;
    let thumb_url = upload_poster(live, item, &dest, prepared.poster_jpeg, cancel).await?;
    // The optimistic row plays and shows its poster from now on.
    live.emit(ClientEvent::Attach(AttachEvent::PhotoUploaded {
        conv: conv.clone(),
        local_id: item.local_id,
        url: video_url.clone(),
        thumb_url: thumb_url.clone(),
        full_url: String::new(),
    }));
    super::super::e2ee::attach::still_plain(live, conv)?;
    let ttl = live.ttl_of_dest(&dest);
    live.attachments.commit(item.local_id, cancel)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Send);
    let send = SendVideo {
        dest,
        video_url,
        thumb_url,
        duration_ms: prepared.duration_ms,
        width: prepared.width,
        height: prepared.height,
        file_size: size,
        title: String::new(),
        client_id: client_id(item.local_id),
        ttl,
    };
    let data = live
        .api
        .call(&send.request(live.api.info()), &live.codec)
        .await
        .map_err(|e| super::failed(live, item.local_id, &e))?;
    Ok(Outcome {
        msg_id: Some(msg_id_of(&data).ok_or(super::NO_MESSAGE_ID)?),
    })
}

/// A video message of an encrypted chat: video and poster are encrypted and uploaded, then
/// sent as PC forwards a video. As PC, the video's upload does not say `isE2EE` although what
/// goes up is ciphertext. **Unverified.**
async fn send_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    item: &OutgoingItem,
    dest: &Dest,
    plain: super::Plain,
    prepared: Prepared,
    cancel: &CancelToken,
) -> Result<Outcome, String> {
    use super::super::e2ee::attach;

    let video = attach::encrypt_to_disk(live, plain, cancel).await?;
    let name = attach::upload_name("video", &item.source.name());
    let url = upload_video(live, conv, item, dest, &name, video.data, cancel).await?;
    let video_url = attach::keyed_url(&url, &video.key);
    let id = client_id(item.local_id);
    let thumb_url = attach::upload_preview(
        live,
        dest,
        UploadKind::VideoThumb,
        id,
        &prepared.poster_jpeg,
        cancel,
    )
    .await?;
    live.attachments.commit(item.local_id, cancel)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Send);
    live.emit(ClientEvent::Attach(AttachEvent::PhotoUploaded {
        conv: conv.clone(),
        local_id: item.local_id,
        url: video_url.clone(),
        thumb_url: thumb_url.clone(),
        full_url: String::new(),
    }));
    let what = Forward::Video {
        title: String::new(),
        video_url,
        thumb_url,
        width: prepared.width,
        height: prepared.height,
        duration_ms: prepared.duration_ms,
        size: video.size,
    };
    let sent = attach::send_forward(live, dest, id, what).await?;
    Ok(Outcome {
        msg_id: Some(sent.as_str().to_owned()),
    })
}

async fn upload_video<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    item: &OutgoingItem,
    dest: &Dest,
    name: &str,
    data: UploadData,
    cancel: &CancelToken,
) -> Result<String, String> {
    let job = UploadJob {
        e2ee: false,
        kind: UploadKind::Video,
        dest: dest.clone(),
        file_name: name.to_owned(),
        client_id: client_id(item.local_id),
        data,
        chunk_size: live.chunk_size().await,
    };
    super::super::e2ee::attach::reachable(live, dest)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Upload);
    let uploaded = zalo_client::api::upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        progress(live, conv, item.local_id),
    )
    .await
    .map_err(|e| super::failed(live, item.local_id, &e))?;
    match uploaded {
        Uploaded::File { url, .. } if !url.is_empty() => Ok(url),
        _ => Err(zalor_ui::i18n::t("err.video_link").to_owned()),
    }
}

async fn upload_poster<T: Transport + 'static>(
    live: &Live<T>,
    item: &OutgoingItem,
    dest: &Dest,
    jpeg: Vec<u8>,
    cancel: &CancelToken,
) -> Result<String, String> {
    let job = UploadJob {
        e2ee: false,
        kind: UploadKind::VideoThumb,
        dest: dest.clone(),
        file_name: "thumb.jpg".to_owned(),
        // A fresh id: the video's own client id waits for its `file_done`.
        client_id: client_id(item.local_id).saturating_add(1),
        data: jpeg.into(),
        chunk_size: live.chunk_size().await,
    };
    super::super::e2ee::attach::reachable(live, dest)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Upload);
    let uploaded = zalo_client::api::upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        |_, _| {},
    )
    .await
    .map_err(|e| super::failed(live, item.local_id, &e))?;
    let Uploaded::Photo { urls, .. } = uploaded else {
        return Err(zalor_ui::i18n::t("err.poster_back").to_owned());
    };
    // PC takes `oriUrl`, else `hdUrl`.
    [urls.normal, urls.hd, urls.thumb]
        .into_iter()
        .find(|u| !u.is_empty())
        .ok_or_else(|| "the poster upload answered without a link".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_video::testing::{HEIGHT, TempClip, WIDTH, sample_clip};

    #[test]
    fn a_clip_is_prepared_with_its_size_length_and_a_jpeg_poster() {
        let file = TempClip::new(&sample_clip(10, 10, 5, false));
        let p = prepare(file.path(), 0).unwrap();
        assert_eq!((p.width, p.height), (WIDTH, HEIGHT));
        assert!(
            p.duration_ms >= 900 && p.duration_ms <= 1100,
            "{}",
            p.duration_ms
        );
        assert_eq!(&p.poster_jpeg[..3], [0xff, 0xd8, 0xff]);
    }

    #[test]
    fn a_file_that_is_not_a_video_is_not_prepared() {
        let file = TempClip::new(b"plain text");
        assert!(prepare(file.path(), 0).is_err());
    }
}
