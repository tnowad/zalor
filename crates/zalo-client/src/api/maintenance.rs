//! `GET {maintenance}/api/chk?bkt=&spt_mtn=` (PC `checkServerMaintenance`): is the service under
//! maintenance, or about to be? **Unverified**, from the PC bundle. The answer is a plain (not
//! encrypted) envelope; `error_code` 70 means under maintenance.

use serde::Deserialize;

use super::ApiCall;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, CommonQuery, Method, Target};

/// The envelope code for "under maintenance".
pub const UNDER_MAINTENANCE: i64 = 70;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MaintenanceWindow {
    pub start_time: i64,
    pub end_time: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckMaintenance {
    /// `bucketId` and `supportMaintenance` of `getServerInfo`, -1 when unknown.
    pub bkt: i64,
    pub spt_mtn: i64,
}

impl ApiCall for CheckMaintenance {
    const COMMAND_ID: u32 = 0;
    const DOMAIN: DomainType = DomainType::Maintenance;
    const PATH: &'static str = "/api/chk";
    const METHOD: Method = Method::Get;
    type Response = Option<MaintenanceWindow>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        None
    }

    fn request(&self, _: &ClientInfo) -> ApiRequest {
        let mut req = ApiRequest::new(
            Self::METHOD,
            Target::Domain(Self::DOMAIN, Self::PATH.to_owned()),
        );
        req.common_query = CommonQuery::None;
        req.encrypted_response = false;
        req.query = vec![
            ("bkt".to_owned(), self.bkt.to_string()),
            ("spt_mtn".to_owned(), self.spt_mtn.to_string()),
        ];
        req
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_query_is_the_two_bucket_values() {
        let call = CheckMaintenance { bkt: 7, spt_mtn: 1 };
        let req = call.request(&ClientInfo::new("imei", "box"));
        assert!(req.params.is_none() && !req.encrypted_response);
        assert_eq!(req.query[0], ("bkt".to_owned(), "7".to_owned()));
        let w: Option<MaintenanceWindow> =
            serde_json::from_value(json!({"startTime": 5, "endTime": 9})).unwrap();
        assert_eq!(w.map(|w| (w.start_time, w.end_time)), Some((5, 9)));
    }
}
