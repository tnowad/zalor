//! Pictures: from the disk cache, else downloaded.

use crate::real::{
    Arc, ClientEvent, Duration, Live, Transport, e2ee, files, map, media_cache, resp_cache,
    sticker_store,
};
use files::Fence;

/// The largest picture [`fetch_media`] passes on; avatars and thumbnails are far smaller.
pub(in crate::real) const MAX_MEDIA_BYTES: usize = 16 * 1024 * 1024;

/// The on-disk file of the already downloaded picture at `url`, if it is in the picture cache
/// (avatars for desktop notifications). Never downloads.
pub fn cached_picture_path(url: &str) -> Option<std::path::PathBuf> {
    media_cache::MediaCache::global()?.existing_path(url)
}

/// The cached body for `key`, read off the async threads.
pub(in crate::real) async fn read_cached(
    cache: &'static media_cache::MediaCache,
    key: &str,
) -> Option<Vec<u8>> {
    let key = key.to_owned();
    tokio::task::spawn_blocking(move || cache.get(&key))
        .await
        .ok()
        .flatten()
}

/// Writes `body` to the picture cache, unless the sign-in has ended: sign-out empties it.
pub(super) fn keep_picture(fence: &Fence, cache: &media_cache::MediaCache, key: &str, body: &[u8]) {
    fence.write(|| cache.put(key, body));
}

/// Remembers that `url` answered 404, unless the sign-in has ended: sign-out forgets the list.
pub(super) fn keep_missing(fence: &Fence, list: &resp_cache::RespCache, url: &str, now: u64) {
    fence.write(|| list.add(url, now));
}

/// The body of `target`: from the disk cache, else downloaded (once for concurrent requests of
/// the same picture) and cached.
pub(in crate::real) async fn fetch_body<T: Transport + 'static>(
    live: &Live<T>,
    cache: Option<&'static media_cache::MediaCache>,
    url: &str,
    target: &str,
) -> Result<Vec<u8>, String> {
    let Some(cache) = cache else {
        return download_guarded(live, url, target).await;
    };
    let key = url.to_owned();
    // A sticker file whose checksum does not match is downloaded again.
    let valid = |body: Vec<u8>| sticker_store::checks().verify(url, &body).then_some(body);
    if let Some(body) = read_cached(cache, &key).await.and_then(valid) {
        return Ok(body);
    }
    // Requests for the same picture wait for the first download and then read it from disk.
    let lock = cache.download_lock(&key);
    let _guard = lock.lock().await;
    if let Some(body) = read_cached(cache, &key).await.and_then(valid) {
        return Ok(body);
    }
    let mut body = download_guarded(live, url, target).await?;
    if body.is_empty() {
        // The original retries once on an empty buffer.
        body = download_guarded(live, url, target).await?;
    }
    let (stored, k, fence) = (body.clone(), key, live.fence.clone());
    let _ = tokio::task::spawn_blocking(move || keep_picture(&fence, cache, &k, &stored)).await;
    Ok(body)
}

/// [`download_media`] under the original's download rules: a URL that answered 404 a moment ago
/// is not asked again ([`resp_cache`]), and a sticker file must match its checksum
/// ([`sticker_store::download_verified`]).
pub(in crate::real) async fn download_guarded<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    target: &str,
) -> Result<Vec<u8>, String> {
    let negative = resp_cache::RespCache::global();
    let now = resp_cache::now_secs();
    if negative.is_some_and(|n| n.has(url, now)) {
        return Err(format!(
            "{HTTP_NOT_FOUND} (asked a moment ago, not asked again)"
        ));
    }
    let now_ms = u64::try_from(map::now().millis()).unwrap_or(0);
    let result =
        sticker_store::download_verified(url, now_ms, || download_media(live, url, target)).await;
    if let (Some(n), Err(e)) = (negative, &result)
        && e == HTTP_NOT_FOUND
    {
        keep_missing(&live.fence, n, url, now);
    }
    result
}

/// The error of [`download_media`] for a 404.
pub(in crate::real) const HTTP_NOT_FOUND: &str = "HTTP 404";

/// Bodies known to be smaller than this arrive before a progress ring would show.
pub(in crate::real) const MEDIA_PROGRESS_MIN: u64 = 32 * 1024;

/// GETs `target` with the session's cookies, telling the model how far `url`'s body has come
/// ([`ClientEvent::MediaProgress`]) when it is big enough to take a moment.
pub(in crate::real) async fn download_media<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    target: &str,
) -> Result<Vec<u8>, String> {
    match url::Url::parse(target) {
        Ok(parsed) if matches!(parsed.scheme(), "https" | "http") => {
            let progress = files::reporter(live, MEDIA_PROGRESS_MIN, |done, total| {
                ClientEvent::MediaProgress {
                    url: url.to_owned(),
                    done,
                    total,
                }
            });
            live.api
                .transport()
                .get_bytes_progress(
                    parsed,
                    Duration::from_secs(30),
                    MAX_MEDIA_BYTES as u64,
                    &progress,
                )
                .await
                .map_err(|e| e.to_string())
                .and_then(|(status, body)| match status {
                    200..=299 => Ok(body),
                    s => Err(format!("HTTP {s}")),
                })
        }
        Ok(parsed) => Err(format!("unsupported scheme {}", parsed.scheme())),
        Err(e) => Err(format!("bad URL: {e}")),
    }
}

/// Pictures, voice messages and widget cards fetched at once. A chat or a card can name
/// hundreds, and each may be [`MAX_MEDIA_BYTES`]: the rest wait their turn.
const AT_ONCE: usize = 8;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(AT_ONCE);

pub(in crate::real) async fn fetch_media<T: Transport + 'static>(live: Arc<Live<T>>, url: String) {
    // An E2EE file URL is fetched without its key and decrypted with it.
    let (target, key) = match e2ee::media_target(&url) {
        Ok(t) => t,
        Err(reason) => return live.emit(ClientEvent::MediaFailed { url, reason }),
    };
    // The disk cache holds the body as served (still encrypted for an E2EE file).
    let cache = media_cache::MediaCache::global();
    // Pictures load by themselves: a redirect does not take them from Zalo to another site.
    let target = super::unasked_target(&live, &url, target);
    let slot = SLOTS.acquire().await;
    let result = fetch_body(&live, cache, &url, &target)
        .await
        .and_then(|body| e2ee::media_plain(key.as_ref(), body));
    drop(slot);
    live.emit(match result {
        Ok(bytes) => ClientEvent::MediaLoaded { url, bytes },
        Err(reason) => {
            super::report_moved(&live, &url, &reason);
            log::debug!("media fetch failed: {}", super::without_host(&reason));
            ClientEvent::MediaFailed { url, reason }
        }
    });
}

/// The first of `urls` the cache holds, decrypted as it is for the screen. Asks no server.
fn local_photo(cache: &media_cache::MediaCache, urls: &[String]) -> Option<(String, Vec<u8>)> {
    urls.iter().find_map(|url| {
        let (_, key) = e2ee::media_target(url).ok()?;
        let body = cache.peek(url)?;
        let plain = e2ee::media_plain(key.as_ref(), body).ok()?;
        Some((url.clone(), plain))
    })
}

/// [`zalor_model::Command::ReadLocalPhoto`].
pub(in crate::real) async fn read_local_photo<T: Transport + 'static>(
    live: Arc<Live<T>>,
    urls: Vec<String>,
) {
    let Some(asked) = urls.first().cloned() else {
        return;
    };
    let found = tokio::task::spawn_blocking(move || {
        media_cache::MediaCache::global().and_then(|cache| local_photo(cache, &urls))
    })
    .await
    .ok()
    .flatten();
    live.emit(ClientEvent::LocalPhoto { asked, found });
}

#[cfg(test)]
mod local_tests {
    use super::*;

    #[test]
    fn a_photo_is_read_from_the_cache_only_the_full_one_first() {
        let dir = tempfile::tempdir().unwrap();
        let cache = media_cache::MediaCache::new(dir.path());
        let urls = [
            "https://p.zdn.vn/full.jpg".to_owned(),
            "https://p.zdn.vn/thumb.jpg".to_owned(),
        ];
        assert_eq!(local_photo(&cache, &urls), None);
        cache.put(&urls[1], b"small");
        assert_eq!(
            local_photo(&cache, &urls),
            Some((urls[1].clone(), b"small".to_vec()))
        );
        cache.put(&urls[0], b"large");
        assert_eq!(local_photo(&cache, &urls).unwrap().1, b"large");
    }
}
