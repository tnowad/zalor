//! Two simulated devices talking through [`E2eeStore`]: X3DH, the ratchet in
//! both directions, out-of-order and skipped messages, limits, a re-init
//! that archives the old session, and persistence in the middle.

use rand_core::OsRng;
use zalo_e2ee::session::MAX_MESSAGE_KEYS;
use zalo_e2ee::{Address, E2eeStore, Error, LocalIdentity};

fn device(device: u32) -> E2eeStore {
    E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, device, 0))
}

struct Pair {
    a: E2eeStore,
    b: E2eeStore,
    to_b: Address,
    to_a: Address,
}

fn pair() -> Pair {
    let mut a = device(2);
    let b = device(0);
    let to_b = Address::new("200", 0);
    let to_a = Address::new("100", 2);
    let bundle = b.local.as_ref().unwrap().bundle().unwrap();
    a.build_session(&mut OsRng, &to_b, &bundle, 1).unwrap();
    Pair { a, b, to_b, to_a }
}

impl Pair {
    fn a_to_b(&mut self, text: &str) -> String {
        self.a
            .encrypt(&self.to_b, text.as_bytes())
            .unwrap()
            .envelope
    }
    fn b_to_a(&mut self, text: &str) -> String {
        self.b
            .encrypt(&self.to_a, text.as_bytes())
            .unwrap()
            .envelope
    }
    fn b_reads(&mut self, env: &str) -> Result<String, Error> {
        self.b
            .decrypt(&mut OsRng, &self.to_a, env, 2)
            .map(|p| String::from_utf8(p).unwrap())
    }
    fn a_reads(&mut self, env: &str) -> Result<String, Error> {
        self.a
            .decrypt(&mut OsRng, &self.to_b, env, 2)
            .map(|p| String::from_utf8(p).unwrap())
    }
}

#[test]
fn x3dh_then_ratchet_both_ways() {
    let mut p = pair();
    let first = p.a.encrypt(&p.to_b, b"hi").unwrap();
    assert_eq!(first.kind, 3, "prekey message until the first reply");
    assert_eq!(
        first.remote_registration_id,
        p.b.local.as_ref().unwrap().registration_id
    );
    assert_eq!(p.b_reads(&first.envelope).unwrap(), "hi");
    for round in 0..5 {
        let r = p.b_to_a(&format!("reply {round}"));
        assert_eq!(p.a_reads(&r).unwrap(), format!("reply {round}"));
        let m =
            p.a.encrypt(&p.to_b, format!("msg {round}").as_bytes())
                .unwrap();
        assert_eq!(m.kind, 1, "whisper message after the first reply");
        assert_eq!(p.b_reads(&m.envelope).unwrap(), format!("msg {round}"));
    }
    // Bob learned Alice's registration id from her prekey message.
    assert_eq!(
        p.b.remote_registration_id(&p.to_a),
        Some(p.a.local.as_ref().unwrap().registration_id)
    );
}

#[test]
fn out_of_order_and_skipped_messages() {
    let mut p = pair();
    let m: Vec<String> = (0..6).map(|i| p.a_to_b(&format!("a{i}"))).collect();
    // Later prekey messages first; the earlier ones come from skipped keys.
    assert_eq!(p.b_reads(&m[4]).unwrap(), "a4");
    assert_eq!(p.b_reads(&m[0]).unwrap(), "a0");
    assert_eq!(p.b_reads(&m[2]).unwrap(), "a2");
    // Bob replies, Alice ratchets; then Alice's last old-chain messages still arrive.
    let r0 = p.b_to_a("b0");
    let r1 = p.b_to_a("b1");
    assert_eq!(p.a_reads(&r1).unwrap(), "b1");
    let n0 = p.a_to_b("new chain 0");
    assert_eq!(p.b_reads(&n0).unwrap(), "new chain 0");
    assert_eq!(p.b_reads(&m[5]).unwrap(), "a5");
    assert_eq!(p.b_reads(&m[1]).unwrap(), "a1");
    assert_eq!(p.b_reads(&m[3]).unwrap(), "a3");
    assert_eq!(p.a_reads(&r0).unwrap(), "b0");
    // Every message once only.
    assert_eq!(p.b_reads(&m[3]).unwrap_err(), Error::DuplicateMessage(3));
    assert_eq!(p.a_reads(&r1).unwrap_err(), Error::DuplicateMessage(1));
}

#[test]
fn tampering_and_garbage_are_rejected() {
    let mut p = pair();
    let first = p.a_to_b("x");
    p.b_reads(&first).unwrap();
    let r = p.b_to_a("y");
    let mut raw = zalo_e2ee::wire::Envelope::from_base64(&r).unwrap();
    let n = raw.body.len();
    raw.body[n - 12] ^= 0x40; // inside the ciphertext
    assert_eq!(p.a_reads(&raw.to_base64()).unwrap_err(), Error::BadMac);
    // The untouched message still decrypts: the failed attempt left no trace.
    assert_eq!(p.a_reads(&r).unwrap(), "y");
    assert!(matches!(p.a_reads("AQ=="), Err(Error::Malformed(_))));
    assert!(matches!(p.a_reads("Bg=="), Err(Error::UnknownType(6))));
    let unknown = Address::new("999", 0);
    assert!(matches!(
        p.a.decrypt(&mut OsRng, &unknown, &r, 0),
        Err(Error::NoSession(_))
    ));
}

#[test]
fn too_far_in_the_future() {
    let mut p = pair();
    let first = p.a_to_b("x");
    p.b_reads(&first).unwrap();
    let r: Vec<String> = (0..=MAX_MESSAGE_KEYS + 1)
        .map(|i| p.b_to_a(&i.to_string()))
        .collect();
    let last = r.last().unwrap();
    assert!(matches!(p.a_reads(last), Err(Error::TooFarInFuture { .. })));
    assert_eq!(
        p.a_reads(&r[MAX_MESSAGE_KEYS as usize - 1]).unwrap(),
        (MAX_MESSAGE_KEYS - 1).to_string()
    );
}

#[test]
fn reinit_archives_the_old_session_and_keeps_it_readable() {
    let mut p = pair();
    let first = p.a_to_b("old 0");
    p.b_reads(&first).unwrap();
    let late = p.a_to_b("old 1 (late)");
    // Alice re-inits (as after a 548 NOTIFY_DELETE_KEY or a lost session).
    let bundle = p.b.local.as_ref().unwrap().bundle().unwrap();
    p.a.build_session(&mut OsRng, &p.to_b, &bundle, 5).unwrap();
    let fresh = p.a_to_b("new 0");
    assert_eq!(p.b_reads(&fresh).unwrap(), "new 0");
    // A message of the archived session still decrypts.
    assert_eq!(p.b_reads(&late).unwrap(), "old 1 (late)");
    // And the conversation goes on in the new session.
    let r = p.b_to_a("reply");
    assert_eq!(p.a_reads(&r).unwrap(), "reply");
}

#[test]
fn state_survives_save_and_load() {
    let mut p = pair();
    let first = p.a_to_b("before");
    p.b_reads(&first).unwrap();
    let dir = std::env::temp_dir().join(format!("zalo-e2ee-rt-{}", std::process::id()));
    let (pa, pb) = (dir.join("a.json"), dir.join("b.json"));
    p.a.save(&pa).unwrap();
    p.b.save(&pb).unwrap();
    p.a = E2eeStore::load(&pa).unwrap();
    p.b = E2eeStore::load(&pb).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let r = p.b_to_a("after reload");
    assert_eq!(p.a_reads(&r).unwrap(), "after reload");
    let m = p.a_to_b("and back");
    assert_eq!(p.b_reads(&m).unwrap(), "and back");
}

#[test]
fn one_time_prekey_is_used_once() {
    let mut p = pair();
    let before = p.b.local.as_ref().unwrap().prekeys.len();
    let first = p.a_to_b("x");
    p.b_reads(&first).unwrap();
    assert_eq!(p.b.local.as_ref().unwrap().prekeys.len(), before - 1);
}

/// A store written before keys were remembered takes the keys of its sessions as known: no
/// notice, and the next change is noticed. Registering again keeps what is remembered.
#[test]
fn an_older_store_learns_its_keys_without_a_notice() {
    use zalo_e2ee::{Address, E2eeStore, LocalIdentity};

    let mut rng = rand_core::OsRng;
    let phone = E2eeStore::with_identity(LocalIdentity::generate(&mut rng, 0, 0));
    let mut mine = E2eeStore::with_identity(LocalIdentity::generate(&mut rng, 2, 0));
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut rng, &Address::new("u3", 0), &bundle, 1)
        .unwrap();

    let dir = std::env::temp_dir().join(format!("zalor-trust-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("store.json");
    mine.save(&path).unwrap();
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("trust");
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();

    let mut loaded = E2eeStore::load(&path).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let key = bundle.identity_key.to_bytes();
    assert!(loaded.trust.knows("u3", &key));
    assert_eq!(loaded.trust.notices().count(), 0);
    loaded.reset_identity(LocalIdentity::generate(&mut rng, 2, 0));
    assert!(loaded.trust.knows("u3", &key));
    assert!(loaded.trust.observe("u3", 0, &[7; 33]).is_some());
}
