//! Voice-to-text: the request (`api::voice_text`), and the `voice2text` control that brings the
//! text later, matched by the request id.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use zalo_client::api::voice_text::{VoiceTextResult, VoiceToText, parse_voice_text_result};
use zalo_client::http::Transport;
use zalo_realtime::ControlEvent;
use zalor_model::{ClientEvent, VoiceText};

use super::Live;

/// How long the text may take (`transcribe.convert_timeout_ms`, 1e4 when unset).
const TIMEOUT: Duration = Duration::from_secs(10);

enum Waiting {
    /// Asked, the control not here yet: the message's URL.
    Url(String),
    /// The control came before the request's answer.
    Result(VoiceTextResult),
}

/// The conversions in flight, by request id.
#[derive(Default)]
pub(in crate::real) struct Requests(Mutex<HashMap<String, Waiting>>);

impl Requests {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Waiting>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The request for `url` got `id`: the text, if its control was here first.
    fn asked(&self, id: &str, url: &str) -> Option<VoiceTextResult> {
        let mut map = self.lock();
        if let Some(Waiting::Result(r)) = map.remove(id) {
            return Some(r);
        }
        map.insert(id.to_owned(), Waiting::Url(url.to_owned()));
        None
    }

    /// The control for `result`: the URL it answers, else it is kept for [`Self::asked`].
    fn finished(&self, result: VoiceTextResult) -> Option<(String, VoiceTextResult)> {
        let mut map = self.lock();
        if let Some(Waiting::Url(url)) = map.remove(&result.request_id) {
            return Some((url, result));
        }
        map.insert(result.request_id.clone(), Waiting::Result(result));
        None
    }

    /// Gives up on `id`: whether it was still waiting.
    fn expire(&self, id: &str) -> bool {
        matches!(self.lock().remove(id), Some(Waiting::Url(_)))
    }
}

/// What kind of error `e` is, with a code at most: nothing of what was asked or answered.
fn kind(e: &zalo_client::Error) -> String {
    use zalo_client::Error as E;
    match e {
        E::Transport(_) => "transport".to_owned(),
        E::Http { status, .. } => format!("HTTP {status}"),
        E::Api { code, .. } => format!("Zalo error {}", code.code()),
        E::SessionExpired { .. } => "session expired".to_owned(),
        E::Envelope(_) | E::Json(_) | E::Codec(_) => "unreadable answer".to_owned(),
        E::NoHost(_) => "no host for the service".to_owned(),
        _ => "other".to_owned(),
    }
}

fn outcome(r: VoiceTextResult) -> VoiceText {
    if r.error != 0 {
        log::warn!("voice to text: conversion error {}", r.error);
    }
    if r.error == 0 && !r.text.is_empty() {
        VoiceText::Done {
            text: r.text,
            truncated: r.truncated,
        }
    } else {
        // An empty or refused conversion would end the same way again.
        VoiceText::Failed { retry: false }
    }
}

fn emit<T: Transport + 'static>(live: &Live<T>, url: String, state: VoiceText) {
    live.emit(ClientEvent::VoiceText { url, state });
}

pub(in crate::real) fn request<T: Transport + 'static>(live: Arc<Live<T>>, url: String) {
    tokio::spawn(async move {
        // A message still being sent, or that failed, has no URL the server could read.
        if zalor_model::local_voice_id(&url).is_some() {
            return emit(&live, url, VoiceText::Failed { retry: true });
        }
        // The server cannot read an end-to-end encrypted file.
        if !matches!(super::e2ee::media_target(&url), Ok((_, None))) {
            return emit(&live, url, VoiceText::Failed { retry: false });
        }
        let call = VoiceToText { url: url.clone() };
        let id = match live.api.call_api(&call, &live.codec).await {
            Ok(ticket) => ticket.req_id.as_str().to_owned(),
            Err(e) => {
                log::warn!("voice to text request failed: {}", kind(&e));
                String::new()
            }
        };
        if id.is_empty() {
            return emit(&live, url, VoiceText::Failed { retry: true });
        }
        if let Some(result) = live.voice_text.asked(&id, &url) {
            return emit(&live, url, outcome(result));
        }
        tokio::time::sleep(TIMEOUT).await;
        if live.voice_text.expire(&id) {
            emit(&live, url, VoiceText::Failed { retry: true });
        }
    });
}

/// A control with `act_type` `voice2text`.
pub(in crate::real) fn control<T: Transport + 'static>(live: &Live<T>, c: &ControlEvent) {
    if c.act != "convert_finish" {
        return;
    }
    let Some(result) = parse_voice_text_result(&c.data) else {
        log::debug!("a voice-to-text result that could not be read");
        return;
    };
    if let Some((url, result)) = live.voice_text.finished(result) {
        emit(live, url, outcome(result));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(id: &str) -> VoiceTextResult {
        VoiceTextResult {
            request_id: id.into(),
            error: 0,
            text: "hi".into(),
            truncated: false,
        }
    }

    #[test]
    fn answer_and_control_meet_in_either_order() {
        let r = Requests::default();
        assert!(r.asked("1", "u").is_none());
        assert_eq!(
            r.finished(result("1")).map(|(u, _)| u).as_deref(),
            Some("u")
        );
        assert!(!r.expire("1"));
        assert!(r.finished(result("2")).is_none());
        assert!(r.asked("2", "v").is_some());
        assert!(r.asked("3", "w").is_none() && r.expire("3"));
    }
}
