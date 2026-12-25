//! A small, bounds-checked reader for `SQLite` 3 database files held in memory.
//!
//! Zalo PC backups carry `SQLite` databases. Reading them needs only the file format (tables are
//! b-trees of records), so this avoids a C dependency: it lists the tables and returns their rows
//! as [`Value`]s. It reads rowid tables only (no `WITHOUT ROWID`, no indexes, no views) and never
//! panics on malformed input; anything it cannot follow is an [`SqliteError`].

use std::collections::HashSet;

const HEADER: &[u8; 16] = b"SQLite format 3\0";
/// Depth limit for b-tree recursion; real trees are a handful of levels deep.
const MAX_DEPTH: usize = 40;
/// Rows read from one table at most, so a hostile file cannot exhaust memory.
pub(crate) const MAX_ROWS: usize = 5_000_000;
/// `SQLite`'s own limit; every row is padded to the number of columns.
const MAX_COLUMNS: usize = 2000;

#[derive(Debug, thiserror::Error)]
pub enum SqliteError {
    #[error("not a SQLite 3 database")]
    NotSqlite,
    #[error("corrupt database: {0}")]
    Corrupt(&'static str),
    #[error("unsupported database: {0}")]
    Unsupported(&'static str),
}

/// One column value.
#[derive(Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

zalo_redact::redacted_debug!(
    enum Value {
        Null,
        Int,
        Real,
        Text,
        Blob,
    }
);

impl Value {
    /// The text, or a blob that is valid UTF-8.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            Self::Blob(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "timestamps are whole numbers"
            )]
            Self::Real(f) if f.is_finite() => Some(*f as i64),
            Self::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    /// The value as it would be printed: text as is, numbers in decimal.
    pub fn display(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Int(i) => i.to_string(),
            Self::Real(f) => f.to_string(),
            Self::Text(s) => s.clone(),
            Self::Blob(b) => String::from_utf8_lossy(b).into_owned(),
        }
    }
}

/// A table: its name, column names and the root page of its b-tree.
#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    root: u32,
    /// The column that aliases the rowid (`INTEGER PRIMARY KEY`): stored as NULL in the record.
    rowid_column: Option<usize>,
}

impl Table {
    /// Index of the column named `name`, ignoring case.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

pub struct Database<'a> {
    data: &'a [u8],
    page_size: usize,
    usable: usize,
    encoding: Encoding,
}

impl<'a> Database<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, SqliteError> {
        if !data.starts_with(HEADER) || data.len() < 100 {
            return Err(SqliteError::NotSqlite);
        }
        let raw = u16::from_be_bytes([data[16], data[17]]);
        let page_size = match raw {
            1 => 65536,
            n if n >= 512 && n.is_power_of_two() => usize::from(n),
            _ => return Err(SqliteError::Corrupt("page size")),
        };
        let usable = page_size - usize::from(data[20]);
        if usable < 480 {
            return Err(SqliteError::Corrupt("reserved space"));
        }
        let encoding = match u32::from_be_bytes([data[56], data[57], data[58], data[59]]) {
            0 | 1 => Encoding::Utf8,
            2 => Encoding::Utf16Le,
            3 => Encoding::Utf16Be,
            _ => return Err(SqliteError::Unsupported("text encoding")),
        };
        Ok(Self {
            data,
            page_size,
            usable,
            encoding,
        })
    }

    fn page(&self, number: u32) -> Result<&'a [u8], SqliteError> {
        let n = usize::try_from(number).map_err(|_| SqliteError::Corrupt("page number"))?;
        let start = n
            .checked_sub(1)
            .and_then(|n| n.checked_mul(self.page_size))
            .ok_or(SqliteError::Corrupt("page number"))?;
        self.data
            .get(start..start + self.page_size)
            .ok_or(SqliteError::Corrupt("page beyond the end of the file"))
    }

    /// The user tables, in schema order.
    pub fn tables(&self) -> Result<Vec<Table>, SqliteError> {
        let master = Table {
            name: "sqlite_master".into(),
            columns: ["type", "name", "tbl_name", "rootpage", "sql"]
                .map(String::from)
                .to_vec(),
            root: 1,
            rowid_column: None,
        };
        let mut tables = Vec::new();
        for row in self.rows(&master)? {
            let [Value::Text(kind), Value::Text(name), _, root, sql, ..] = &row[..] else {
                continue;
            };
            // Two names for one b-tree would read it, and keep its rows, over and over.
            if kind != "table"
                || name.starts_with("sqlite_")
                || tables
                    .iter()
                    .any(|t: &Table| Some(i64::from(t.root)) == root.as_int())
            {
                continue;
            }
            let Some(root) = root.as_int().and_then(|r| u32::try_from(r).ok()) else {
                continue;
            };
            let sql = sql.as_text().unwrap_or_default();
            let upper = sql.to_ascii_uppercase();
            if upper.contains("WITHOUT ROWID") || upper.starts_with("CREATE VIRTUAL") {
                continue;
            }
            let (columns, rowid_column) = parse_columns(sql);
            tables.push(Table {
                name: name.clone(),
                columns,
                root,
                rowid_column,
            });
        }
        Ok(tables)
    }

    /// Every row of `table`, in rowid order, up to 5,000,000.
    pub fn rows(&self, table: &Table) -> Result<Vec<Vec<Value>>, SqliteError> {
        Ok(self.rows_up_to(table, MAX_ROWS)?.0)
    }

    /// The first `max` rows of `table`, and whether it has more.
    pub fn rows_up_to(
        &self,
        table: &Table,
        max: usize,
    ) -> Result<(Vec<Vec<Value>>, bool), SqliteError> {
        self.rows_within(table, max, &mut self.data.len())
    }

    /// The bytes the payloads of all the tables of the file may add up to.
    pub(crate) fn payload_budget(&self) -> usize {
        self.data.len()
    }

    /// [`Self::rows_up_to`] taking the payloads out of `budget`.
    pub(crate) fn rows_within(
        &self,
        table: &Table,
        max: usize,
        budget: &mut usize,
    ) -> Result<(Vec<Vec<Value>>, bool), SqliteError> {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        // Payloads are separate bytes of the file, in one table and across tables, so together
        // they cannot be longer than it; cells that share bytes would otherwise be copied again
        // and again.
        self.walk(table.root, 0, &mut seen, &mut |rowid, payload| {
            *budget = budget
                .checked_sub(payload.len())
                .ok_or(SqliteError::Corrupt("cells overlap"))?;
            let mut row = self.record(&payload)?;
            if let Some(i) = table.rowid_column
                && let Some(v) = row.get_mut(i)
                && *v == Value::Null
            {
                *v = Value::Int(rowid);
            }
            let width = table.columns.len().max(row.len());
            row.resize(width, Value::Null);
            rows.push(row);
            Ok(rows.len() <= max)
        })?;
        let more = rows.len() > max;
        rows.truncate(max);
        Ok((rows, more))
    }

    /// Calls `visit(rowid, payload)` for each leaf cell below `page`; stops when it returns
    /// `Ok(false)`.
    fn walk(
        &self,
        page: u32,
        depth: usize,
        seen: &mut HashSet<u32>,
        visit: &mut dyn FnMut(i64, Vec<u8>) -> Result<bool, SqliteError>,
    ) -> Result<bool, SqliteError> {
        if depth > MAX_DEPTH || !seen.insert(page) {
            return Err(SqliteError::Corrupt("b-tree loop"));
        }
        let buf = self.page(page)?;
        let base = if page == 1 { 100 } else { 0 };
        let header = buf
            .get(base..base + 12)
            .ok_or(SqliteError::Corrupt("page header"))?;
        let kind = header[0];
        let cells = usize::from(u16::from_be_bytes([header[3], header[4]]));
        let pointers = base + if kind == 0x05 { 12 } else { 8 };
        let pointer = |i: usize| -> Result<usize, SqliteError> {
            let at = pointers + i * 2;
            let b = buf
                .get(at..at + 2)
                .ok_or(SqliteError::Corrupt("cell pointer"))?;
            Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
        };
        match kind {
            0x05 => {
                for i in 0..cells {
                    let at = pointer(i)?;
                    let child = buf
                        .get(at..at + 4)
                        .ok_or(SqliteError::Corrupt("interior cell"))?;
                    let child = u32::from_be_bytes([child[0], child[1], child[2], child[3]]);
                    if !self.walk(child, depth + 1, seen, visit)? {
                        return Ok(false);
                    }
                }
                let right = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
                self.walk(right, depth + 1, seen, visit)
            }
            0x0d => {
                for i in 0..cells {
                    let at = pointer(i)?;
                    let (rowid, payload) = self.leaf_cell(buf, at)?;
                    if !visit(rowid, payload)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Err(SqliteError::Unsupported("not a table b-tree")),
        }
    }

    fn leaf_cell(&self, buf: &[u8], at: usize) -> Result<(i64, Vec<u8>), SqliteError> {
        let mut pos = at;
        let total = varint(buf, &mut pos).ok_or(SqliteError::Corrupt("cell size"))?;
        let rowid = varint(buf, &mut pos).ok_or(SqliteError::Corrupt("rowid"))?;
        let total = usize::try_from(total).map_err(|_| SqliteError::Corrupt("cell size"))?;
        // Checked before following overflow pages, which may loop.
        if total > self.data.len() {
            return Err(SqliteError::Corrupt("cell size"));
        }
        let max_local = self.usable - 35;
        let local = if total <= max_local {
            total
        } else {
            let min_local = (self.usable - 12) * 32 / 255 - 23;
            let k = min_local + (total - min_local) % (self.usable - 4);
            if k <= max_local { k } else { min_local }
        };
        let mut payload = buf
            .get(pos..pos + local)
            .ok_or(SqliteError::Corrupt("cell payload"))?
            .to_vec();
        if local < total {
            let at = pos + local;
            let next = buf
                .get(at..at + 4)
                .ok_or(SqliteError::Corrupt("overflow pointer"))?;
            let mut next = u32::from_be_bytes([next[0], next[1], next[2], next[3]]);
            let mut hops = 0usize;
            while payload.len() < total {
                if next == 0 || hops > total / (self.usable - 4) + 2 {
                    return Err(SqliteError::Corrupt("overflow chain"));
                }
                let page = self.page(next)?;
                next = u32::from_be_bytes([page[0], page[1], page[2], page[3]]);
                let take = (total - payload.len()).min(self.usable - 4);
                payload.extend_from_slice(&page[4..4 + take]);
                hops += 1;
            }
        }
        // The rowid is a signed 64-bit integer stored as an unsigned varint.
        Ok((rowid.cast_signed(), payload))
    }

    fn record(&self, payload: &[u8]) -> Result<Vec<Value>, SqliteError> {
        let mut pos = 0;
        let header_len = varint(payload, &mut pos).ok_or(SqliteError::Corrupt("record header"))?;
        let header_len =
            usize::try_from(header_len).map_err(|_| SqliteError::Corrupt("record header"))?;
        let mut types = Vec::new();
        while pos < header_len {
            types.push(varint(payload, &mut pos).ok_or(SqliteError::Corrupt("serial type"))?);
        }
        let mut at = header_len;
        let mut row = Vec::with_capacity(types.len());
        for t in types {
            let size = match t {
                0 | 8 | 9 => 0,
                1 => 1,
                2 => 2,
                3 => 3,
                4 => 4,
                5 => 6,
                6 | 7 => 8,
                10 | 11 => return Err(SqliteError::Corrupt("reserved serial type")),
                n => {
                    usize::try_from((n - 12) / 2).map_err(|_| SqliteError::Corrupt("value size"))?
                }
            };
            let end = at.checked_add(size).ok_or(SqliteError::Corrupt("size"))?;
            let bytes = payload
                .get(at..end)
                .ok_or(SqliteError::Corrupt("record value"))?;
            at = end;
            row.push(match t {
                0 => Value::Null,
                1..=6 => Value::Int(be_int(bytes)),
                7 => Value::Real(f64::from_bits(be_int(bytes).cast_unsigned())),
                8 => Value::Int(0),
                9 => Value::Int(1),
                n if n % 2 == 0 => Value::Blob(bytes.to_vec()),
                _ => Value::Text(self.decode_text(bytes)),
            });
        }
        Ok(row)
    }

    fn decode_text(&self, bytes: &[u8]) -> String {
        match self.encoding {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let units = bytes.as_chunks::<2>().0.iter().map(|c| {
                    if self.encoding == Encoding::Utf16Le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                });
                char::decode_utf16(units)
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect()
            }
        }
    }
}

/// Big-endian two's-complement integer of 1 to 8 bytes.
fn be_int(bytes: &[u8]) -> i64 {
    let mut v: i64 = if bytes.first().is_some_and(|b| b & 0x80 != 0) {
        -1
    } else {
        0
    };
    for b in bytes {
        v = (v << 8) | i64::from(*b);
    }
    v
}

/// `SQLite`'s varint: 1 to 9 bytes, big-endian, 7 bits each (the ninth byte has 8).
fn varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let b = *buf.get(*pos)?;
        *pos += 1;
        if i == 8 {
            return Some((v << 8) | u64::from(b));
        }
        v = (v << 7) | u64::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Column names from a `CREATE TABLE` statement, and the `INTEGER PRIMARY KEY` column.
fn parse_columns(sql: &str) -> (Vec<String>, Option<usize>) {
    let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) else {
        return (Vec::new(), None);
    };
    let Some(body) = sql.get(open + 1..close) else {
        return (Vec::new(), None);
    };
    let mut parts = Vec::new();
    let (mut depth, mut start, mut quote) = (0usize, 0usize, None::<char>);
    for (i, c) in body.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '[') => quote = Some(']'),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);
    let mut columns = Vec::new();
    let mut rowid_column = None;
    for part in parts {
        let part = part.trim();
        let upper = part.to_ascii_uppercase();
        if ["PRIMARY", "UNIQUE", "CHECK", "FOREIGN", "CONSTRAINT"]
            .iter()
            .any(|k| upper.starts_with(k))
        {
            continue;
        }
        let name = if let Some(rest) = part.strip_prefix(['"', '`', '[', '\'']) {
            rest.split(['"', '`', ']', '\'']).next().unwrap_or_default()
        } else {
            part.split_whitespace().next().unwrap_or_default()
        };
        if name.is_empty() {
            continue;
        }
        if upper.contains("INTEGER PRIMARY KEY") {
            rowid_column = Some(columns.len());
        }
        columns.push(name.to_owned());
        if columns.len() == MAX_COLUMNS {
            break;
        }
    }
    (columns, rowid_column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints() {
        let mut p = 0;
        assert_eq!(varint(&[0x7f], &mut p), Some(127));
        p = 0;
        assert_eq!(varint(&[0x81, 0x00], &mut p), Some(128));
        p = 0;
        assert_eq!(varint(&[0x81], &mut p), None);
    }

    #[test]
    fn column_lists() {
        let (cols, rowid) = parse_columns(
            r#"CREATE TABLE "msg" (id INTEGER PRIMARY KEY, "sender id" TEXT, c DECIMAL(10,2), PRIMARY KEY (a, b))"#,
        );
        assert_eq!(cols, ["id", "sender id", "c"]);
        assert_eq!(rowid, Some(0));
    }

    /// Page 1 is only the file header; page 2 is a table leaf holding `cells` pointers to one
    /// cell, whose bytes are `cell`. Page 3 is an overflow page pointing at itself.
    fn one_cell_db(cells: u16, cell: &[u8]) -> Vec<u8> {
        let mut data = HEADER.to_vec();
        data.resize(3 * 512, 0);
        data[16..18].copy_from_slice(&512u16.to_be_bytes());
        let leaf = &mut data[512..1024];
        leaf[0] = 0x0d;
        leaf[3..5].copy_from_slice(&cells.to_be_bytes());
        for i in 0..usize::from(cells) {
            leaf[8 + 2 * i..10 + 2 * i].copy_from_slice(&300u16.to_be_bytes());
        }
        leaf[300..300 + cell.len()].copy_from_slice(cell);
        data[1024..1028].copy_from_slice(&3u32.to_be_bytes());
        data
    }

    /// Tables that share the bytes of their rows would each copy them again.
    #[test]
    fn all_tables_together_read_no_more_than_the_file_holds() {
        // A row of 200 bytes of text.
        let mut cell = vec![0x81, 0x4b, 0x01, 0x03, 0x83, 0x1d];
        cell.resize(cell.len() + 200, b'x');
        let data = one_cell_db(1, &cell);
        let db = Database::open(&data).expect("a database");
        let table = Table {
            name: "t".into(),
            columns: vec!["a".into()],
            root: 2,
            rowid_column: None,
        };
        let mut budget = db.payload_budget();
        let read = (0..100)
            .take_while(|_| db.rows_within(&table, 10, &mut budget).is_ok())
            .count();
        assert!((1..100).contains(&read), "{read}");
    }

    fn rows_of_page_2(data: &[u8]) -> Result<Vec<Vec<Value>>, SqliteError> {
        let table = Table {
            name: "t".into(),
            columns: Vec::new(),
            root: 2,
            rowid_column: None,
        };
        Database::open(data).unwrap().rows(&table)
    }

    #[test]
    fn one_cell_cannot_be_copied_without_end() {
        // 100 pointers to a 100 byte payload: more than the whole file.
        let mut cell = vec![100, 1, 1];
        cell.resize(102, 0);
        assert!(rows_of_page_2(&one_cell_db(100, &cell)).is_err());
        assert_eq!(rows_of_page_2(&one_cell_db(2, &cell)).unwrap().len(), 2);
    }

    #[test]
    fn a_looping_overflow_chain_is_not_followed_past_the_file() {
        // A 2 MiB payload in a 1.5 KiB file: 39 bytes here, the rest in page 3 again and again.
        let mut cell = vec![0x81, 0x80, 0x80, 0x00, 1, 1];
        cell.resize(5 + 39, 0);
        cell.extend_from_slice(&3u32.to_be_bytes());
        assert!(matches!(
            rows_of_page_2(&one_cell_db(1, &cell)),
            Err(SqliteError::Corrupt("cell size"))
        ));
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(
            Database::open(b"hello"),
            Err(SqliteError::NotSqlite)
        ));
        let mut data = HEADER.to_vec();
        data.resize(200, 0);
        assert!(Database::open(&data).is_err());
    }
}
