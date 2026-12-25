//! Chat messages out of a Zalo PC backup database.
//!
//! Zalo PC does not document its local schema. This finds the message table by what it holds
//! instead of by name: a table with a text column (`content`, `msg`, `message`, `body`, `text`)
//! and a conversation column (`idTo`, `conversationId`, `threadId`, ...) or a sender column
//! (`uidFrom`, `senderId`, ...), reading the id, sender and time columns when there are any.
//! Column names are compared ignoring case and underscores. Only text is imported; rich
//! contents (stickers, files, `BinNet` blobs) that are not valid UTF-8 are skipped.

use crate::sqlite::{Database, SqliteError, Table, Value};

const TEXT: &[&str] = &["content", "msg", "message", "body", "text", "msgcontent"];
const CONVERSATION: &[&str] = &[
    "idto",
    "conversationid",
    "convid",
    "threadid",
    "chatid",
    "toid",
    "conversation",
    "peerid",
];
const SENDER: &[&str] = &[
    "uidfrom", "senderid", "fromuid", "sender", "fromid", "userid", "uid",
];
const TIME: &[&str] = &[
    "senddttm",
    "ts",
    "timestamp",
    "msgtime",
    "sendtime",
    "createdat",
    "time",
    "date",
];
const ID: &[&str] = &[
    "globalmsgid",
    "msgid",
    "messageid",
    "climsgid",
    "clientmsgid",
    "id",
];

/// One text message found in a backup.
#[derive(Clone, PartialEq, Eq)]
pub struct BackupMessage {
    /// The conversation: the other user's id, or the group's.
    pub conversation: String,
    /// Who wrote it; empty if the table has no sender column.
    pub sender: String,
    /// Milliseconds since the epoch; 0 if unknown.
    pub ts_ms: i64,
    /// A stable id within the backup (the table's id column, else `table:rowindex`).
    pub id: String,
    pub text: String,
}

zalo_redact::redacted_debug!(struct BackupMessage { ts_ms });

/// What an import found.
#[derive(Clone, Default)]
pub struct Extracted {
    pub messages: Vec<BackupMessage>,
    /// The tables the messages came from.
    pub tables: Vec<String>,
    /// A table had more rows than are read: the rest were left out.
    pub cut: bool,
}

zalo_redact::redacted_debug!(
    struct Extracted {}
);

fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn find(table: &Table, names: &[&str]) -> Option<usize> {
    // Earlier names in `names` win over later ones.
    names
        .iter()
        .find_map(|want| table.columns.iter().position(|c| normalize(c) == *want))
}

/// Timestamps in seconds (before year 5138 as milliseconds) become milliseconds.
fn to_millis(ts: i64) -> i64 {
    if (1..100_000_000_000).contains(&ts) {
        ts * 1000
    } else {
        ts
    }
}

/// Reads the messages of every table that looks like one. `progress(done, total)` counts tables.
pub fn extract(
    db: &Database<'_>,
    progress: impl FnMut(usize, usize),
) -> Result<Extracted, SqliteError> {
    extract_up_to(db, crate::sqlite::MAX_ROWS, progress)
}

fn extract_up_to(
    db: &Database<'_>,
    max_rows: usize,
    mut progress: impl FnMut(usize, usize),
) -> Result<Extracted, SqliteError> {
    let tables = db.tables()?;
    let total = tables.len();
    let mut out = Extracted::default();
    let mut budget = db.payload_budget();
    for (done, table) in tables.iter().enumerate() {
        progress(done, total);
        let Some(text) = find(table, TEXT) else {
            continue;
        };
        let conversation = find(table, CONVERSATION);
        let sender = find(table, SENDER);
        if conversation.is_none() && sender.is_none() {
            continue;
        }
        let time = find(table, TIME);
        let id = find(table, ID);
        let before = out.messages.len();
        let (rows, cut) = db.rows_within(table, max_rows, &mut budget)?;
        out.cut |= cut;
        for (n, row) in rows.iter().enumerate() {
            let Some(body) = row.get(text).and_then(Value::as_text) else {
                continue;
            };
            let body = body.trim();
            if body.is_empty() {
                continue;
            }
            let cell = |i: Option<usize>| i.and_then(|i| row.get(i)).map(Value::display);
            // A direct chat table with only a sender column groups by sender.
            let conv = cell(conversation)
                .filter(|c| !c.is_empty())
                .or_else(|| cell(sender).filter(|s| !s.is_empty()));
            let Some(conv) = conv else { continue };
            out.messages.push(BackupMessage {
                conversation: conv,
                sender: cell(sender).unwrap_or_default(),
                ts_ms: time
                    .and_then(|i| row.get(i))
                    .and_then(Value::as_int)
                    .map_or(0, to_millis),
                id: cell(id)
                    .filter(|i| !i.is_empty())
                    .unwrap_or_else(|| format!("{}:{n}", table.name)),
                text: body.to_owned(),
            });
        }
        if out.messages.len() > before {
            out.tables.push(table.name.clone());
        }
    }
    progress(total, total);
    out.messages
        .sort_by(|a, b| (&a.conversation, a.ts_ms, &a.id).cmp(&(&b.conversation, b.ts_ms, &b.id)));
    Ok(out)
}

/// Decrypts a backup in memory and reads the messages of every database in it.
pub fn extract_from_backup(
    ciphertext: &[u8],
    private_key: &str,
    mut progress: impl FnMut(&str),
) -> Result<Extracted, crate::BackupError> {
    progress("decrypt");
    let entries = crate::decrypt(ciphertext, private_key)?;
    let mut out = Extracted::default();
    let mut found_db = false;
    for entry in entries.iter().filter(|e| e.is_sqlite()) {
        found_db = true;
        progress(&entry.name);
        let Ok(db) = Database::open(&entry.data) else {
            continue;
        };
        // A database that cannot be read (another schema) is skipped, not fatal.
        if let Ok(found) = extract(&db, |_, _| {}) {
            out.messages.extend(found.messages);
            out.tables.extend(found.tables);
            out.cut |= found.cut;
        }
    }
    if !found_db {
        return Err(crate::BackupError::NoDatabase);
    }
    Ok(out)
}

#[cfg(test)]
mod cut_tests {
    use super::*;

    /// A table longer than what is read says that something was left out, and only then.
    #[test]
    fn a_table_longer_than_the_limit_says_so() {
        let data: &[u8] = include_bytes!("../tests/fixtures/msg.db");
        let db = Database::open(data).expect("the fixture");
        let all = extract_up_to(&db, usize::MAX - 1, |_, _| {}).expect("read it");
        assert!(!all.cut && all.messages.len() > 1);
        let short = extract_up_to(&db, 1, |_, _| {}).expect("read it");
        assert!(short.cut && short.messages.len() < all.messages.len());
    }

    /// Ten tables of a made-up file whose rows are all the same bytes: read one table at a time
    /// they would take ten times the file.
    #[test]
    fn tables_that_share_their_rows_are_refused() {
        let data: &[u8] = include_bytes!("../tests/fixtures/shared_rows.db");
        let db = Database::open(data).expect("the fixture");
        assert_eq!(db.tables().expect("its tables").len(), 10);
        let got = extract(&db, |_, _| {});
        assert!(
            matches!(got, Err(SqliteError::Corrupt("cells overlap"))),
            "{:?}",
            got.map(|e| e.messages.len())
        );
    }
}
