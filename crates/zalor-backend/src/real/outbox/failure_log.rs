//! One log line for every send that fails: at which stage, what kind of error, and what was
//! being sent. It holds no name, path, address, id or words of a message or of the server: only
//! fixed words, error numbers, a MIME type and a size.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use zalo_client::Error;
use zalo_client::http::TransportError;

/// How far a send got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) enum Stage {
    /// Before anything of it was read: the chat or the queue turned it away.
    Check,
    Read,
    Decode,
    Upload,
    Send,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Read => "read",
            Self::Decode => "decode",
            Self::Upload => "upload",
            Self::Send => "send",
        }
    }

    /// A line without values: the log kept on the phone withholds those that have them.
    fn say(self) {
        match self {
            Self::Check => log::warn!("a send failed at the check stage"),
            Self::Read => log::warn!("a send failed at the read stage"),
            Self::Decode => log::warn!("a send failed at the decode stage"),
            Self::Upload => log::warn!("a send failed at the upload stage"),
            Self::Send => log::warn!("a send failed at the send stage"),
        }
    }
}

#[derive(Default)]
struct Trace {
    stage: Option<Stage>,
    mime: Option<&'static str>,
    bytes: u64,
    cause: Option<String>,
}

/// What is known of the sends on their way, by local id.
#[derive(Default)]
pub(in crate::real) struct Traces(Mutex<HashMap<u64, Trace>>);

impl Traces {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<u64, Trace>) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(in crate::real) fn stage(&self, id: u64, stage: Stage) {
        self.with(|t| t.entry(id).or_default().stage = Some(stage));
    }

    pub(in crate::real) fn about(&self, id: u64, mime: &'static str, bytes: u64) {
        self.with(|t| {
            let trace = t.entry(id).or_default();
            (trace.mime, trace.bytes) = (Some(mime), bytes);
        });
    }

    pub(in crate::real) fn cause(&self, id: u64, error: &Error) {
        let cause = describe(error);
        self.with(|t| t.entry(id).or_default().cause = Some(cause));
    }

    /// The send of `id` went through.
    pub(super) fn forget(&self, id: u64) {
        self.with(|t| t.remove(&id));
    }

    /// Logs the failure of `id` and forgets it. A cancel is not one.
    pub(super) fn failed(&self, id: u64, reason: &str) {
        if let Some((stage, line)) = self.take(id, reason) {
            stage.say();
            log::warn!("{line}");
        }
    }

    fn take(&self, id: u64, reason: &str) -> Option<(Stage, String)> {
        let trace = self.with(|t| t.remove(&id)).unwrap_or_default();
        if reason == "cancelled" {
            return None;
        }
        // Only a send that asked the server has noted a cause without saying its stage.
        let stage = trace.stage.unwrap_or(if trace.cause.is_some() {
            Stage::Send
        } else {
            Stage::Check
        });
        let kind = trace.cause.unwrap_or_else(|| local_kind(stage, reason));
        let line = format!(
            "send failed: stage {}, kind {kind}, mime {}, {} bytes",
            stage.name(),
            trace.mime.unwrap_or("none"),
            trace.bytes,
        );
        Some((stage, line))
    }
}

/// The kind of a server or network error, without any of its words.
fn describe(error: &Error) -> String {
    match error {
        Error::Transport(TransportError::Connect(_)) => "transport connection".into(),
        Error::Transport(TransportError::Timeout) => "transport timeout".into(),
        Error::Transport(TransportError::Other(_)) => "transport other".into(),
        Error::Http { status, .. } => format!("http {status}"),
        Error::Api { code, .. } => format!("server error code {}", code.code()),
        Error::SessionExpired { code, .. } => {
            format!("session expired, server error code {}", code.code())
        }
        // The upload driver's own words.
        Error::Envelope(m) if m.contains("ECLIENT_NO_FINISH_FLAG") => {
            "upload answered without a finish flag".into()
        }
        Error::Envelope(m) if m.starts_with("no upload control") => {
            "no upload control (timeout)".into()
        }
        Error::Envelope(_) => "invalid response".into(),
        Error::Codec(_) => "codec".into(),
        Error::Json(_) => "invalid json".into(),
        Error::NoHost(_) => "no host".into(),
        Error::Url(_) => "invalid url".into(),
        Error::Login(_) => "login".into(),
        Error::Storage(_) => "storage".into(),
        Error::Io(e) => format!("io {:?}", e.kind()),
    }
}

/// The kind of a failure the app itself found, read from its reason.
fn local_kind(stage: Stage, reason: &str) -> String {
    use zalor_ui::i18n::t;
    if let Some(number) = reason
        .split_once("(os error ")
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(n, _)| n.parse::<u16>().ok())
    {
        return format!("os error {number}");
    }
    if reason == t("err.photo_bytes") {
        return "file too large".into();
    }
    if reason == t("err.photo_pixels") {
        return "too many pixels".into();
    }
    // The queue's and the key store's own reasons are fixed keys.
    let key = reason.contains('.')
        && reason
            .bytes()
            .all(|b| b.is_ascii_lowercase() || matches!(b, b'.' | b'_' | b'0'..=b'9'));
    if key {
        return reason.to_owned();
    }
    match stage {
        Stage::Decode if reason.contains("could not be determined") => "unsupported format".into(),
        Stage::Decode => "invalid picture".into(),
        Stage::Read => "unreadable".into(),
        _ => "refused or unknown".into(),
    }
}

/// The MIME type of a picture or file by its first bytes, else by its name's extension.
pub(in crate::real) fn mime(head: &[u8], name: &str) -> &'static str {
    if let Ok(format) = image::guess_format(head) {
        return format.to_mime_type();
    }
    if head.get(4..8) == Some(b"ftyp") {
        match head.get(8..12) {
            Some(b"avif" | b"avis") => return "image/avif",
            Some(b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1") => return "image/heif",
            _ => return "video/mp4",
        }
    }
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" | "heif" => "image/heif",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_refusal_says_its_stage_and_code_and_none_of_its_words() {
        let traces = Traces::default();
        traces.about(1, "image/jpeg", 1234);
        traces.stage(1, Stage::Upload);
        traces.cause(1, &Error::api(216, "Nguyen Van A blocked you", None));
        let (stage, line) = traces.take(1, "Zalo error 216: Nguyen Van A").unwrap();
        assert_eq!(stage, Stage::Upload);
        assert_eq!(
            line,
            "send failed: stage upload, kind server error code 216, mime image/jpeg, 1234 bytes"
        );
        // Forgotten: a retry starts afresh.
        let (stage, line) = traces.take(1, "outbox.reason_left").unwrap();
        assert_eq!(stage, Stage::Check);
        assert_eq!(
            line,
            "send failed: stage check, kind outbox.reason_left, mime none, 0 bytes"
        );
    }

    #[test]
    fn local_failures_are_told_apart_without_names() {
        let traces = Traces::default();
        traces.stage(1, Stage::Read);
        let (_, line) = traces
            .take(1, "No such file or directory (os error 2)")
            .unwrap();
        assert!(line.contains("stage read, kind os error 2"), "{line}");
        traces.stage(2, Stage::Decode);
        let (_, line) = traces
            .take(2, "The image format could not be determined")
            .unwrap();
        assert!(line.contains("kind unsupported format"), "{line}");
        traces.stage(3, Stage::Decode);
        let (_, line) = traces.take(3, "anh-cua-Lan.jpg is broken").unwrap();
        assert!(!line.contains("Lan"), "{line}");
        traces.stage(4, Stage::Upload);
        assert!(traces.take(4, "cancelled").is_none());
    }

    #[test]
    fn mime_types_come_from_the_bytes_first() {
        assert_eq!(mime(b"\xff\xd8\xff\xe0", "a.png"), "image/jpeg");
        assert_eq!(mime(b"\0\0\0\x18ftypheic", "a.jpg"), "image/heif");
        assert_eq!(mime(b"????", "a.PNG"), "image/png");
        assert_eq!(mime(b"????", "noext"), "application/octet-stream");
    }
}
