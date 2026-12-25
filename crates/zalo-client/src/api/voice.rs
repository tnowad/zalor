//! Sending a recorded voice message: one multipart POST of an MP3.
//!
//! **Unverified on the wire.** The shape is PC 26.11.20's `sendVoice(toid, blob, isGroup,
//! clientId)` (renderer bundle `compact-app-pc`, byte offset 15545747): a POST to
//! `{file}/api/message/voicemp3` (command 11148) for a user, `{file}/api/group/sendmp3`
//! (11169) for a group, with the AES-encrypted params `{"toid"|"grid": id, "clientId": n}` and
//! `type` (2 / 11) in the query, the audio as multipart field `fileContent`, and a 60 s
//! timeout. Zalo PC itself never calls it (`isOffVoiceRecord: true`, no recorder in the
//! bundle), so the server's acceptance, the audio formats it takes and the answer are not
//! known; zalor sends MP3 because the endpoint is named for it. The params carry no duration:
//! the server derives it.

use std::sync::Arc;
use std::time::Duration;

use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, Multipart, Part};

use super::upload::Dest;

/// `sendVoice`'s request timeout (60 000 ms, PC).
pub const SEND_TIMEOUT: Duration = Duration::from_mins(1);

/// A recorded voice message to send.
#[derive(Debug, Clone)]
pub struct SendVoice {
    pub dest: Dest,
    pub client_id: i64,
    /// The MP3 bytes.
    pub data: Arc<[u8]>,
}

impl SendVoice {
    /// `{"toid"|"grid", "clientId"}`, in PC's key order, both as text (PC builds the string
    /// by hand with quotes around each).
    pub fn params(&self) -> Params {
        let key = if self.dest.group { "grid" } else { "toid" };
        Params::new()
            .with(key, self.dest.id.as_str())
            .with("clientId", self.client_id.to_string())
    }

    pub fn request(&self) -> ApiRequest {
        self.request_with(Multipart::new())
    }

    fn request_with(&self, body: Multipart) -> ApiRequest {
        let path = if self.dest.group {
            "/api/group/sendmp3"
        } else {
            "/api/message/voicemp3"
        };
        // PC appends a `Blob`, which the browser names "blob".
        let body = body.part(Part::file(
            "fileContent",
            "blob",
            "audio/mpeg",
            self.data.clone(),
        ));
        ApiRequest::post(DomainType::File, path)
            .params(self.params())
            .query("type", self.dest.upload_type())
            .multipart(body)
            .timeout(SEND_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Target;

    fn voice(dest: Dest) -> SendVoice {
        SendVoice {
            dest,
            client_id: 1700,
            data: b"ID3".to_vec().into(),
        }
    }

    fn path(r: &ApiRequest) -> &str {
        match &r.target {
            Target::Domain(_, p) => p,
            Target::Url(u) => u,
        }
    }

    // Source: PC `sendVoice` (`compact-app-pc`): `'{"toid":"'+id+'", "clientId":"'+id+'"}'`.
    #[test]
    fn a_user_voice_goes_to_voicemp3_with_toid() {
        let v = voice(Dest::user("42"));
        assert_eq!(v.params().to_json(), r#"{"toid":"42","clientId":"1700"}"#);
        let r = v.request_with(Multipart::with_boundary("B"));
        assert_eq!(path(&r), "/api/message/voicemp3");
        assert_eq!(r.query, [("type".to_owned(), "2".to_owned())]);
        assert_eq!(r.timeout, Some(SEND_TIMEOUT));
        let body = r.multipart.expect("multipart");
        assert_eq!(body.parts.len(), 1);
        assert_eq!(body.parts[0].name, "fileContent");
        assert_eq!(body.parts[0].content_type.as_deref(), Some("audio/mpeg"));
        assert_eq!(&*body.parts[0].data, b"ID3");
    }

    #[test]
    fn a_group_voice_goes_to_sendmp3_with_grid() {
        let v = voice(Dest::group("77"));
        assert_eq!(v.params().to_json(), r#"{"grid":"77","clientId":"1700"}"#);
        let r = v.request();
        assert_eq!(path(&r), "/api/group/sendmp3");
        assert_eq!(r.query, [("type".to_owned(), "11".to_owned())]);
    }
}
