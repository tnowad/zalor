//! `BinNet`: Zalo's TLV encoding of rich-message metadata (property,
//! attachments, quote, mentions, data source/content).
//!
//! Every nested block is itself a [`TlvBox`] with independently detected byte
//! order. Sub-parsers are lenient: a nested block that fails to parse, or that
//! contains none of the known fields, is dropped rather than reported.

use crate::tlv::{Endian, TlvBox, TlvError, decode_text_smart, is_likely_utf8_printable};

/// `BinNet` TLV tag numbers.
pub mod tag {
    // Top-level message tags.
    pub const PROPERTY: u32 = 0x05;
    pub const ATTACHMENTS: u32 = 0x06;
    pub const QUOTE: u32 = 0x07;
    pub const MENTIONS: u32 = 0x08;
    pub const QUOTE_STATUS: u32 = 0x09;
    pub const DATA_SOURCE: u32 = 0x0a;
    pub const DATA_CONTENT: u32 = 0x0b;

    // Property sub-tags (inside `PROPERTY`).
    pub const PROP_SIZE: u32 = 0x1e;
    pub const PROP_SUB_TYPE: u32 = 0x1f;
    pub const PROP_TYPE: u32 = 0x20;
    pub const PROP_EXT: u32 = 0x21;
    pub const PROP_COLOR: u32 = 0x22;

    // Attachment sub-tags (inside `ATTACHMENTS`).
    pub const ATTACH_TYPE: u32 = 0x28;
    pub const ATTACH_CAT_ID: u32 = 0x29;
    pub const ATTACH_ID: u32 = 0x2a;
    pub const ATTACH_EXT_INFO: u32 = 0x2b;
    pub const ATTACH_CHILD_NUMBER: u32 = 0x2c;
    pub const ATTACH_ACTION: u32 = 0x2d;
    pub const ATTACH_PARAMS: u32 = 0x2e;
    pub const ATTACH_TITLE: u32 = 0x2f;
    pub const ATTACH_HREF: u32 = 0x30;
    pub const ATTACH_THUMB: u32 = 0x31;
    pub const ATTACH_DESCRIPTION: u32 = 0x32;
    pub const ATTACH_SIZE: u32 = 0x33;
    pub const ATTACH_EXT: u32 = 0x34;
    pub const ATTACH_SUB_TYPE: u32 = 0x35;
    pub const ATTACH_COLOR: u32 = 0x36;
    pub const ATTACH_PROPERTY: u32 = 0x37;
    pub const ATTACH_DATA_SOURCE: u32 = 0x40;
    pub const ATTACH_DATA: u32 = 0x41;
    pub const ATTACH_DATA_EXTRA: u32 = 0x42;
    pub const ATTACH_THUMB_URL: u32 = 0x43;
    pub const ATTACH_ORIGINAL_URL: u32 = 0x44;

    // Quote / reference sub-tags (inside `QUOTE`).
    pub const QUOTE_OWNER_ID: u32 = 0x50;
    pub const QUOTE_CLI_MSG_ID: u32 = 0x51;
    pub const QUOTE_GLOBAL_MSG_ID: u32 = 0x52;
    pub const QUOTE_CLI_MSG_TYPE: u32 = 0x53;
    pub const QUOTE_TS: u32 = 0x54;
    pub const QUOTE_TTL: u32 = 0x55;
    pub const QUOTE_MSG: u32 = 0x56;
    pub const QUOTE_ATTACH: u32 = 0x57;
    pub const QUOTE_STATUS_TEXT: u32 = 0x58;
    pub const QUOTE_FROM_D: u32 = 0x5a;

    // Mention sub-tags (inside each `MENTIONS` record).
    pub const MENTION_UID: u32 = 0x65;
    pub const MENTION_POS: u32 = 0x66;
    pub const MENTION_LEN: u32 = 0x67;
    pub const MENTION_TYPE: u32 = 0x68;
}

/// Attachment records shorter than this are skipped without being inspected.
const MIN_ATTACH_LEN: usize = 8;
/// At most this many attachment candidates are recorded in [`Debug`].
const MAX_ATTACH_CANDIDATES: usize = 32;
/// At most this many field names are recorded per attachment candidate.
const MAX_CANDIDATE_KEYS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BinNetError {
    #[error("empty BinNet")]
    Empty,
    #[error("malformed BinNet: {0}")]
    Tlv(#[from] TlvError),
}

/// A decoded `BinNet` message. Absent or undecodable fields are `None`/empty.
#[derive(Clone, PartialEq, Eq)]
pub struct BinNet {
    pub property: Option<Property>,
    pub attachments: Vec<Attachment>,
    pub quote: Option<Quote>,
    pub mentions: Vec<Mention>,
    pub quote_status: Option<i32>,
    pub data_source: Option<String>,
    pub data: Option<String>,
    pub debug: Debug,
}

zalo_redact::redacted_debug!(struct BinNet { quote_status });

/// Message property block (tag `0x05`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Property {
    pub size: Option<i32>,
    pub color: Option<i32>,
    pub kind: Option<i32>,
    pub sub_type: Option<i32>,
    pub ext: Option<String>,
}

zalo_redact::redacted_debug!(struct Property { size, color, kind, sub_type });

/// One attachment (tag `0x06`, repeatable).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Attachment {
    pub kind: Option<String>,
    pub cat_id: Option<i32>,
    pub id: Option<i32>,
    pub ext_info: Option<String>,
    pub child_number: Option<i32>,
    pub action: Option<String>,
    pub params: Option<String>,
    pub title: Option<String>,
    pub href: Option<String>,
    pub thumb: Option<String>,
    pub description: Option<String>,
    pub size: Option<String>,
    pub ext: Option<String>,
    pub sub_type: Option<String>,
    pub color: Option<String>,
    pub property: Option<String>,
    pub data_source: Option<String>,
    pub data: Option<String>,
    pub data_extra: Option<String>,
    pub thumb_url: Option<String>,
    pub original_url: Option<String>,
}

zalo_redact::redacted_debug!(struct Attachment { cat_id, id, child_number });

/// Quoted / referenced message (tag `0x07`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Quote {
    pub owner_id: Option<i32>,
    pub cli_msg_id: Option<i64>,
    pub global_msg_id: Option<i64>,
    pub cli_msg_type: Option<i32>,
    pub ts: Option<i64>,
    pub ttl: Option<i64>,
    pub msg: Option<String>,
    pub attach: Option<String>,
    pub quote_status: Option<String>,
    pub from_d: Option<String>,
}

zalo_redact::redacted_debug!(struct Quote { owner_id, cli_msg_id, global_msg_id, cli_msg_type, ts, ttl });

/// One mention (tag `0x08`, repeatable).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mention {
    pub uid: Option<i32>,
    pub pos: Option<i32>,
    pub len: Option<i32>,
    pub kind: Option<i32>,
}

/// Parser diagnostics, mirroring the `debug` object of the original addon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Debug {
    pub input_len: usize,
    pub endian: Endian,
    /// Distinct top-level tags, ascending.
    pub top_keys: Vec<u32>,
    /// First `MAX_ATTACH_CANDIDATES` (32) attachment records of at least 8 bytes.
    pub attach_candidates: Vec<AttachCandidate>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AttachCandidate {
    pub len: usize,
    /// Whether the record decoded into an [`Attachment`].
    pub accepted: bool,
    /// Up to 16 decoded field names (original JS names), in tag order.
    pub keys: Vec<&'static str>,
}

zalo_redact::redacted_debug!(struct AttachCandidate { len, accepted });

/// Parses a `BinNet` buffer.
///
/// Fails only when `buf` is empty or its top level is not valid TLV.
pub fn parse_bin_net(buf: &[u8]) -> Result<BinNet, BinNetError> {
    if buf.is_empty() {
        return Err(BinNetError::Empty);
    }
    let tlv = TlvBox::parse(buf)?;

    let mut msg = BinNet {
        property: None,
        attachments: Vec::new(),
        quote: None,
        mentions: Vec::new(),
        quote_status: None,
        data_source: None,
        data: None,
        debug: Debug {
            input_len: buf.len(),
            endian: tlv.endian(),
            top_keys: tlv.keys().collect(),
            attach_candidates: Vec::new(),
        },
    };

    if let Some(v) = tlv.bytes(tag::PROPERTY) {
        msg.property = parse_property(v);
    }
    for &v in tlv.all(tag::ATTACHMENTS) {
        if v.len() < MIN_ATTACH_LEN {
            continue;
        }
        let att = parse_attachment(v);
        if msg.debug.attach_candidates.len() < MAX_ATTACH_CANDIDATES {
            msg.debug.attach_candidates.push(AttachCandidate {
                len: v.len(),
                accepted: att.is_some(),
                keys: att
                    .as_ref()
                    .map(Attachment::field_names)
                    .unwrap_or_default(),
            });
        }
        msg.attachments.extend(att);
    }
    if let Some(v) = tlv.bytes(tag::QUOTE) {
        msg.quote = parse_quote(v);
    }
    msg.mentions = tlv
        .all(tag::MENTIONS)
        .iter()
        .filter_map(|v| parse_mention(v))
        .collect();
    msg.quote_status = tlv.int(tag::QUOTE_STATUS);
    msg.data_source = tlv.bytes(tag::DATA_SOURCE).and_then(utf8_only);
    msg.data = tlv.bytes(tag::DATA_CONTENT).and_then(utf8_only);

    Ok(msg)
}

/// Top-level data fields skip the UTF-16 fallback.
fn utf8_only(v: &[u8]) -> Option<String> {
    is_likely_utf8_printable(v).then(|| String::from_utf8_lossy(v).into_owned())
}

/// Parses a property block. `None` if it is not TLV or has no known field.
pub fn parse_property(buf: &[u8]) -> Option<Property> {
    let t = TlvBox::parse(buf).ok()?;
    let p = Property {
        size: t.int(tag::PROP_SIZE),
        color: t.int(tag::PROP_COLOR),
        kind: t.int(tag::PROP_TYPE),
        sub_type: t.int(tag::PROP_SUB_TYPE),
        ext: t.bytes(tag::PROP_EXT).and_then(decode_text_smart),
    };
    (p != Property::default()).then_some(p)
}

/// Parses one attachment record. `None` if it is not TLV or has no known field.
pub fn parse_attachment(buf: &[u8]) -> Option<Attachment> {
    let t = TlvBox::parse(buf).ok()?;
    let text = |k| t.bytes(k).and_then(decode_text_smart);
    let a = Attachment {
        kind: text(tag::ATTACH_TYPE),
        cat_id: t.int(tag::ATTACH_CAT_ID),
        id: t.int(tag::ATTACH_ID),
        ext_info: text(tag::ATTACH_EXT_INFO),
        child_number: t.int(tag::ATTACH_CHILD_NUMBER),
        action: text(tag::ATTACH_ACTION),
        params: text(tag::ATTACH_PARAMS),
        title: text(tag::ATTACH_TITLE),
        href: text(tag::ATTACH_HREF),
        thumb: text(tag::ATTACH_THUMB),
        description: text(tag::ATTACH_DESCRIPTION),
        size: text(tag::ATTACH_SIZE),
        ext: text(tag::ATTACH_EXT),
        sub_type: text(tag::ATTACH_SUB_TYPE),
        color: text(tag::ATTACH_COLOR),
        property: text(tag::ATTACH_PROPERTY),
        data_source: text(tag::ATTACH_DATA_SOURCE),
        data: text(tag::ATTACH_DATA),
        data_extra: text(tag::ATTACH_DATA_EXTRA),
        thumb_url: text(tag::ATTACH_THUMB_URL),
        original_url: text(tag::ATTACH_ORIGINAL_URL),
    };
    (a != Attachment::default()).then_some(a)
}

impl Attachment {
    /// Names (as used by the original JS object) of the populated fields, in
    /// tag order, capped at 16.
    pub fn field_names(&self) -> Vec<&'static str> {
        let present = [
            ("type", self.kind.is_some()),
            ("catId", self.cat_id.is_some()),
            ("id", self.id.is_some()),
            ("extInfo", self.ext_info.is_some()),
            ("childNumber", self.child_number.is_some()),
            ("action", self.action.is_some()),
            ("params", self.params.is_some()),
            ("title", self.title.is_some()),
            ("href", self.href.is_some()),
            ("thumb", self.thumb.is_some()),
            ("description", self.description.is_some()),
            ("size", self.size.is_some()),
            ("ext", self.ext.is_some()),
            ("subType", self.sub_type.is_some()),
            ("color", self.color.is_some()),
            ("property", self.property.is_some()),
            ("dataSource", self.data_source.is_some()),
            ("data", self.data.is_some()),
            ("dataExtra", self.data_extra.is_some()),
            ("thumbUrl", self.thumb_url.is_some()),
            ("originalUrl", self.original_url.is_some()),
        ];
        present
            .into_iter()
            .filter_map(|(name, set)| set.then_some(name))
            .take(MAX_CANDIDATE_KEYS)
            .collect()
    }
}

/// Parses a quote/reference block. `None` if it is not TLV or has no known field.
pub fn parse_quote(buf: &[u8]) -> Option<Quote> {
    let t = TlvBox::parse(buf).ok()?;
    let text = |k| t.bytes(k).and_then(decode_text_smart);
    let q = Quote {
        owner_id: t.int(tag::QUOTE_OWNER_ID),
        cli_msg_id: t.int64(tag::QUOTE_CLI_MSG_ID),
        global_msg_id: t.int64(tag::QUOTE_GLOBAL_MSG_ID),
        cli_msg_type: t.int(tag::QUOTE_CLI_MSG_TYPE),
        ts: t.int64(tag::QUOTE_TS),
        ttl: t.int64(tag::QUOTE_TTL),
        msg: text(tag::QUOTE_MSG),
        attach: text(tag::QUOTE_ATTACH),
        quote_status: text(tag::QUOTE_STATUS_TEXT),
        from_d: text(tag::QUOTE_FROM_D),
    };
    (q != Quote::default()).then_some(q)
}

/// Parses one mention record. `None` if it is not TLV or has no known field.
pub fn parse_mention(buf: &[u8]) -> Option<Mention> {
    let t = TlvBox::parse(buf).ok()?;
    let m = Mention {
        uid: t.int(tag::MENTION_UID),
        pos: t.int(tag::MENTION_POS),
        len: t.int(tag::MENTION_LEN),
        kind: t.int(tag::MENTION_TYPE),
    };
    (m != Mention::default()).then_some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(tag: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = tag.to_le_bytes().to_vec();
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn rec_be(tag: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = tag.to_be_bytes().to_vec();
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn i32_rec(tag: u32, v: i32) -> Vec<u8> {
        rec(tag, &v.to_le_bytes())
    }

    fn i64_rec(tag: u32, v: i64) -> Vec<u8> {
        rec(tag, &v.to_le_bytes())
    }

    fn str_rec(tag: u32, s: &str) -> Vec<u8> {
        rec(tag, s.as_bytes())
    }

    /// The realistic payload from zalo-for-linux `tests/db-cross-v4-addon.test.js`.
    fn sample() -> Vec<u8> {
        let prop = [
            i32_rec(tag::PROP_SIZE, 5000),
            i32_rec(tag::PROP_COLOR, 1),
            i32_rec(tag::PROP_TYPE, 2),
            i32_rec(tag::PROP_SUB_TYPE, 3),
            str_rec(tag::PROP_EXT, "png"),
        ]
        .concat();
        let attach = [
            str_rec(tag::ATTACH_TYPE, "photo"),
            str_rec(tag::ATTACH_TITLE, "Cute Dog"),
            str_rec(tag::ATTACH_HREF, "https://zalo.me/photos/dog.png"),
            str_rec(tag::ATTACH_THUMB, "https://zalo.me/thumb/dog.png"),
            str_rec(tag::ATTACH_SIZE, "102400"),
            i32_rec(tag::ATTACH_CAT_ID, 10),
            i32_rec(tag::ATTACH_ID, 99),
        ]
        .concat();
        let quote = [
            i32_rec(tag::QUOTE_OWNER_ID, 42),
            i64_rec(tag::QUOTE_CLI_MSG_ID, 1001),
            i64_rec(tag::QUOTE_GLOBAL_MSG_ID, 2002),
            str_rec(tag::QUOTE_MSG, "This is quoted text"),
            str_rec(tag::QUOTE_STATUS_TEXT, "normal"),
        ]
        .concat();
        let mention = [
            i32_rec(tag::MENTION_UID, 8888),
            i32_rec(tag::MENTION_POS, 0),
            i32_rec(tag::MENTION_LEN, 5),
            i32_rec(tag::MENTION_TYPE, 1),
        ]
        .concat();
        [
            rec(tag::PROPERTY, &prop),
            rec(tag::ATTACHMENTS, &attach),
            rec(tag::QUOTE, &quote),
            rec(tag::MENTIONS, &mention),
            i32_rec(tag::QUOTE_STATUS, 1),
            str_rec(tag::DATA_SOURCE, "sync-provider-linux"),
            str_rec(tag::DATA_CONTENT, "Hello from real TLV test"),
        ]
        .concat()
    }

    #[test]
    fn js_suite_realistic_payload() {
        let buf = sample();
        let m = parse_bin_net(&buf).unwrap();

        assert_eq!(m.debug.endian, Endian::Little);
        assert_eq!(m.debug.input_len, buf.len());
        assert_eq!(m.debug.top_keys, [5, 6, 7, 8, 9, 10, 11]);
        assert_eq!(m.data_source.as_deref(), Some("sync-provider-linux"));
        assert_eq!(m.data.as_deref(), Some("Hello from real TLV test"));
        assert_eq!(m.quote_status, Some(1));

        assert_eq!(
            m.property,
            Some(Property {
                size: Some(5000),
                color: Some(1),
                kind: Some(2),
                sub_type: Some(3),
                ext: Some("png".into()),
            })
        );

        assert_eq!(
            m.attachments,
            [Attachment {
                kind: Some("photo".into()),
                cat_id: Some(10),
                id: Some(99),
                title: Some("Cute Dog".into()),
                href: Some("https://zalo.me/photos/dog.png".into()),
                thumb: Some("https://zalo.me/thumb/dog.png".into()),
                size: Some("102400".into()),
                ..Attachment::default()
            }]
        );
        let [cand] = m.debug.attach_candidates.as_slice() else {
            panic!("one candidate")
        };
        assert!(cand.accepted);
        assert_eq!(
            cand.keys,
            ["type", "catId", "id", "title", "href", "thumb", "size"]
        );

        assert_eq!(
            m.quote,
            Some(Quote {
                owner_id: Some(42),
                cli_msg_id: Some(1001),
                global_msg_id: Some(2002),
                msg: Some("This is quoted text".into()),
                quote_status: Some("normal".into()),
                ..Quote::default()
            })
        );
        assert_eq!(
            m.mentions,
            [Mention {
                uid: Some(8888),
                pos: Some(0),
                len: Some(5),
                kind: Some(1)
            }]
        );
    }

    #[test]
    fn js_suite_edge_cases() {
        assert_eq!(parse_bin_net(&[]), Err(BinNetError::Empty));
        assert_eq!(
            parse_bin_net(&[0x01, 0x00, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00]),
            Err(BinNetError::Tlv(TlvError::LengthOutOfBounds))
        );
    }

    #[test]
    fn js_suite_view_into_larger_buffer() {
        let payload = rec(tag::PROPERTY, &i32_rec(tag::PROP_SIZE, 5000));
        let mut pool = vec![0xee; payload.len() + 64];
        pool[16..16 + payload.len()].copy_from_slice(&payload);
        let m = parse_bin_net(&pool[16..16 + payload.len()]).unwrap();
        assert_eq!(m.debug.input_len, payload.len());
        assert_eq!(m.property.unwrap().size, Some(5000));
    }

    #[test]
    fn property_only() {
        let buf = rec(tag::PROPERTY, &str_rec(tag::PROP_EXT, "jpg"));
        let m = parse_bin_net(&buf).unwrap();
        assert_eq!(
            m.property,
            Some(Property {
                ext: Some("jpg".into()),
                ..Property::default()
            })
        );
        assert!(m.attachments.is_empty() && m.mentions.is_empty() && m.quote.is_none());
    }

    #[test]
    fn property_without_known_fields_is_dropped() {
        let buf = rec(tag::PROPERTY, &i32_rec(0x7f, 1));
        assert_eq!(parse_bin_net(&buf).unwrap().property, None);
    }

    #[test]
    fn attachment_all_fields() {
        let text_tags = [
            (tag::ATTACH_TYPE, "link"),
            (tag::ATTACH_EXT_INFO, "{\"a\":1}"),
            (tag::ATTACH_ACTION, "open"),
            (tag::ATTACH_PARAMS, "p=1"),
            (tag::ATTACH_TITLE, "t"),
            (tag::ATTACH_HREF, "https://x"),
            (tag::ATTACH_THUMB, "th"),
            (tag::ATTACH_DESCRIPTION, "desc"),
            (tag::ATTACH_SIZE, "12"),
            (tag::ATTACH_EXT, "pdf"),
            (tag::ATTACH_SUB_TYPE, "st"),
            (tag::ATTACH_COLOR, "#fff"),
            (tag::ATTACH_PROPERTY, "prop"),
            (tag::ATTACH_DATA_SOURCE, "ds"),
            (tag::ATTACH_DATA, "d"),
            (tag::ATTACH_DATA_EXTRA, "dx"),
            (tag::ATTACH_THUMB_URL, "https://t"),
            (tag::ATTACH_ORIGINAL_URL, "https://o"),
        ];
        let mut att: Vec<u8> = text_tags.iter().flat_map(|&(t, s)| str_rec(t, s)).collect();
        att.extend(i32_rec(tag::ATTACH_CAT_ID, 1));
        att.extend(i32_rec(tag::ATTACH_ID, 2));
        att.extend(i32_rec(tag::ATTACH_CHILD_NUMBER, 3));

        let m = parse_bin_net(&rec(tag::ATTACHMENTS, &att)).unwrap();
        let a = &m.attachments[0];
        assert_eq!(a.kind.as_deref(), Some("link"));
        assert_eq!(a.ext_info.as_deref(), Some("{\"a\":1}"));
        assert_eq!(a.description.as_deref(), Some("desc"));
        assert_eq!(a.data_extra.as_deref(), Some("dx"));
        assert_eq!(a.original_url.as_deref(), Some("https://o"));
        assert_eq!(
            (a.cat_id, a.id, a.child_number),
            (Some(1), Some(2), Some(3))
        );
        // 21 fields present, debug keys capped at 16 in tag order.
        let keys = &m.debug.attach_candidates[0].keys;
        assert_eq!(keys.len(), 16);
        assert_eq!(keys[..3], ["type", "catId", "id"]);
        assert_eq!(keys[15], "property");
    }

    #[test]
    fn multiple_attachments_and_candidates() {
        let good = str_rec(tag::ATTACH_TITLE, "one");
        let unknown = i32_rec(0x7e, 0); // valid TLV, no known field
        let short = vec![1, 2, 3]; // < 8 bytes, not even a candidate
        let buf = [
            rec(tag::ATTACHMENTS, &good),
            rec(tag::ATTACHMENTS, &unknown),
            rec(tag::ATTACHMENTS, &short),
            rec(tag::ATTACHMENTS, &str_rec(tag::ATTACH_TITLE, "two")),
        ]
        .concat();
        let m = parse_bin_net(&buf).unwrap();
        let titles: Vec<_> = m
            .attachments
            .iter()
            .map(|a| a.title.as_deref().unwrap())
            .collect();
        assert_eq!(titles, ["one", "two"]);
        let accepted: Vec<_> = m
            .debug
            .attach_candidates
            .iter()
            .map(|c| c.accepted)
            .collect();
        assert_eq!(accepted, [true, false, true]);
        assert!(m.debug.attach_candidates[1].keys.is_empty());
    }

    #[test]
    fn attachment_candidates_capped() {
        let one = rec(tag::ATTACHMENTS, &str_rec(tag::ATTACH_TITLE, "x"));
        let buf = one.repeat(40);
        let m = parse_bin_net(&buf).unwrap();
        assert_eq!(m.attachments.len(), 40);
        assert_eq!(m.debug.attach_candidates.len(), 32);
    }

    #[test]
    fn quote_all_fields() {
        let q = [
            i32_rec(tag::QUOTE_OWNER_ID, -1),
            i64_rec(tag::QUOTE_CLI_MSG_ID, 1_700_000_000_123),
            i64_rec(tag::QUOTE_GLOBAL_MSG_ID, i64::MAX),
            i32_rec(tag::QUOTE_CLI_MSG_TYPE, 7),
            i32_rec(tag::QUOTE_TS, -5), // 4-byte value, sign-extended
            i64_rec(tag::QUOTE_TTL, 0),
            str_rec(tag::QUOTE_MSG, "trích dẫn"),
            str_rec(tag::QUOTE_ATTACH, "{}"),
            str_rec(tag::QUOTE_STATUS_TEXT, "ok"),
            str_rec(tag::QUOTE_FROM_D, "dev"),
        ]
        .concat();
        let m = parse_bin_net(&rec(tag::QUOTE, &q)).unwrap();
        assert_eq!(
            m.quote,
            Some(Quote {
                owner_id: Some(-1),
                cli_msg_id: Some(1_700_000_000_123),
                global_msg_id: Some(i64::MAX),
                cli_msg_type: Some(7),
                ts: Some(-5),
                ttl: Some(0),
                msg: Some("trích dẫn".into()),
                attach: Some("{}".into()),
                quote_status: Some("ok".into()),
                from_d: Some("dev".into()),
            })
        );
    }

    #[test]
    fn utf16_text_in_nested_field() {
        let utf16: Vec<u8> = "quoted".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let m = parse_bin_net(&rec(tag::QUOTE, &rec(tag::QUOTE_MSG, &utf16))).unwrap();
        assert_eq!(m.quote.unwrap().msg.as_deref(), Some("quoted"));
    }

    #[test]
    fn top_level_data_has_no_utf16_fallback() {
        let utf16: Vec<u8> = "data".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let m = parse_bin_net(&rec(tag::DATA_CONTENT, &utf16)).unwrap();
        assert_eq!(m.data, None);
        // Empty payload counts as (empty) UTF-8 text.
        let m = parse_bin_net(&rec(tag::DATA_SOURCE, b"")).unwrap();
        assert_eq!(m.data_source.as_deref(), Some(""));
    }

    #[test]
    fn several_mentions() {
        let buf = [
            rec(tag::MENTIONS, &i32_rec(tag::MENTION_UID, 1)),
            rec(tag::MENTIONS, &[0xff; 3]), // garbage, dropped
            rec(
                tag::MENTIONS,
                &[i32_rec(tag::MENTION_UID, 2), i32_rec(tag::MENTION_POS, 6)].concat(),
            ),
        ]
        .concat();
        let m = parse_bin_net(&buf).unwrap();
        assert_eq!(
            m.mentions,
            [
                Mention {
                    uid: Some(1),
                    ..Mention::default()
                },
                Mention {
                    uid: Some(2),
                    pos: Some(6),
                    ..Mention::default()
                },
            ]
        );
    }

    #[test]
    fn big_endian_message() {
        let mention = [
            rec_be(tag::MENTION_UID, &77i32.to_be_bytes()),
            rec_be(tag::MENTION_LEN, &3i32.to_be_bytes()),
        ]
        .concat();
        let buf = [
            rec_be(tag::MENTIONS, &mention),
            rec_be(tag::QUOTE_STATUS, &2i32.to_be_bytes()),
            rec_be(tag::DATA_CONTENT, b"be text"),
        ]
        .concat();
        let m = parse_bin_net(&buf).unwrap();
        assert_eq!(m.debug.endian, Endian::Big);
        assert_eq!(m.quote_status, Some(2));
        assert_eq!(m.data.as_deref(), Some("be text"));
        assert_eq!(
            m.mentions,
            [Mention {
                uid: Some(77),
                len: Some(3),
                ..Mention::default()
            }]
        );
    }

    #[test]
    fn malformed_nested_blocks_are_ignored() {
        let buf = [
            rec(
                tag::PROPERTY,
                &[0xde, 0xad, 0xbe, 0xef, 0xff, 0xff, 0xff, 0x7f, 1],
            ),
            rec(tag::QUOTE, b""),
            i32_rec(tag::DATA_CONTENT, 0),   // contains NUL -> not text
            rec(tag::QUOTE_STATUS, &[1, 2]), // too short for an int
        ]
        .concat();
        let m = parse_bin_net(&buf).unwrap();
        assert_eq!(m.property, None);
        assert_eq!(m.quote, None);
        assert_eq!(m.data, None);
        assert_eq!(m.quote_status, None);
    }

    #[test]
    fn every_truncation_is_handled() {
        let buf = sample();
        for n in 0..=buf.len() {
            let _ = parse_bin_net(&buf[..n]);
        }
        // Cutting into the last record's payload makes the top level invalid.
        assert!(parse_bin_net(&buf[..buf.len() - 1]).is_err());
    }

    #[test]
    fn garbage_does_not_panic() {
        // Deterministic xorshift so the test needs no extra dependency.
        let mut s: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s.to_le_bytes()[0]
        };
        for len in 0..512 {
            let buf: Vec<u8> = (0..len).map(|_| next()).collect();
            let _ = parse_bin_net(&buf);
        }
        // Mutate the valid sample byte by byte.
        let base = sample();
        for i in 0..base.len() {
            for x in [0x00, 0x7f, 0x80, 0xff] {
                let mut b = base.clone();
                b[i] = x;
                let _ = parse_bin_net(&b);
            }
        }
        // Lengths near u32::MAX.
        let _ = parse_bin_net(&[5, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0]);
        let _ = parse_bin_net(&[0, 0, 0, 5, 0xff, 0xff, 0xff, 0xf8, 0]);
    }
}
