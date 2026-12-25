use super::*;
use crate::testing::MemorySecrets;

fn opened(key: &DataKey, context: &str, file: &[u8]) -> (Vec<u8>, u64, bool) {
    match key.open(context, file) {
        Opened::Records {
            bytes,
            len,
            damaged,
        } => (bytes, len, damaged),
        Opened::WrongKey => panic!("wrong key"),
        Opened::NotSealed => panic!("not sealed"),
    }
}

fn two_records(key: &DataKey) -> Vec<u8> {
    let mut file = key.seal("a", b"first secret\n").unwrap();
    let at = file.len();
    file.extend(key.record("a", at, b"second\n").unwrap());
    file
}

#[test]
fn records_open_in_order_and_hide_their_words() {
    let key = DataKey::new([7; 32]);
    let file = two_records(&key);
    assert!(!file.windows(6).any(|w| w == b"secret" || w == b"second"));
    let (bytes, len, damaged) = opened(&key, "a", &file);
    assert_eq!(bytes, b"first secret\nsecond\n");
    assert_eq!((len, damaged), (file.len() as u64, false));
    assert_ne!(
        key.seal("a", b"same").unwrap(),
        key.seal("a", b"same").unwrap()
    );
}

#[test]
fn another_key_name_or_place_does_not_open() {
    let key = DataKey::new([7; 32]);
    let file = two_records(&key);
    assert!(matches!(
        DataKey::new([8; 32]).open("a", &file),
        Opened::WrongKey
    ));
    assert!(matches!(key.open("a", b"{\"plain\":1}"), Opened::NotSealed));
    assert!(matches!(
        key.open("a", &file[..HEADER - 1]),
        Opened::NotSealed
    ));
    assert_eq!(opened(&key, "b", &file).0, b"");
    // The second record moved to where the first stands.
    let first = key.seal("a", b"first secret\n").unwrap().len();
    let mut moved = key.header();
    moved.extend_from_slice(&file[first..]);
    let (bytes, _, damaged) = opened(&key, "a", &moved);
    assert!(bytes.is_empty() && damaged);
}

#[test]
fn a_damaged_record_costs_only_itself_and_a_cut_one_is_left_out() {
    let key = DataKey::new([7; 32]);
    let file = two_records(&key);
    let first = key.seal("a", b"first secret\n").unwrap().len();
    let mut bad = file.clone();
    bad[HEADER + 4 + NONCE] ^= 1;
    let (bytes, len, damaged) = opened(&key, "a", &bad);
    assert_eq!(bytes, b"second\n");
    assert!(damaged && len == file.len() as u64);
    for cut in first..file.len() {
        let (bytes, len, damaged) = opened(&key, "a", &file[..cut]);
        assert_eq!(
            (bytes.as_slice(), len),
            (&b"first secret\n"[..], first as u64)
        );
        assert!(!damaged);
    }
    // A length that runs past everything is a cut too.
    let mut long = file.clone();
    long[first..first + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(opened(&key, "a", &long).1, first as u64);
}

#[test]
fn the_key_is_kept_in_the_store_and_never_made_over_sealed_files() {
    let store = MemorySecrets::default();
    let first = fetch(&store, "1", false).unwrap();
    let again = fetch(&store, "1", true).unwrap();
    assert_eq!(first.id, again.id);
    assert_ne!(fetch(&store, "2", false).unwrap().id, first.id);
    // The store was emptied: sealed files get no new key.
    store.delete(&key_account("1")).unwrap();
    assert_eq!(fetch(&store, "1", true).unwrap_err(), NoKey::Locked);
    assert!(store.get(&key_account("1")).unwrap().is_none());
    // Something else under the name stays.
    store.set(&key_account("1"), "not a key").unwrap();
    assert_eq!(fetch(&store, "1", false).unwrap_err(), NoKey::NoStore);
    assert_eq!(store.get(&key_account("1")).unwrap().unwrap(), "not a key");
}

#[test]
fn a_blob_is_sealed_with_a_key_and_locked_without_it() {
    let root = Path::new("/nowhere/at-rest-blob");
    let plain = seal_blob(root, "1", "f", b"words").unwrap();
    assert_eq!(plain, b"words");
    set_key(root, "1", Some(DataKey::new([7; 32])));
    let sealed = seal_blob(root, "1", "f", b"words").unwrap();
    assert_ne!(sealed, b"words");
    let read = |file: &[u8]| open_blob(root, "1", "f", file.to_vec());
    let bytes = |sealed| Blob::Bytes {
        bytes: b"words".to_vec(),
        sealed,
    };
    assert_eq!(read(&sealed), bytes(true));
    // What was written before there was a key.
    assert_eq!(read(&plain), bytes(false));
    assert_eq!(read(&sealed[..sealed.len() - 1]), Blob::Damaged);
    set_key(root, "1", Some(DataKey::new([8; 32])));
    assert_eq!(read(&sealed), Blob::Locked);
    set_key(root, "1", None);
    assert_eq!(read(&sealed), Blob::Locked);
    assert_eq!(open_blob(root, "2", "f", sealed), Blob::Locked);
}
