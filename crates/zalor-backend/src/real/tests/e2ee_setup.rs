//! Setting a computer up for encrypted chats from the app: the confirmed command, what goes to
//! Zalo and in which order, the wait for the phone, refusals, the limit, a restart in the
//! middle, replaced keys and signing out.

use rand_core::OsRng;
use zalo_client::api::e2ee::GetE2eeGroups;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, protocol};
use zalor_model::E2eeStatus;
use zalor_model::e2ee::{E2eeSetup, SetupCommand, SetupKeys, SetupProblem, SetupStep};

use super::e2ee::{
    answer, bundle_item, devices, list_answer, reg, restored_over, restored_with, session_push,
};
use super::*;
use crate::real::e2ee::{NOT_SET_UP, REPLACED, store_path};

/// The next E2EE request (cmds 540 to 564), answered with `data`. Returns its command and body:
/// a request nobody expects shows up here.
fn next(h: &Harness, conn: &mut ServerConn, data: Option<&Value>) -> (u16, Value) {
    let frame = h.rt.block_on(async {
        tokio::time::timeout(WAIT, async {
            loop {
                let f = conn.next_frame().await.expect("socket closed");
                if (540..=564).contains(&f.cmd) {
                    return f;
                }
            }
        })
        .await
        .expect("an encryption request")
    });
    let v: Value = serde_json::from_slice(&frame.payload).unwrap();
    if let Some(data) = data {
        assert!(conn.push(frame.cmd, 0, &json!({"reqId": v["reqId"], "data": data})));
    }
    (frame.cmd, v["data"].clone())
}

fn expect(h: &Harness, conn: &mut ServerConn, cmd: u16, data: &Value) -> Value {
    let (got, body) = next(h, conn, Some(data));
    assert_eq!(got, cmd, "{body}");
    body
}

/// A computer with `store`, connected, the list of encrypted chats answered.
fn connected(store: Option<&E2eeStore>) -> (Harness, ServerConn) {
    let (h, mut conn) = restored_with(store);
    h.http.route(&url::<GetE2eeGroups>(), |_| {
        Ok(reply(encrypted(&json!({}))))
    });
    answer(&h, &mut conn, 563, &list_answer(7));
    (h, conn)
}

fn press(h: &mut Harness, command: SetupCommand) {
    let command = h
        .state
        .start_e2ee_setup(command)
        .expect("nothing under way");
    h.send(command);
}

fn until(h: &mut Harness, what: &str, done: impl Fn(&E2eeSetup) -> bool) {
    h.run_until(what, |s, _| done(s.e2ee_setup()));
}

fn stored(h: &Harness) -> E2eeStore {
    E2eeStore::load(&store_path(h.dir.path(), UID)).unwrap()
}

fn phone() -> E2eeStore {
    E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0))
}

fn own_bundles(phone: &E2eeStore) -> Value {
    json!({"err": 0, "keys": [{"uid": UID, "err": 0, "keys": [bundle_item(phone)]}]})
}

/// Answers 541/543 for the account's own devices; returns the init message for the phone.
fn reach_phone(h: &Harness, conn: &mut ServerConn, phone: &E2eeStore) -> String {
    let asked = expect(h, conn, 541, &own_bundles(phone));
    assert_eq!(asked["uids"][0]["uid"], UID);
    let init = expect(h, conn, 543, &json!({"err": 0}));
    assert_eq!(init["uidTo"], UID);
    expect(h, conn, 563, &list_answer(7));
    init["data"][0]["data"].as_str().unwrap().to_owned()
}

/// The phone reads our init and answers it (544).
fn phone_answers(h: &Harness, conn: &mut ServerConn, phone: &mut E2eeStore, init: &str) {
    let pc = Address::new(UID, 2);
    phone.decrypt(&mut OsRng, &pc, init, 1).unwrap();
    let ack = phone
        .encrypt(&pc, protocol::init_plaintext(&[]).as_bytes())
        .unwrap();
    conn.push(
        544,
        1,
        &session_push(544, "77", UID, 0, &json!({"data": ack.envelope})),
    );
    answer(h, conn, 545, &json!({}));
}

#[test]
fn a_confirmed_setup_registers_once_and_finishes_when_the_phone_answers() {
    let mut phone = phone();
    let (mut h, mut conn) = connected(None);
    until(&mut h, "no keys", |s| s.keys == SetupKeys::None);
    press(&mut h, SetupCommand::Register);
    // The model refuses a second press, and the backend ignores one that gets through.
    assert_eq!(h.state.start_e2ee_setup(SetupCommand::Register), None);
    h.send(Command::E2eeSetup(SetupCommand::Register));
    let bundle = expect(&h, &mut conn, 540, &json!({"err": 0, "ts": 1}));
    assert_eq!(bundle["delSS"], 1);
    assert_eq!(bundle["key"]["deviceId"], 2);
    let init = reach_phone(&h, &mut conn, &phone);
    until(&mut h, "the wait", |s| s.step == SetupStep::WaitingForPhone);
    assert!(matches!(
        &h.state.e2ee_setup().keys,
        SetupKeys::Registered { since: Some(_), devices } if devices == &[0]
    ));
    assert!(h.state.e2ee(&u3()).is_some_and(E2eeStatus::is_ready));
    phone_answers(&h, &mut conn, &mut phone, &init);
    until(&mut h, "done", |s| s.step == SetupStep::Done);
    let kept = stored(&h);
    assert!(kept.local.as_ref().is_some_and(|l| l.registered));
    assert!(kept.setup.pending.is_none() && !kept.setup.awaiting_phone);
    assert_eq!(kept.setup.attempts.len(), 1);
}

#[test]
fn refused_keys_change_nothing_and_are_not_sent_again_at_once() {
    let (mut h, mut conn) = connected(None);
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    press(&mut h, SetupCommand::Register);
    expect(&h, &mut conn, 540, &json!({"err": -5}));
    until(&mut h, "the refusal", |s| {
        s.step == SetupStep::Failed(SetupProblem::Refused(-5))
    });
    assert_eq!(h.state.e2ee_setup().keys, SetupKeys::None);
    assert_eq!(
        h.state.e2ee(&u3()),
        Some(&E2eeStatus::NotReady(NOT_SET_UP.to_owned()))
    );
    let kept = stored(&h);
    assert!(kept.local.is_none() && kept.setup.pending.is_none());

    press(&mut h, SetupCommand::Register);
    until(&mut h, "too soon", |s| {
        matches!(s.step, SetupStep::Failed(SetupProblem::TooSoon(_)))
    });
    assert_eq!(stored(&h).setup.attempts.len(), 1);
}

#[test]
fn a_phone_that_is_offline_is_waited_for_across_a_restart_and_can_be_asked_again() {
    let mut phone = phone();
    let (mut h, mut conn) = connected(None);
    press(&mut h, SetupCommand::Register);
    expect(&h, &mut conn, 540, &json!({"err": 0, "ts": 1}));
    reach_phone(&h, &mut conn, &phone);
    until(&mut h, "the wait", |s| s.step == SetupStep::WaitingForPhone);
    let kept = stored(&h);
    drop(h);

    let (mut h, mut conn) = restored_with(Some(&kept));
    h.http.route(&url::<GetE2eeGroups>(), |_| {
        Ok(reply(encrypted(&json!({}))))
    });
    answer(&h, &mut conn, 563, &list_answer(7));
    expect(&h, &mut conn, 564, &json!({"err": 0, "keyId": reg(&kept)}));
    until(&mut h, "still waiting", |s| {
        s.step == SetupStep::WaitingForPhone
    });
    // Asking again sends a new session, never new keys.
    press(&mut h, SetupCommand::AskPhone);
    let init = reach_phone(&h, &mut conn, &phone);
    until(&mut h, "waiting again", |s| {
        s.step == SetupStep::WaitingForPhone
    });
    phone_answers(&h, &mut conn, &mut phone, &init);
    until(&mut h, "done", |s| s.step == SetupStep::Done);
}

#[test]
fn an_unreachable_phone_is_said_so() {
    let (mut h, mut conn) = connected(None);
    press(&mut h, SetupCommand::Register);
    expect(&h, &mut conn, 540, &json!({"err": 0, "ts": 1}));
    // -9: a device of the account has no keys at the server.
    expect(&h, &mut conn, 541, &json!({"err": -9, "keys": []}));
    expect(&h, &mut conn, 563, &list_answer(7));
    until(&mut h, "the problem", |s| {
        s.step == SetupStep::Failed(SetupProblem::Phone)
    });
    assert!(matches!(
        h.state.e2ee_setup().keys,
        SetupKeys::Registered { .. }
    ));
}

/// The app ends after the keys went out and before the answer.
fn interrupted() -> (E2eeStore, u32) {
    let (mut h, mut conn) = connected(None);
    press(&mut h, SetupCommand::Register);
    let (cmd, bundle) = next(&h, &mut conn, None);
    assert_eq!(cmd, 540);
    let sent = u32::try_from(bundle["key"]["preKey"]["iKey"]["id"].as_u64().unwrap()).unwrap();
    let kept = stored(&h);
    assert_eq!(reg_of_pending(&kept), Some(sent));
    assert!(kept.local.is_none());
    (kept, sent)
}

fn reg_of_pending(store: &E2eeStore) -> Option<u32> {
    store.setup.pending.as_ref().map(|l| l.registration_id)
}

#[test]
fn after_a_restart_keys_zalo_took_are_adopted() {
    let (kept, sent) = interrupted();
    let phone = phone();
    let (mut h, mut conn) = restored_with(Some(&kept));
    h.http.route(&url::<GetE2eeGroups>(), |_| {
        Ok(reply(encrypted(&json!({}))))
    });
    answer(&h, &mut conn, 563, &list_answer(7));
    expect(&h, &mut conn, 564, &json!({"err": 0, "keyId": sent}));
    reach_phone(&h, &mut conn, &phone);
    until(&mut h, "the wait", |s| s.step == SetupStep::WaitingForPhone);
    let now = stored(&h);
    assert_eq!(reg(&now), sent);
    assert!(now.setup.pending.is_none());
}

#[test]
fn after_a_restart_keys_zalo_never_got_are_dropped() {
    let (kept, _) = interrupted();
    let (mut h, mut conn) = restored_with(Some(&kept));
    answer(&h, &mut conn, 563, &list_answer(7));
    expect(&h, &mut conn, 564, &json!({"err": -1}));
    // Told at the connection, and again once the question is settled.
    h.run_until("the answer", |_, seen| {
        let told = |e: &&ClientEvent| matches!(e, ClientEvent::E2eeSetup(_));
        seen.iter().filter(told).count() > 1
    });
    assert_eq!(h.state.e2ee_setup().keys, SetupKeys::None);
    assert_eq!(h.state.e2ee_setup().step, SetupStep::Idle);
    let now = stored(&h);
    assert!(now.local.is_none() && now.setup.pending.is_none());
}

#[test]
fn replaced_keys_are_remembered_and_set_up_again_only_when_asked() {
    let (_, mine) = devices();
    let (mut h, mut conn) = connected(Some(&mine));
    expect(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": reg(&mine) ^ 1}),
    );
    until(&mut h, "replaced", |s| s.keys == SetupKeys::Replaced);
    let kept = stored(&h);
    drop(h);

    let (mut h, mut conn) = connected(Some(&kept));
    until(&mut h, "still replaced", |s| s.keys == SetupKeys::Replaced);
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    assert_eq!(
        h.state.e2ee(&u3()),
        Some(&E2eeStatus::NotReady(REPLACED.to_owned()))
    );
    press(&mut h, SetupCommand::Register);
    // The first request after the start: nothing was registered without the press.
    expect(&h, &mut conn, 540, &json!({"err": 0, "ts": 1}));
    reach_phone(&h, &mut conn, &phone());
    until(&mut h, "registered", |s| {
        matches!(s.keys, SetupKeys::Registered { .. })
    });
    assert!(!stored(&h).setup.replaced);
}

#[test]
fn signing_out_in_the_middle_leaves_nothing_behind_for_the_next_account() {
    let (mut h, mut conn) = connected(None);
    press(&mut h, SetupCommand::Register);
    let (cmd, _) = next(&h, &mut conn, None);
    assert_eq!(cmd, 540);
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    assert_eq!(*h.state.e2ee_setup(), E2eeSetup::default());
    assert!(h.state.e2ee(&u3()).is_none());
    assert_eq!(h.state.start_e2ee_setup(SetupCommand::Register), None);
    // What could not be settled stays with the account that asked for it.
    let kept = stored(&h);
    assert!(kept.setup.pending.is_some() && kept.local.is_none());
}

/// Neither an empty answer to the new keys nor one to the question about them drops them.
#[test]
fn an_unreadable_answer_is_no_answer() {
    let (mut h, mut conn) = connected(None);
    press(&mut h, SetupCommand::Register);
    expect(&h, &mut conn, 540, &json!({}));
    expect(&h, &mut conn, 564, &json!({}));
    until(&mut h, "no answer", |s| {
        s.step == SetupStep::Failed(SetupProblem::NoAnswer)
    });
    let kept = stored(&h);
    assert!(kept.setup.pending.is_some() && kept.local.is_none());
}

#[test]
fn a_clock_set_back_does_not_lift_the_limit() {
    let mut before = E2eeStore::default();
    let ahead = crate::real::map::now().millis() + 3_600_000;
    before.setup.attempts = vec![ahead];
    let (mut h, _conn) = connected(Some(&before));
    press(&mut h, SetupCommand::Register);
    until(&mut h, "too soon", |s| {
        matches!(s.step, SetupStep::Failed(SetupProblem::TooSoon(_)))
    });
    // Stored as of now, so the wait ends when the limit says, not when the clock catches up.
    let attempts = stored(&h).setup.attempts;
    assert!(attempts.len() == 1 && attempts[0] < ahead);
}

/// A second process has its own copy of the store and would write over new keys.
#[test]
fn keys_are_not_sent_while_another_process_has_the_account() {
    let mut held = None;
    let (mut h, _conn) = restored_over(None, |dir| {
        let path = dir.join("outbox").join(format!("{UID}.lock"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        file.try_lock().unwrap();
        held = Some(file);
    });
    press(&mut h, SetupCommand::Register);
    until(&mut h, "refused", |s| {
        s.step == SetupStep::Failed(SetupProblem::Storage)
    });
    drop(held);
}

/// Keys taken, and the app gone before the phone was told: the next start tells it, once.
#[test]
fn a_phone_that_was_never_told_is_asked_once_by_itself() {
    let (_, mut kept) = devices();
    kept.setup.awaiting_phone = true;
    kept.setup.ask_owed = true;
    let phone = phone();
    let (mut h, mut conn) = connected(Some(&kept));
    expect(&h, &mut conn, 564, &json!({"err": 0, "keyId": reg(&kept)}));
    reach_phone(&h, &mut conn, &phone);
    until(&mut h, "the wait", |s| s.step == SetupStep::WaitingForPhone);
    let now = stored(&h);
    assert!(!now.setup.ask_owed && now.setup.awaiting_phone);
    drop(h);

    let (mut h, mut conn) = connected(Some(&now));
    expect(&h, &mut conn, 564, &json!({"err": 0, "keyId": reg(&now)}));
    press(&mut h, SetupCommand::AskPhone);
    // The next request is the press's own: nothing was asked before it.
    let (cmd, _) = next(&h, &mut conn, None);
    assert_eq!(cmd, 541);
}
