//! End-to-end encrypted 1-1 sends (`docs/re/e2ee.md` §6).
//!
//! PC `sendMsgE2ee("sms", …)` (`PC@15532430`): `POST
//! {chat_e2e}/api/e2ee/pc/message/sms` (16000), query `nretry`, params
//! `{listParams, destType, threadId, clientId}`. `listParams` is
//! `JSON.stringify` of one entry per recipient device (the peer's devices and
//! the sender's own other devices), each with that device's ciphertext; the
//! crate `zalo-e2ee` builds it (`protocol::list_params`). Not seen on the
//! wire yet.

use super::unverified::DEST_TYPE_USER;
use super::{ApiCall, NRETRY, SendResult};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `POST {chat_e2e}/api/e2ee/pc/message/sms` (16000): an encrypted 1-1 text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendE2eeText {
    /// `JSON.stringify([{message, textProperties?, e2eeExt, ttl, toId, platform}, …])`.
    pub list_params: String,
    /// The peer's uid.
    pub thread_id: String,
    pub client_id: i64,
}

impl ApiCall for SendE2eeText {
    const COMMAND_ID: u32 = 16000;
    const DOMAIN: DomainType = DomainType::ChatE2ee;
    const PATH: &'static str = "/api/e2ee/pc/message/sms";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("listParams", self.list_params.as_str())
                .with("destType", DEST_TYPE_USER)
                .with("threadId", self.thread_id.as_str())
                .with("clientId", self.client_id),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_follow_pc_order() {
        let call = SendE2eeText {
            list_params: "[]".into(),
            thread_id: "42".into(),
            client_id: 7,
        };
        let info = ClientInfo::new("imei", "ua");
        assert_eq!(
            call.params(&info).unwrap().to_json(),
            r#"{"listParams":"[]","destType":3,"threadId":"42","clientId":7}"#
        );
    }
}
