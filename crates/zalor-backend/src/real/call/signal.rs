//! The call's signaling requests.

use super::{Arc, Sig, SigCmd, SignalTransport, UnboundedReceiver, UnboundedSender, Value};

/// Sends the engine's signals one at a time, in order, and hands the answers back.
pub(super) async fn signal_worker<S: SignalTransport>(
    transport: Arc<S>,
    imei: String,
    mut rx: UnboundedReceiver<Sig>,
    answers: UnboundedSender<(SigCmd, Result<Value, String>)>,
) {
    while let Some(signal) = rx.recv().await {
        let command = signal.command();
        let params = signal.params(&imei);
        log::info!(
            "call {}: sending {} {} (api {})",
            signal.call_id(),
            command.code(),
            command.path(),
            command.api_id()
        );
        let result = transport.send(command.api_id(), params).await;
        match &result {
            Ok(data) => {
                log::info!(
                    "call {}: {} answered (status {})",
                    signal.call_id(),
                    command.path(),
                    data.get("status")
                        .map_or_else(|| "-".to_owned(), Value::to_string)
                );
                // "-": the server's `data` has no status. The envelope said
                // error_code 0 (otherwise this is an Err); only 401's answer
                // carries a body the engine reads.
                log::debug!(
                    "call {}: {} answer data: {}",
                    signal.call_id(),
                    command.path(),
                    value_shape(data)
                );
            }
            Err(e) => log::warn!("call {}: {} failed: {e}", signal.call_id(), command.path()),
        }
        if answers.send((command, result)).is_err() {
            return;
        }
    }
}

/// The keys of a JSON value and the kind of each value (no values: they
/// carry ids, names and the session).
pub(super) fn value_shape(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let keys: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{k}:{}", kind_of(v)))
                .collect();
            format!("{{{}}}", keys.join(", "))
        }
        other => kind_of(other).to_owned(),
    }
}

pub(super) fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(s) if s.is_empty() => "empty string",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// An object, or JSON text of one (as the controls nest them).
pub(super) fn maybe_json(v: Option<&Value>) -> serde_json::Map<String, Value> {
    match v {
        Some(Value::Object(m)) => m.clone(),
        Some(Value::String(s)) => match serde_json::from_str(s) {
            Ok(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        },
        _ => serde_json::Map::new(),
    }
}

/// What the `request` control carries for the SRTP keys and SSRCs: where the
/// session is, its length, whether `session` and `params.sessId` agree, and
/// the `zrtc_config` keys. No session bytes or ids.
pub(super) fn request_shape(data: &Value) -> String {
    let params = maybe_json(data.get("params"));
    let len = |v: Option<&Value>| v.and_then(Value::as_str).map(str::len);
    let session = data.get("session").and_then(Value::as_str);
    let params_sess = params.get("sessId").and_then(Value::as_str);
    let cfg = params.get("zrtc_config").map_or_else(
        || "absent".to_owned(),
        |c| value_shape(&Value::Object(maybe_json(Some(c)))),
    );
    format!(
        "keys {}; session {:?} chars, params.sessId {:?} chars, same {}; uidFrom {}, uidTo {}; zrtc_config {cfg}",
        value_shape(data),
        len(data.get("session")),
        len(params.get("sessId")),
        session.is_some() && session == params_sess,
        data.get("uidFrom").map_or("absent", kind_of),
        data.get("uidTo").map_or("absent", kind_of),
    )
}

/// The real [`SignalTransport`]: [`zalo_client::call::send_voice_call_signal`] with the session.
pub struct LiveSignals<T> {
    pub live: Arc<super::super::Live<T>>,
}

impl<T: zalo_client::Transport + 'static> SignalTransport for LiveSignals<T> {
    async fn send(&self, api_id: u32, params: String) -> Result<Value, String> {
        zalo_client::call::send_voice_call_signal(&self.live.api, &self.live.codec, api_id, &params)
            .await
            .map_err(|e| e.to_string())
    }
}
