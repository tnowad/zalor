//! What the server info says about task, socket, feature and pin settings.

use super::ServerHints;
use crate::codec::{Params, RequestCodec};
use crate::error::Result;
use crate::hosts::DomainType;
use crate::http::{ApiClient, ApiRequest, Transport};
use crate::session::PinLimits;
use serde_json::Value;

/// `getServerInfo`: the PC client asks it at every start, and it carries `setttings.features`
/// (`task_setting` among them). Sent as the login flow sends it.
pub async fn fetch_server_info<T: Transport>(
    client: &ApiClient<T>,
    signed_plain: &dyn RequestCodec,
    hints: ServerHints,
) -> Result<Value> {
    let info = client.info();
    // Official order: imei, type, client_version, computer_name, sp_mtn, bkt.
    let params = Params::new()
        .with("imei", info.imei.as_str())
        .with("type", info.zpw_type)
        .with("client_version", info.zpw_ver)
        .with("computer_name", info.computer_name.as_str())
        .with("sp_mtn", hints.sp_mtn)
        .with("bkt", hints.bkt);
    let req = ApiRequest::get(DomainType::Auth, "/api/login/getServerInfo")
        .api("getserverinfo")
        .params(params)
        .without_common_query()
        .plain_response();
    client.call(&req, signed_plain).await
}

/// The To-do switch of a `getServerInfo` answer: `setttings.features.task_setting` (as the PC
/// merges it over its default, `enable_feature: 0`). A features object without it means off;
/// no features object at all means the answer says nothing.
pub fn task_setting_of_server_info(server_info: &Value) -> Option<Value> {
    let features = ["setttings", "settings"]
        .into_iter()
        .find_map(|k| server_info.get(k)?.get("features"))
        .filter(|f| f.is_object())?;
    Some(
        match features.get("task_setting").filter(|v| v.is_object()) {
            Some(t) => t.clone(),
            None => serde_json::json!({"enable_feature": 0}),
        },
    )
}

/// `settings.features.socket` of the `getLoginInfo` answer, else of the
/// `getServerInfo` answer (`setttings` there, `settings` accepted too).
pub(super) fn socket_settings(login_info: &Value, server_info: &Value) -> Option<Value> {
    feature_settings("socket", login_info, server_info)
}

/// `settings.features.<name>` of the `getLoginInfo` answer, else of the `getServerInfo` answer.
pub(super) fn feature_settings(
    name: &str,
    login_info: &Value,
    server_info: &Value,
) -> Option<Value> {
    [
        (login_info, "settings"),
        (server_info, "setttings"),
        (server_info, "settings"),
    ]
    .into_iter()
    .find_map(|(v, k)| v.get(k)?.get("features")?.get(name))
    .filter(|v| v.is_object())
    .cloned()
}

/// The pinned-conversation limits of the sign-in answers; `None` when neither carries settings.
pub(super) fn pin_limits(login_info: &Value, server_info: &Value) -> Option<PinLimits> {
    let settings: Vec<&Value> = [
        (login_info, "settings"),
        (server_info, "setttings"),
        (server_info, "settings"),
    ]
    .into_iter()
    .filter_map(|(v, k)| v.get(k).filter(|s| s.is_object()))
    .collect();
    if settings.is_empty() {
        return None;
    }
    let limit = |path: [&str; 3]| {
        settings
            .iter()
            .find_map(|s| {
                let v = path
                    .iter()
                    .filter(|k| !k.is_empty())
                    .try_fold(*s, |v, k| v.get(k))?;
                u32::try_from(v.as_u64()?).ok().filter(|n| *n > 0)
            })
            .unwrap_or(5)
    };
    Some(PinLimits {
        focused: limit(["common", "limit_pin_messages", ""]),
        other: limit(["features", "pin_setting", "maxPinOther"]),
    })
}

/// `send2me_id` of the `getLoginInfo` answer (a number or a string), if set.
pub(super) fn send2me_id(login_info: &Value) -> Option<String> {
    match login_info.get("send2me_id")? {
        Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
        Value::Number(n) if n.as_u64().is_some_and(|n| n != 0) => Some(n.to_string()),
        _ => None,
    }
}
