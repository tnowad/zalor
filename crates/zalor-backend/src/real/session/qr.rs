//! The QR login task.

use crate::real::{
    ApiClient, Arc, ClientEvent, CookieJar, DeviceId, EventSink, HostMap, LoggedIn, LoginCodecs,
    LoginResult, ParamCodec, Platform, QrEvent, QrLogin, QrOutcome, SignedPlainCodec,
    UnboundedSender, blocking, emit_to, map,
};
use zalo_client::Error;
use zalo_client::login::qr::QrOptions;

pub(in crate::real) fn on_qr_event(event: &QrEvent, events: &EventSink) {
    let e = match event {
        // The second-layer QR replaces the first on the same page (Zalo PC shows no extra text).
        QrEvent::QrReady(code) | QrEvent::SecondQr(code) => match map::qr_image(code) {
            Ok(image) => ClientEvent::QrReady {
                image,
                expires_at: Some(zalor_model::Timestamp(
                    map::now().millis()
                        + i64::try_from(code.expires_in.as_millis()).unwrap_or(i64::MAX / 2),
                )),
            },
            Err(reason) => ClientEvent::LoginFailed { reason },
        },
        QrEvent::Scanned { name, avatar } => ClientEvent::QrScanned {
            display_name: if name.is_empty() {
                "your phone".into()
            } else {
                name.clone()
            },
            avatar_url: (!avatar.is_empty()).then(|| avatar.clone()),
        },
        QrEvent::Confirmed => return,
        QrEvent::Expired => ClientEvent::QrExpired,
        QrEvent::Declined => ClientEvent::LoginFailed {
            reason: zalor_ui::i18n::t("err.login_declined").to_owned(),
        },
    };
    emit_to(events, e);
}

pub(in crate::real) async fn qr_flow<P: Platform>(
    platform: Arc<P>,
    events: EventSink,
    done: UnboundedSender<LoggedIn>,
    expected_uid: Option<String>,
) {
    let fail = |reason: String| emit_to(&events, ClientEvent::LoginFailed { reason });
    let p = platform.clone();
    let device = match blocking(move || p.login_device()).await {
        Ok(d) => d,
        Err(e) => {
            return fail(zalor_ui::i18n::tf("err.device_id", &[("e", &e.clone())]));
        }
    };
    let transport = match platform.transport(&device.user_agent, CookieJar::new()) {
        Ok(t) => t,
        Err(e) => {
            return fail(zalor_ui::i18n::tf("err.http_client", &[("e", &e.clone())]));
        }
    };
    let client = ApiClient::new(transport, device.client_info(), HostMap::new());
    let pre_login = ParamCodec::new(client.info());
    let codecs = LoginCodecs {
        pre_login: &pre_login,
        signed_plain: &SignedPlainCodec,
    };
    let opts = QrOptions {
        expected_uid,
        ..platform.qr_options(&device)
    };
    let outcome = QrLogin::new(&client, codecs, opts)
        .run(|e| on_qr_event(e, &events))
        .await;
    let result = match outcome {
        Ok(QrOutcome::LoggedIn(result)) => result,
        // The flow already reported these through `on_qr_event`.
        Ok(QrOutcome::Expired | QrOutcome::Declined) => return,
        // The transport's own words name URLs: the log keeps them, the screen does not.
        Err(e @ Error::Transport(_)) => {
            log::warn!("QR login: {e}");
            return fail(zalor_ui::i18n::t("banners.offline").to_owned());
        }
        Err(e) => return fail(format!("QR login failed: {e}")),
    };
    signed_in(platform, &events, device, *result, &done).await;
}

/// The end of every login: stores what the server said about this device and the session, and
/// hands the session to the runner.
pub(in crate::real) async fn signed_in<P: Platform>(
    platform: Arc<P>,
    events: &EventSink,
    mut device: DeviceId,
    result: LoginResult,
    done: &UnboundedSender<LoggedIn>,
) {
    if let Some(hints) = result.server_hints.filter(|h| *h != device.server_hints) {
        device.server_hints = hints;
        let (p, d) = (platform.clone(), device.clone());
        if let Err(e) = blocking(move || p.save_device(&d)).await {
            log::warn!("cannot store sp_mtn/bkt in the device file: {e}");
        }
    }
    let session = result.session;
    let (p, s) = (platform.clone(), session.clone());
    if let Err(e) = blocking(move || p.save_session(&s)).await {
        emit_to(
            events,
            ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.session_not_saved", &[("e", &e.clone())]),
            },
        );
    }
    let _ = done.send(LoggedIn {
        session: Box::new(session),
        device,
    });
}
