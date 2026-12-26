//! Sending a recorded voice message that is already uploaded: `forward` with `msgType` 3.
//!
//! **Unverified on the wire.** PC 26.11.20 sends voice only this way (renderer bundle
//! `compact-app-pc`, byte offsets 6128616 and 15084757: `forwardMessage(..,
//! MSGTYPE_FORWARD_VOICE, {voiceUrl, m4aUrl})`): POST `{file}/api/message/forward` (11199) for a
//! user, `{file}/api/group/forward` (11818) for a group. Its one-request `sendVoice`
//! (`/api/message/voicemp3`, offset 15545747) is dead code, and a voice message sent when
//! zalor used it ended in HTTP 404 (2026-12-26).
//!
//! The recording is uploaded as a file first (`asyncfile/upload`, then `file_done`). PC uploads
//! a voice message it sends on through `voice/upload`, but only as `fileType` `aac` or `amr`,
//! and zalor records MP3. `fileSize`, and `m4aUrl` equal to `voiceUrl`, are what the native
//! client zalos sends (MIT, `zalo_session.cpp`).

use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo};

use super::upload::Dest;

/// `msgType` of a voice message (PC `MSGTYPE_FORWARD_VOICE`).
pub const MSG_TYPE_VOICE: i64 = 3;

/// An uploaded voice message to send.
#[derive(Clone)]
pub struct SendVoice {
    pub dest: Dest,
    /// `file_done`'s URL.
    pub voice_url: String,
    pub file_size: u64,
    pub client_id: i64,
    pub ttl: i64,
}

zalo_redact::redacted_debug!(struct SendVoice { file_size, client_id, ttl });

impl SendVoice {
    pub fn msg_info(&self) -> String {
        Params::new()
            .with("voiceUrl", self.voice_url.as_str())
            .with("m4aUrl", self.voice_url.as_str())
            .with("fileSize", self.file_size)
            .to_json()
    }

    /// `toId, imei` or `grid, visibility`; then `ttl, zsource, msgType, clientId, msgInfo` (PC
    /// `transformForwardMessage`).
    pub fn params(&self, info: &ClientInfo) -> Params {
        let p = if self.dest.group {
            Params::new()
                .with("grid", self.dest.id.as_str())
                .with("visibility", 0)
        } else {
            Params::new()
                .with("toId", self.dest.id.as_str())
                .with("imei", info.imei.as_str())
        };
        p.with("ttl", self.ttl)
            .with("zsource", -1)
            .with("msgType", MSG_TYPE_VOICE)
            .with("clientId", self.client_id)
            .with("msgInfo", self.msg_info())
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        let path = if self.dest.group {
            "/api/group/forward"
        } else {
            "/api/message/forward"
        };
        ApiRequest::post(DomainType::File, path).params(self.params(info))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Target;

    fn voice(dest: Dest) -> SendVoice {
        SendVoice {
            dest,
            voice_url: "https://f/1".into(),
            file_size: 15_882,
            client_id: 1700,
            ttl: 0,
        }
    }

    // Source: PC `forwardMessage` / `transformForwardMessage` (`compact-app-pc` @15540100).
    #[test]
    fn a_voice_message_is_a_forward_of_type_3() {
        let info = ClientInfo::new("imei-1", "box");
        let file = |path: &str| Target::Domain(DomainType::File, path.to_owned());
        let tail = concat!(
            r#""ttl":0,"zsource":-1,"msgType":3,"clientId":1700,"msgInfo":"#,
            r#""{\"voiceUrl\":\"https://f/1\",\"m4aUrl\":\"https://f/1\",\"fileSize\":15882}"}"#
        );

        let user = voice(Dest::user("42"));
        assert_eq!(
            user.params(&info).to_json(),
            format!(r#"{{"toId":"42","imei":"imei-1",{tail}"#)
        );
        assert_eq!(user.request(&info).target, file("/api/message/forward"));

        let group = voice(Dest::group("77"));
        assert_eq!(
            group.params(&info).to_json(),
            format!(r#"{{"grid":"77","visibility":0,{tail}"#)
        );
        assert_eq!(group.request(&info).target, file("/api/group/forward"));
    }
}
