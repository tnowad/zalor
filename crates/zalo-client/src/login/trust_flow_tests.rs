//! The trusted-device QR login end to end over the scripted transport. The answers are shaped
//! after the bundle (`docs/re/trusted_device_protocol.md`, "Login flow"); none of this was
//! seen on the wire.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use zalo_sync::trust::LinkingQr;

use super::qr::{QrEvent, QrLogin, QrOptions, QrOutcome, Step};
use super::trust::fixtures::Primary;
use super::trust::{ConfirmProof, LinkingState, TrustStore};
use crate::error::Error;
use crate::hosts::HostMap;
use crate::http::{ApiClient, ClientInfo, HttpRequest, HttpResponse};
use crate::testing::{FakePlain, FakePreLogin, ScriptedTransport};
use crate::{LoginCodecs, Params};

const AUTH: &str = "https://wpa.zaloapp.com";
const SCAN: &str = "https://qr-id.zaloapp.com/polling/qr/waiting?src=pc&code=C1";
const CFIRM: &str = "https://qr-id.zaloapp.com/polling/qr/pc-status?src=pc&code=C1";
const SCAN2: &str = "https://qr-id.zaloapp.com/polling/qr/waiting?src=pc&code=C2";
const CFIRM2: &str = "https://qr-id.zaloapp.com/polling/qr/pc-status?src=pc&code=C2";

fn client(t: ScriptedTransport) -> ApiClient<ScriptedTransport> {
    let mut info = ClientInfo::new("imei-1", "box");
    info.zpw_type = 25;
    ApiClient::new(t, info, HostMap::new())
}

fn enc(v: &Value) -> String {
    format!("p:{v}")
}

fn server_info(t: &ScriptedTransport, trusted: i32) {
    t.push_ok(
        &format!("{AUTH}/api/login/getServerInfo"),
        200,
        &json!({"error_code": 0, "data": {"setttings": {"authentication": {"trusted_device": {
            "self_g": trusted, "qr_format_trust_device": trusted, "logo_qr": 1
        }}}}})
        .to_string(),
    );
}

/// `reqqr` with the trusted-device format: no picture, a token.
fn reqqr(t: &ScriptedTransport) {
    let data = json!({
        "token_id": "zaloqr:v2_T1", "qr_timeout": 120, "qr_retry": 3,
        "chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM,
    });
    t.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &json!({"error_code": 0, "error_message": "", "data": enc(&data)}).to_string(),
    );
}

fn login_info(t: &ScriptedTransport) {
    let data = json!({
        "uid": "555", "zpw_enk": "S0VZ",
        "zpw_service_map_v3": {"chat": ["https://tt-chat3-wpa.chat.zalo.me"]},
    });
    t.push_ok(
        &format!("{AUTH}/api/login/getLoginInfo"),
        200,
        &json!({"error_code": 0, "data": enc(&data)}).to_string(),
    );
}

fn codecs() -> LoginCodecs<'static> {
    LoginCodecs {
        pre_login: &FakePreLogin,
        signed_plain: &FakePlain,
    }
}

fn opts(store: &Arc<TrustStore>) -> QrOptions {
    QrOptions {
        trust_store: Some(store.clone()),
        ..QrOptions::default()
    }
}

/// Steps until the next event.
async fn next_event(flow: &mut QrLogin<'_, ScriptedTransport>) -> QrEvent {
    loop {
        match flow.step().await.unwrap() {
            Step::Event(e) => return e,
            Step::Pending => {}
            Step::Done(o) => panic!("flow ended early: {o:?}"),
        }
    }
}

fn qr_of(e: &QrEvent) -> LinkingQr {
    let (QrEvent::QrReady(c) | QrEvent::SecondQr(c)) = e else {
        panic!("not a QR event: {e:?}")
    };
    assert!(c.image_base64.is_none());
    LinkingQr::parse(c.content.as_deref().expect("QR text")).expect("a linking QR")
}

fn scan_answer(link_data: Option<(String, String)>) -> String {
    let mut data = json!({"display_name": "Lan", "avatar": ""});
    if let Some((d, h)) = link_data {
        data["link_data"] = json!({"enc_link_data": d, "enc_link_hmac": h});
    }
    json!({"error_code": 0, "data": data}).to_string()
}

fn proof_of(req: &HttpRequest) -> ConfirmProof {
    let q = |k: &str| {
        req.url
            .query_pairs()
            .find(|(n, _)| n == k)
            .unwrap_or_else(|| panic!("no {k} in {}", req.url))
            .1
            .into_owned()
    };
    ConfirmProof {
        linking_metadata: q("encLinkingMetaData"),
        account_sign: q("encAccountSign"),
        device_sign: q("encDeviceSign"),
        public_key: q("encPK"),
    }
}

fn confirm_ok(devices: Option<Value>) -> HttpResponse {
    let mut data = json!({"uid": "555", "zpw_sek": "SEK", "zpw_kt": "KT", "dkey": "D"});
    if let Some(d) = devices {
        data["devices"] = d;
    }
    HttpResponse {
        status: 200,
        body: json!({"error_code": 0, "data": data}).to_string(),
    }
}

fn reqqr_params(req: &HttpRequest) -> Params {
    let (_, p) = req.url.query_pairs().find(|(k, _)| k == "params").unwrap();
    Params::from_json(p.strip_prefix("p:").unwrap()).unwrap()
}

/// First login of a new device: QR1 is ours, the scan asks for a second QR (-20), the phone
/// scans that, the proof rides on the confirm URL, and the signed list is verified and stored.
#[tokio::test(start_paused = true)]
async fn first_link_through_a_second_qr() {
    let t = ScriptedTransport::new();
    server_info(&t, 1);
    reqqr(&t);
    t.push_ok(
        SCAN,
        200,
        &json!({"error_code": -20, "error_message": "second layer", "data": {
            "ntk": "NTK2", "uid": "", "master_id": "", "regen_qr": 0, "qr_timeout": 90,
            "qr_retry": 2, "chk_wait_scan": SCAN2, "chk_wait_cfirm": CFIRM2
        }})
        .to_string(),
    );
    let c = client(t);
    let store = Arc::new(TrustStore::in_memory());
    let mut flow = QrLogin::new(&c, codecs(), opts(&store));

    let first = next_event(&mut flow).await;
    let qr1 = qr_of(&first);
    assert_eq!(qr1.token, "zaloqr:v2_T1");
    assert!(qr1.linking_secret.is_some() && qr1.relink_id.is_none());
    // reqqr asks for the client-made QR in the trusted format.
    let sent = reqqr_params(&c.transport().requests()[1]);
    assert_eq!(sent.get("self_g"), Some(&json!(1)));
    assert_eq!(sent.get("qr_form"), Some(&json!(1)));

    let second = next_event(&mut flow).await;
    let qr2 = qr_of(&second);
    assert!(matches!(second, QrEvent::SecondQr(_)));
    assert_eq!(qr2.token, "NTK2");
    // A new link has no stored identity to reuse, so the second QR has its own key.
    assert_ne!(qr2.identity_key, qr1.identity_key);
    assert!(store.latest().is_none());

    let primary = Primary::new();
    c.transport()
        .push_ok(SCAN2, 200, &scan_answer(Some(primary.link_data(&qr2, 42))));
    assert!(matches!(
        next_event(&mut flow).await,
        QrEvent::Scanned { .. }
    ));

    c.transport().push_fn(CFIRM2, move |req| {
        let proof = proof_of(req);
        let pk = proof.public_key.clone();
        Ok(confirm_ok(Some(primary.devices(&proof, 42, &pk))))
    });
    login_info(c.transport());
    assert_eq!(next_event(&mut flow).await, QrEvent::Confirmed);
    let outcome = loop {
        if let Step::Done(o) = flow.step().await.unwrap() {
            break o;
        }
    };
    let QrOutcome::LoggedIn(res) = outcome else {
        panic!("not logged in")
    };
    assert_eq!(res.session.uid, "555");

    // The confirm URL carried the four values, URL-encoded.
    let confirm = c
        .transport()
        .requests()
        .into_iter()
        .find(|r| r.url.as_str().starts_with(CFIRM2))
        .unwrap();
    let raw = confirm.url.query().unwrap();
    assert!(
        raw.contains("&encLinkingMetaData=") && raw.contains("&encPK="),
        "{raw}"
    );
    assert!(!raw.contains('+') || raw.contains("%2B"), "{raw}");
    assert_eq!(B64.decode(proof_of(&confirm).public_key).unwrap().len(), 33);

    // The link is stored, and the next login re-links with it.
    let saved = store.latest().expect("link stored");
    assert_eq!(
        (saved.uid.as_str(), saved.master_id.as_str()),
        ("555", "8412345678")
    );
    assert_eq!(saved.link_id, 42);
    let again = LinkingState::create(&store, None, Some("555"));
    assert!(again.is_relink() && again.link_uid() == Some("555"));
    // Not for another account, nor when nobody can say who will scan.
    assert!(!LinkingState::create(&store, None, Some("556")).is_relink());
    assert!(!LinkingState::create(&store, None, None).is_relink());
}

/// With a stored link the first QR is a re-link: no secret, a relink id, the same key.
#[tokio::test(start_paused = true)]
async fn the_next_login_shows_a_relink_qr() {
    let store = Arc::new(TrustStore::in_memory());
    // Link once the short way, through the state API.
    let mut state = LinkingState::create(&store, None, None);
    let qr = LinkingQr::parse(&state.generate_qr("T", 1)).unwrap();
    let primary = Primary::new();
    let (data, mac) = primary.link_data(&qr, 7);
    let proof = state.create_proof(&data, &mac).unwrap();
    state
        .complete(
            &store,
            "555",
            &primary.devices(&proof, 7, &proof.public_key),
        )
        .unwrap();

    let t = ScriptedTransport::new();
    server_info(&t, 1);
    reqqr(&t);
    let c = client(t);
    let expected = QrOptions {
        expected_uid: Some("555".into()),
        ..opts(&store)
    };
    let mut flow = QrLogin::new(&c, codecs(), expected);
    let qr1 = qr_of(&next_event(&mut flow).await);
    assert!(qr1.linking_secret.is_none());
    assert_eq!(qr1.relink_id.as_ref().map(Vec::len), Some(32));
    assert_eq!(qr1.identity_key, qr.identity_key);

    // Another account, or nobody known: a new link, nothing of the first account in it.
    for expected_uid in [Some("556".to_owned()), None] {
        let t = ScriptedTransport::new();
        server_info(&t, 1);
        reqqr(&t);
        let c = client(t);
        let other = QrOptions {
            expected_uid,
            ..opts(&store)
        };
        let mut flow = QrLogin::new(&c, codecs(), other);
        let fresh = qr_of(&next_event(&mut flow).await);
        assert!(fresh.linking_secret.is_some() && fresh.relink_id.is_none());
        assert_ne!(fresh.identity_key, qr.identity_key);
    }
}

/// -21 on the second QR: the stored link is forgotten and the flow fails.
#[tokio::test(start_paused = true)]
async fn a_refused_relink_clears_the_stored_link() {
    let store = Arc::new(TrustStore::in_memory());
    let mut state = LinkingState::create(&store, None, None);
    let qr = LinkingQr::parse(&state.generate_qr("T", 1)).unwrap();
    let primary = Primary::new();
    let (data, mac) = primary.link_data(&qr, 7);
    let proof = state.create_proof(&data, &mac).unwrap();
    state
        .complete(
            &store,
            "555",
            &primary.devices(&proof, 7, &proof.public_key),
        )
        .unwrap();

    let t = ScriptedTransport::new();
    server_info(&t, 1);
    reqqr(&t);
    t.push_ok(
        SCAN,
        200,
        &json!({"error_code": -20, "data": {"ntk": "N2", "uid": "555", "master_id": "8412345678",
            "chk_wait_scan": SCAN2, "chk_wait_cfirm": CFIRM2}})
        .to_string(),
    );
    t.push_ok(
        SCAN2,
        200,
        r#"{"error_code":-21,"error_message":"relink failed"}"#,
    );
    let c = client(t);
    let expected = QrOptions {
        expected_uid: Some("555".into()),
        ..opts(&store)
    };
    let mut flow = QrLogin::new(&c, codecs(), expected);
    next_event(&mut flow).await;
    let second = qr_of(&next_event(&mut flow).await);
    assert!(
        second.relink_id.is_some(),
        "the stored link is used for QR2"
    );
    let err = loop {
        match flow.step().await {
            Err(e) => break e,
            Ok(Step::Done(o)) => panic!("{o:?}"),
            Ok(_) => {}
        }
    };
    assert!(matches!(err, Error::Login(m) if m.contains("-21")));
    assert!(store.latest().is_none());
}

/// A list signed by someone else fails the login and stores nothing; so does a missing list.
#[tokio::test(start_paused = true)]
async fn a_bad_or_missing_device_list_fails_the_login() {
    for forged in [true, false] {
        let t = ScriptedTransport::new();
        server_info(&t, 1);
        reqqr(&t);
        let c = client(t);
        let store = Arc::new(TrustStore::in_memory());
        let mut flow = QrLogin::new(&c, codecs(), opts(&store));
        let qr = qr_of(&next_event(&mut flow).await);
        let primary = Primary::new();
        c.transport()
            .push_ok(SCAN, 200, &scan_answer(Some(primary.link_data(&qr, 3))));
        next_event(&mut flow).await;
        let other = Primary::new();
        c.transport().push_fn(CFIRM, move |req| {
            let proof = proof_of(req);
            let pk = proof.public_key.clone();
            Ok(confirm_ok(forged.then(|| other.devices(&proof, 3, &pk))))
        });
        let err = loop {
            match flow.step().await {
                Err(e) => break e,
                Ok(Step::Done(o)) => panic!("{o:?}"),
                Ok(_) => {}
            }
        };
        assert!(matches!(err, Error::Login(_)), "{err:?}");
        assert!(store.latest().is_none());
    }
}

/// The scan answer without `link_data` in the trusted format makes no proof; the confirm URL
/// stays as the server gave it.
#[tokio::test(start_paused = true)]
async fn scan_without_link_data_keeps_the_confirm_url() {
    let t = ScriptedTransport::new();
    server_info(&t, 1);
    reqqr(&t);
    t.push_ok(SCAN, 200, &scan_answer(None));
    let c = client(t);
    let store = Arc::new(TrustStore::in_memory());
    let mut flow = QrLogin::new(&c, codecs(), opts(&store));
    next_event(&mut flow).await;
    assert!(matches!(
        next_event(&mut flow).await,
        QrEvent::Scanned { .. }
    ));
    c.transport().push_ok(CFIRM, 200, r#"{"error":-10}"#);
    flow.step().await.unwrap();
    let last = c.transport().requests().pop().unwrap();
    assert_eq!(last.url.as_str(), CFIRM);
}

/// Flags off (the captured state): the classic flow, `self_g=0`/`qr_form=0`, and a stored link
/// is marked dormant after the login.
#[tokio::test(start_paused = true)]
async fn flags_off_is_the_classic_flow_and_marks_the_link_dormant() {
    let store = Arc::new(TrustStore::in_memory());
    let mut state = LinkingState::create(&store, None, None);
    let qr = LinkingQr::parse(&state.generate_qr("T", 1)).unwrap();
    let primary = Primary::new();
    let (data, mac) = primary.link_data(&qr, 7);
    let proof = state.create_proof(&data, &mac).unwrap();
    state
        .complete(
            &store,
            "555",
            &primary.devices(&proof, 7, &proof.public_key),
        )
        .unwrap();

    let t = ScriptedTransport::new();
    server_info(&t, 0);
    t.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &json!({"error_code": 0, "data": enc(&json!({
            "base64_qr": "iVBORw0KGgo=", "chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM
        }))})
        .to_string(),
    );
    t.push_ok(SCAN, 200, &scan_answer(None));
    t.push_ok(CFIRM, 200, &confirm_ok(None).body);
    login_info(&t);
    let c = client(t);
    let out = QrLogin::new(&c, codecs(), opts(&store))
        .run(|_| {})
        .await
        .unwrap();
    assert!(matches!(out, QrOutcome::LoggedIn(_)));
    let sent = reqqr_params(&c.transport().requests()[1]);
    assert_eq!(sent.get("self_g"), Some(&json!(0)));
    assert_eq!(sent.get("qr_form"), Some(&json!(0)));
    assert!(store.latest().unwrap().dormant);
}
