//! Reading messages out of a (synthetic) Zalo PC backup: a `SQLite` file built with the sqlite3
//! shell (1 KiB pages, so the table is a multi-level b-tree with an overflow chain) packed into a
//! ZDB4.0 container.

use zalo_backup::messages::{extract, extract_from_backup};
use zalo_backup::sqlite::Database;
use zalo_backup::{BackupError, Entry, build, decrypt};

const DB: &[u8] = include_bytes!("fixtures/msg.db");

#[test]
fn reads_tables_and_rows_of_a_multi_level_database() {
    let db = Database::open(DB).unwrap();
    let tables = db.tables().unwrap();
    let names: Vec<_> = tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["message", "conversation"]);
    let message = &tables[0];
    assert_eq!(message.columns[1], "msgId");
    let rows = db.rows(message).unwrap();
    assert_eq!(rows.len(), 402);
    // The INTEGER PRIMARY KEY column is the rowid, not NULL.
    assert_eq!(rows[0][0].as_int(), Some(1));
    assert_eq!(rows[401][0].as_int(), Some(402));
    assert_eq!(
        rows[6][5].as_text(),
        Some("Tin nhắn số 7 — xin chào, ăn cơm chưa?")
    );
}

#[test]
fn extracts_text_messages() {
    let db = Database::open(DB).unwrap();
    let found = extract(&db, |_, _| {}).unwrap();
    assert_eq!(found.tables, ["message"]);
    // 400 numbered + the long one; the blank one is dropped.
    assert_eq!(found.messages.len(), 401);
    let group: Vec<_> = found
        .messages
        .iter()
        .filter(|m| m.conversation == "g-77")
        .collect();
    assert_eq!(group.len(), 80);
    assert!(group.windows(2).all(|w| w[0].ts_ms <= w[1].ts_ms));
    let big = found.messages.iter().find(|m| m.id == "big").unwrap();
    // Seconds become milliseconds; the overflow pages are followed.
    assert_eq!(big.ts_ms, 1_700_999_999_000);
    assert!(big.text.len() > 5000, "{}", big.text.len());
    assert!(big.text.starts_with("Dài"));
}

#[test]
fn a_damaged_database_is_refused_without_a_panic() {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % n as u64).unwrap()
    };
    for round in 0..300 {
        let mut data = DB.to_vec();
        for _ in 0..=next(12) {
            // Half of the damage in the first pages, where the schema and the headers are.
            let at = next(if round % 2 == 0 { 3 * 1024 } else { data.len() });
            data[at] = next(256) as u8;
        }
        if round % 5 == 0 {
            data.truncate(next(data.len()));
        }
        if let Ok(db) = Database::open(&data) {
            let _ = extract(&db, |_, _| {});
        }
    }
}

#[test]
fn imports_from_an_encrypted_container() {
    let entries = [
        Entry {
            name: "msg.db".into(),
            data: DB.to_vec(),
        },
        Entry {
            name: "notes.txt".into(),
            data: b"not a database".to_vec(),
        },
    ];
    let backup = build(&entries, "my-secret");
    let mut steps = Vec::new();
    let found = extract_from_backup(&backup, "MY-SECRET", |s| steps.push(s.to_owned())).unwrap();
    assert_eq!(found.messages.len(), 401);
    assert_eq!(steps, ["decrypt", "msg.db"]);

    assert!(matches!(
        extract_from_backup(&backup, "wrong", |_| {}),
        Err(BackupError::BadMagic)
    ));
    let no_db = build(&entries[1..], "k");
    assert!(matches!(
        extract_from_backup(&no_db, "k", |_| {}),
        Err(BackupError::NoDatabase)
    ));
    assert_eq!(decrypt(&backup, "my-secret").unwrap()[0].data, DB);
}

#[test]
fn corrupt_databases_do_not_panic() {
    // Truncations and bit flips must give an error or fewer rows, never a panic.
    for cut in [100, 1024, 5000, 20_000, DB.len() - 1] {
        let _ = Database::open(&DB[..cut]).and_then(|db| extract(&db, |_, _| {}));
    }
    let mut data = DB.to_vec();
    for i in (1024..data.len()).step_by(997) {
        data[i] ^= 0xFF;
    }
    let _ = Database::open(&data).and_then(|db| extract(&db, |_, _| {}));
}
