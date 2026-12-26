//! The later steps of a QR sign-in: trust, the second code, tickets and waiting.

use super::trust::LinkingState;
use super::{
    MAX_SECOND_QRS, PollAnswer, QrEvent, QrLogin, QrOutcome, QrState, Step, Ticket, id_string,
    parse_ticket, qr_lifetime, strip_data_prefix, trust_enabled, unix_millis, unix_secs,
};
use crate::codec::{EncodedParams, Params};
use crate::error::{ApiCode, Error, Result};
use crate::http::{ApiRequest, Transport, TransportError, parse_envelope};
use serde_json::Value;
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// The longest pause before a lost poll is sent again.
const MAX_LOST_POLL_PAUSE: Duration = Duration::from_secs(5);

impl<T: Transport> QrLogin<'_, T> {
    pub(super) async fn request_qr(&mut self) -> Result<Step> {
        let info = self.client.info();
        let params = Params::new()
            .with("language", info.language.as_str())
            .with("client_time", unix_secs())
            .with("imei", info.imei.as_str())
            .with("computer_name", info.computer_name.as_str())
            .with("logged_uids", self.opts.logged_uids.as_str())
            .with("self_g", self.opts.self_g | u8::from(self.trust_cfg.self_g))
            .with(
                "qr_form",
                self.opts.qr_form | u8::from(self.trust_cfg.qr_format_trust_device),
            );
        let data = self
            .login_call("/api/login/reqqr", "reqqr", params, &[])
            .await?;
        let trusted = self.trust_qr();
        let mut ticket = parse_ticket(&data, !trusted)?;
        self.linking = None;
        self.submitted = None;
        if trusted {
            // `genFirstQR`: the code is ours, made from a fresh or stored identity.
            let state =
                LinkingState::create(&self.trust_store, None, self.opts.expected_uid.as_deref());
            state
                .link_uid()
                .unwrap_or_default()
                .clone_into(&mut self.qr1_uid);
            ticket.code.image_base64 = None;
            ticket.code.content = Some(state.generate_qr(&ticket.code.token_id, unix_millis()));
            self.linking = Some(state);
        }
        self.deadline = Some(Instant::now() + ticket.code.expires_in);
        self.poll_errors = 0;
        self.second_qrs = 0;
        self.lost_polls = 0;
        let code = ticket.code.clone();
        self.ticket = Some(ticket);
        self.state = QrState::WaitScan;
        Ok(Step::Event(QrEvent::QrReady(code)))
    }

    /// The first QR is the companion linking QR (`genFirstQR`: `self_g` and
    /// `qr_format_trust_device` both on).
    pub(super) fn trust_qr(&self) -> bool {
        trust_enabled() && self.trust_cfg.self_g && self.trust_cfg.qr_format_trust_device
    }

    /// Error -20 on the scan poll: the new ticket and QR of `genSecondQR`
    /// (`PC@login-startup:1431`). `data` is the answer's `data`; what it lacks stays as in the
    /// first ticket.
    pub(super) fn second_layer(&mut self, data: &Value) -> Result<Step> {
        self.second_qrs += 1;
        if self.second_qrs > MAX_SECOND_QRS {
            return Err(Error::Login("too many second-layer QR codes".into()));
        }
        let old = self.ticket()?.clone();
        let s = |k: &str| {
            data.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let ntk = s("ntk");
        let qr_cnt = s("qr_cnt");
        let image = s("base64_qr").map(|b| strip_data_prefix(&b));
        let key = ntk.clone().or_else(|| qr_cnt.clone()).unwrap_or_default();
        let (uid, master_id) = (s("uid"), s("master_id"));
        let regen = data.get("regen_qr").and_then(Value::as_i64).unwrap_or(0);

        let mut code = old.code.clone();
        code.image_base64 = None;
        code.content = None;
        if let Some(t) = s("token_id") {
            code.token_id = t;
        }
        if let Some(t) = data
            .get("qr_timeout")
            .and_then(Value::as_u64)
            .filter(|t| *t > 0)
        {
            code.expires_in = qr_lifetime(t);
        }
        self.submitted = None;
        if qr_cnt.is_some() && ntk.is_none() {
            // Old format, forced self-generation.
            code.content = Some(key);
        } else if image.is_some() {
            code.image_base64 = image;
        } else {
            self.qr2_uid = self.qr1_uid.clone();
            let reuse = match (&uid, &master_id, &self.linking) {
                (Some(u), Some(m), Some(l)) => {
                    *u == self.qr1_uid && l.master_id() == Some(m.as_str())
                }
                _ => false,
            };
            if reuse && regen == 1 {
                // Same state, a fresh code.
            } else {
                if let (true, Some(u)) = (reuse, &uid) {
                    self.trust_store.delete_uid(u)?;
                }
                let state = LinkingState::create(
                    &self.trust_store,
                    master_id.as_deref(),
                    self.opts.expected_uid.as_deref(),
                );
                state
                    .link_uid()
                    .unwrap_or_default()
                    .clone_into(&mut self.qr2_uid);
                self.linking = Some(state);
            }
            let state = self
                .linking
                .as_ref()
                .ok_or_else(|| Error::Login("no linking state".into()))?;
            code.content = Some(state.generate_qr(&key, unix_millis()));
        }
        let ticket = Ticket {
            code: code.clone(),
            chk_wait_scan: s("chk_wait_scan").unwrap_or(old.chk_wait_scan),
            chk_wait_cfirm: s("chk_wait_cfirm").unwrap_or(old.chk_wait_cfirm),
            qr_retry: data
                .get("qr_retry")
                .and_then(Value::as_u64)
                .map_or(old.qr_retry, |r| u32::try_from(r).unwrap_or(u32::MAX)),
        };
        self.deadline = Some(Instant::now() + ticket.code.expires_in);
        self.ticket = Some(ticket);
        self.poll_errors = 0;
        Ok(Step::Event(QrEvent::SecondQr(code)))
    }

    /// After a successful scan: the phone's `link_data` becomes the proof for the confirm URL
    /// (`verifyDataWaitingScan`).
    pub(super) fn verify_scan(&mut self, data: &Value) -> Result<()> {
        let field = |k: &str| {
            data.get("link_data")
                .and_then(|l| l.get(k))
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let (link, mac) = (field("enc_link_data"), field("enc_link_hmac"));
        if link.is_empty() || mac.is_empty() {
            return Ok(());
        }
        let state = self.linking.as_mut().ok_or_else(|| {
            Error::Login("device linking state is corrupt, terminating flow".into())
        })?;
        self.submitted = Some(state.create_proof(link, mac)?);
        Ok(())
    }

    /// After the confirm: with a linking state the signed device list must verify and is stored
    /// (`nr` in the bundle, `completeLinkingDevice`); without one a stored link of the account
    /// is marked dormant.
    pub(super) fn finish_link(&mut self, confirm: &Value) -> Result<()> {
        if !trust_enabled() {
            return Ok(());
        }
        let uid = id_string(confirm.get("uid")).unwrap_or_default();
        if let Some(state) = &self.linking {
            let devices = confirm
                .get("devices")
                .filter(|d| d.is_object())
                .ok_or_else(|| Error::Login("trusted device: received device list NULL".into()))?;
            return state.complete(&self.trust_store, &uid, devices);
        }
        if !uid.is_empty()
            && let Err(e) = self.trust_store.set_dormant(&uid)
        {
            log::warn!("trust: cannot mark the link dormant: {e}");
        }
        Ok(())
    }

    pub(super) fn ticket(&self) -> Result<&Ticket> {
        self.ticket
            .as_ref()
            .ok_or_else(|| Error::Login("no QR ticket".into()))
    }

    pub(super) fn expired(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    /// One long-poll GET. HTTP 408 and a client-side timeout are
    /// [`PollAnswer::TimedOut`]; a 200 body goes through the envelope
    /// decoder; any other status is an error.
    pub(super) async fn poll(&self, url: String) -> Result<PollAnswer> {
        let ticket = self.ticket()?;
        let req = ApiRequest::get_url(url)
            .without_common_query()
            .timeout(ticket.code.expires_in);
        let resp = match self.client.call_raw(&req).await {
            Err(Error::Transport(TransportError::Timeout)) => return Ok(PollAnswer::TimedOut),
            other => other?,
        };
        match resp.status {
            408 => Ok(PollAnswer::TimedOut),
            200 => Ok(PollAnswer::Body(parse_envelope(
                &resp.body,
                None,
                &EncodedParams::default(),
            ))),
            status => Err(Error::Http {
                status,
                body: resp.body,
            }),
        }
    }

    /// Counts a failed poll. While `qr_retry` lasts the state polls again;
    /// after that the flow ends with `failure`.
    pub(super) async fn retry_or_give_up(&mut self, failure: Error) -> Result<Step> {
        self.poll_errors += 1;
        if self.poll_errors > self.ticket()?.qr_retry {
            return self.give_up(failure);
        }
        sleep(self.opts.poll_delay).await;
        Ok(Step::Pending)
    }

    /// The network lost a poll: the state sends it again after a pause that doubles, while
    /// the code lasts. These polls only ask about the code, so repeating one changes nothing.
    async fn poll_lost(&mut self, failure: TransportError) -> Result<Step> {
        if self.expired() {
            return Ok(self.finish(QrOutcome::Expired));
        }
        let pause = Duration::from_secs(1 << self.lost_polls.min(3)).min(MAX_LOST_POLL_PAUSE);
        if self.deadline.is_some_and(|d| Instant::now() + pause >= d) {
            return Err(failure.into());
        }
        self.lost_polls += 1;
        sleep(pause).await;
        Ok(Step::Pending)
    }

    /// Ends the flow on a poll failure: expiry and decline codes become
    /// outcomes, everything else an error.
    pub(super) fn give_up(&mut self, failure: Error) -> Result<Step> {
        match failure.api_code() {
            Some(
                ApiCode::QrPending
                | ApiCode::QrTimeout
                | ApiCode::RequestTimeout
                | ApiCode::QrExpired,
            ) => Ok(self.finish(QrOutcome::Expired)),
            Some(ApiCode::QrDeclined) => Ok(self.finish(QrOutcome::Declined)),
            Some(code @ (ApiCode::QrSecondLayer | ApiCode::QrRelinkFailed)) => {
                Err(Error::Login(format!(
                    "trusted-device QR flow (error {}) is not supported",
                    code.code()
                )))
            }
            _ => Err(failure),
        }
    }

    /// `awaitQRScan`: success is a 200 `error_code 0` answer with `data`.
    /// Any other 200 ends the flow at once; a 408 or a timeout uses up one
    /// retry, and running out of retries is -10 (expired).
    pub(super) async fn wait_scan(&mut self) -> Result<Step> {
        if self.expired() {
            return Ok(self.finish(QrOutcome::Expired));
        }
        let url = format!(
            "{}&lang={}",
            self.ticket()?.chk_wait_scan,
            self.client.info().language
        );
        let answer = match self.poll(url).await {
            Err(Error::Transport(e)) => return self.poll_lost(e).await,
            other => other?,
        };
        self.lost_polls = 0;
        let data = match answer {
            PollAnswer::TimedOut => {
                let waiting = Error::api(ApiCode::QrPending.code(), "QR scan timed out", None);
                return self.retry_or_give_up(waiting).await;
            }
            PollAnswer::Body(Ok(data)) if data.is_object() => data,
            PollAnswer::Body(Ok(_)) => {
                return Err(Error::Login("QR scan answer has no data".into()));
            }
            PollAnswer::Body(Err(Error::Api {
                code: ApiCode::QrSecondLayer,
                data: Some(data),
                ..
            })) if trust_enabled() => return self.second_layer(&data),
            PollAnswer::Body(Err(e))
                if trust_enabled() && e.api_code() == Some(ApiCode::QrRelinkFailed) =>
            {
                // `triggerClearRecordAfterQR2RelinkFailed`: forget the stored link; the next
                // code starts a new one.
                if !self.qr2_uid.is_empty() {
                    self.trust_store.delete_uid(&self.qr2_uid)?;
                }
                return Err(Error::Login(
                    "trusted device: the phone refused the re-link (error -21); scan a new code"
                        .into(),
                ));
            }
            PollAnswer::Body(Err(e)) => return self.give_up(e),
        };
        if trust_enabled() {
            self.verify_scan(&data)?;
        }
        self.state = QrState::WaitConfirm;
        self.poll_errors = 0;
        let text = |k: &str| {
            data.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Step::Event(QrEvent::Scanned {
            name: text("display_name"),
            avatar: text("avatar"),
        }))
    }

    /// `awaitQRConfirm`: success is `error_code 0` with `data`. Every other
    /// answer, including the usual `{error:-10, errorMsg}` "not confirmed
    /// yet" after a ~20 s long-poll, is retried while `qr_retry` lasts; then
    /// the flow ends with that answer's code (`error` before `error_code`).
    pub(super) async fn wait_confirm(&mut self) -> Result<Step> {
        if self.expired() {
            return Ok(self.finish(QrOutcome::Expired));
        }
        let mut url = self.ticket()?.chk_wait_cfirm.clone();
        if let Some(proof) = &self.submitted {
            url = proof.append_to(&url);
        }
        let answer = match self.poll(url).await {
            Err(Error::Transport(e)) => return self.poll_lost(e).await,
            other => other,
        };
        self.lost_polls = 0;
        let failure = match answer {
            Ok(PollAnswer::Body(Ok(data))) if data.is_object() => {
                if let Some(sek) = data
                    .get("zpw_sek")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.client.cookie_jar().set_session_cookie(sek);
                }
                self.finish_link(&data)?;
                self.confirm = data;
                self.state = QrState::LoginInfo;
                return Ok(Step::Event(QrEvent::Confirmed));
            }
            Ok(PollAnswer::Body(Ok(_))) => Error::Login("QR confirm answer has no data".into()),
            Ok(PollAnswer::Body(Err(e))) | Err(e @ Error::Http { .. }) => e,
            Ok(PollAnswer::TimedOut) => {
                Error::api(ApiCode::QrPending.code(), "QR confirm timed out", None)
            }
            Err(e) => return Err(e),
        };
        self.retry_or_give_up(failure).await
    }
}
