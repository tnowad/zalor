//! Downloads that go to disk as they arrive, for the files of encrypted chats: the body is
//! decrypted from one hidden file into another, so a large one is never held in memory.

use std::fs::File;
use std::path::Path;

use tempfile::NamedTempFile;
use zalo_client::Transport;

use super::{Live, MAX_FILE_BYTES, TIMEOUT, temp_in};

/// The file at `url` in a hidden file of `dir`, removed when dropped. A `?e2esession=` URL is
/// decrypted; nothing is handed out unless it matches its key.
pub(in crate::real) async fn fetch_into<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    dir: &Path,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<NamedTempFile, String> {
    let (target, key) = super::super::e2ee::media_target(url)?;
    let parsed = url::Url::parse(&target).map_err(|e| format!("bad URL: {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(format!("unsupported scheme {}", parsed.scheme()));
    }
    let cannot = |e: std::io::Error| format!("cannot write the file: {e}");
    std::fs::create_dir_all(dir).map_err(cannot)?;
    let body = temp_in(dir).map_err(cannot)?;
    let status = live
        .api
        .transport()
        .download(
            parsed,
            TIMEOUT,
            body.path(),
            MAX_FILE_BYTES as u64,
            progress,
        )
        .await
        .map_err(|e| e.to_string())?;
    match status {
        200..=299 => {}
        404 | 410 => return Err("the file is no longer on Zalo's server".to_owned()),
        s => return Err(format!("HTTP {s}")),
    }
    let Some(key) = key else {
        return Ok(body);
    };
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || decrypt(&key, body.path(), &dir))
        .await
        .map_err(|e| format!("file task failed: {e}"))?
}

/// `from` decrypted into a hidden file of `dir`.
pub(super) fn decrypt(
    key: &zalo_e2ee::media::MediaKey,
    from: &Path,
    dir: &Path,
) -> Result<NamedTempFile, String> {
    let cannot = |e: std::io::Error| format!("cannot decrypt the file: {e}");
    let mut plain = temp_in(dir).map_err(cannot)?;
    let mut body = File::open(from).map_err(cannot)?;
    zalo_e2ee::media::decrypt_stream(key, &mut body, plain.as_file_mut()).map_err(cannot)?;
    Ok(plain)
}
