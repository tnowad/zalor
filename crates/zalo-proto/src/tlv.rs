//! Flat TLV container used by `BinNet`.
//!
//! A buffer is a sequence of records `u32 tag | u32 len | len bytes`. The
//! byte order is not signalled on the wire: both orders are tried and the one
//! whose tag set looks most like a `BinNet` message wins (see
//! [`TlvBox::shape_score`]). Tags may repeat; every occurrence is kept.

use std::collections::BTreeMap;

/// Size of tag (4 bytes) + length (4 bytes) in a TLV record header.
pub const TLV_RECORD_HEADER_SIZE: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TlvError {
    #[error("empty buffer")]
    Empty,
    #[error("TLV length out of bounds")]
    LengthOutOfBounds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u32(self, b: [u8; 4]) -> u32 {
        match self {
            Self::Little => u32::from_le_bytes(b),
            Self::Big => u32::from_be_bytes(b),
        }
    }

    fn i32(self, b: [u8; 4]) -> i32 {
        match self {
            Self::Little => i32::from_le_bytes(b),
            Self::Big => i32::from_be_bytes(b),
        }
    }

    fn i64(self, b: [u8; 8]) -> i64 {
        match self {
            Self::Little => i64::from_le_bytes(b),
            Self::Big => i64::from_be_bytes(b),
        }
    }
}

/// Parsed TLV records, borrowing payloads from the input buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlvBox<'a> {
    values: BTreeMap<u32, Vec<&'a [u8]>>,
    endian: Endian,
}

impl<'a> TlvBox<'a> {
    /// Parses `buf`, auto-detecting the byte order.
    ///
    /// Big-endian is chosen only if it parses and scores strictly higher than
    /// little-endian. If both fail, the little-endian error is returned.
    pub fn parse(buf: &'a [u8]) -> Result<Self, TlvError> {
        let le = Self::parse_with_endian(buf, Endian::Little);
        let be = Self::parse_with_endian(buf, Endian::Big);
        match (le, be) {
            (Err(e), Err(_)) => Err(e),
            (Ok(le), Err(_)) => Ok(le),
            (Err(_), Ok(be)) => Ok(be),
            (Ok(le), Ok(be)) => Ok(if be.shape_score() > le.shape_score() {
                be
            } else {
                le
            }),
        }
    }

    /// Parses `buf` with a fixed byte order.
    ///
    /// Records are read while at least a full header remains; fewer than
    /// [`TLV_RECORD_HEADER_SIZE`] trailing bytes are silently ignored.
    pub fn parse_with_endian(buf: &'a [u8], endian: Endian) -> Result<Self, TlvError> {
        if buf.is_empty() {
            return Err(TlvError::Empty);
        }
        let mut values: BTreeMap<u32, Vec<&'a [u8]>> = BTreeMap::new();
        let mut rest = buf;
        while let Some((hdr, tail)) = rest.split_first_chunk::<TLV_RECORD_HEADER_SIZE>() {
            let [t0, t1, t2, t3, l0, l1, l2, l3] = *hdr;
            let tag = endian.u32([t0, t1, t2, t3]);
            let len = endian.u32([l0, l1, l2, l3]);
            let len = usize::try_from(len).map_err(|_| TlvError::LengthOutOfBounds)?;
            if tail.len() < len {
                return Err(TlvError::LengthOutOfBounds);
            }
            let (value, tail) = tail.split_at(len);
            values.entry(tag).or_default().push(value);
            rest = tail;
        }
        Ok(Self { values, endian })
    }

    /// Heuristic: how much the tag set resembles a `BinNet` message.
    pub fn shape_score(&self) -> i32 {
        const EXPECTED_TOP: &[u32] = &[0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b];
        const EXPECTED_ATTACH: &[u32] = &[
            0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35,
            0x36, 0x37, 0x40, 0x41, 0x42, 0x43, 0x44,
        ];
        let mut score = 0i32;
        for k in EXPECTED_TOP {
            if self.values.contains_key(k) {
                score += 6;
            }
        }
        for k in EXPECTED_ATTACH {
            if self.values.contains_key(k) {
                score += 4;
            }
        }
        for &k in self.values.keys() {
            if k <= 0x80 {
                score += 1;
            }
            if k > 0x10000 {
                score -= 3;
            }
        }
        score
    }

    /// Byte order the buffer was parsed with.
    pub fn endian(&self) -> Endian {
        self.endian
    }

    /// Distinct tags, ascending.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.values.keys().copied()
    }

    /// Every payload recorded for `tag`, in wire order.
    pub fn all(&self, tag: u32) -> &[&'a [u8]] {
        self.values.get(&tag).map_or(&[], Vec::as_slice)
    }

    /// First payload recorded for `tag`.
    pub fn bytes(&self, tag: u32) -> Option<&'a [u8]> {
        self.all(tag).first().copied()
    }

    /// First 4 bytes of the first payload as a signed 32-bit integer.
    pub fn int(&self, tag: u32) -> Option<i32> {
        let b = self.bytes(tag)?.first_chunk::<4>()?;
        Some(self.endian.i32(*b))
    }

    /// First payload as `i64` (8+ bytes) or sign-extended `i32` (4..8 bytes).
    pub fn int64(&self, tag: u32) -> Option<i64> {
        let v = self.bytes(tag)?;
        if let Some(b) = v.first_chunk::<8>() {
            Some(self.endian.i64(*b))
        } else {
            v.first_chunk::<4>().map(|b| i64::from(self.endian.i32(*b)))
        }
    }
}

/// True if `v` looks like printable UTF-8 text: no NUL, no stray control
/// bytes, no malformed lead bytes, and at least 95% of bytes counted as good.
/// An empty slice counts as text. A truncated multi-byte sequence at the end
/// rejects the whole slice.
pub fn is_likely_utf8_printable(v: &[u8]) -> bool {
    if v.is_empty() {
        return true;
    }
    let cont = |b: u8| b & 0xC0 == 0x80;
    let mut good = 0usize;
    let mut bad = 0usize;
    let mut i = 0usize;
    while i < v.len() {
        let b = v[i];
        let seq = match b {
            0 => return false,
            9 | 10 | 13 | 0x20..=0x7E => 1,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        if seq == 0 {
            bad += 1;
            i += 1;
            continue;
        }
        if i + seq > v.len() {
            return false;
        }
        if v[i + 1..i + seq].iter().all(|&c| cont(c)) {
            good += seq;
            i += seq;
        } else {
            bad += 1;
            i += 1;
        }
    }
    bad == 0 && good * 20 >= v.len() * 19
}

/// Decodes `v` as UTF-16LE text, keeping only ASCII printable/whitespace
/// units whose high byte is zero. Requires an even length of at least 4, a
/// non-empty result, and at least 60% of units with a zero high byte.
pub fn try_decode_utf16_le_printable(v: &[u8]) -> Option<String> {
    if v.len() < 4 || !v.len().is_multiple_of(2) {
        return None;
    }
    let units = v.len() / 2;
    let mut zero_hi = 0usize;
    let mut out = String::with_capacity(units);
    for &[lo, hi] in v.as_chunks::<2>().0 {
        if hi == 0 {
            zero_hi += 1;
            if (0x20..=0x7e).contains(&lo) || matches!(lo, 9 | 10 | 13) {
                out.push(char::from(lo));
            }
        }
    }
    if out.is_empty() || zero_hi * 100 < units * 60 {
        None
    } else {
        Some(out)
    }
}

/// UTF-8 (lossy) if [`is_likely_utf8_printable`], else UTF-16LE fallback.
pub fn decode_text_smart(v: &[u8]) -> Option<String> {
    if is_likely_utf8_printable(v) {
        Some(String::from_utf8_lossy(v).into_owned())
    } else {
        try_decode_utf16_le_printable(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tlv_parse_le() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&5u32.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&1234i32.to_le_bytes());

        let tlv = TlvBox::parse(&buf).unwrap();
        assert_eq!(tlv.int(5), Some(1234));
        assert_eq!(tlv.endian(), Endian::Little);
    }

    #[test]
    fn test_is_likely_utf8() {
        assert!(is_likely_utf8_printable(b"Hello world!"));
        assert!(!is_likely_utf8_printable(&[0, 1, 2, 3]));
    }

    #[test]
    fn utf8_heuristic_edges() {
        assert!(is_likely_utf8_printable(b""));
        assert!(is_likely_utf8_printable("Xin chào Việt Nam 🇻🇳".as_bytes()));
        assert!(is_likely_utf8_printable(b"a\tb\r\nc"));
        // Stray control byte.
        assert!(!is_likely_utf8_printable(b"ab\x01cd"));
        // Truncated 2-byte sequence at the end.
        assert!(!is_likely_utf8_printable(b"abc\xC3"));
        // Lead byte followed by a non-continuation byte.
        assert!(!is_likely_utf8_printable(b"\xC3abc"));
        // 0xFF is never a valid lead.
        assert!(!is_likely_utf8_printable(b"abc\xFF"));
    }

    #[test]
    fn utf16_fallback() {
        let utf16: Vec<u8> = "hi there"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(!is_likely_utf8_printable(&utf16));
        assert_eq!(decode_text_smart(&utf16).as_deref(), Some("hi there"));
        // Odd length / too short.
        assert_eq!(try_decode_utf16_le_printable(b"a\0b"), None);
        assert_eq!(try_decode_utf16_le_printable(b"a\0"), None);
        // Mostly non-zero high bytes.
        assert_eq!(
            try_decode_utf16_le_printable(&[0x41, 0x01, 0x42, 0x02, 0x43, 0]),
            None
        );
        // Non-ASCII units are dropped.
        let mixed: Vec<u8> = "aé b".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(
            try_decode_utf16_le_printable(&mixed).as_deref(),
            Some("a b")
        );
    }

    #[test]
    fn int_accessors() {
        let mut buf = Vec::new();
        for (tag, payload) in [
            (1u32, (-2i32).to_le_bytes().to_vec()),
            (2, (-3i64).to_le_bytes().to_vec()),
            (3, vec![1, 2]),
        ] {
            buf.extend_from_slice(&tag.to_le_bytes());
            buf.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
            buf.extend_from_slice(&payload);
        }
        let tlv = TlvBox::parse(&buf).unwrap();
        assert_eq!(tlv.int(1), Some(-2));
        assert_eq!(tlv.int64(1), Some(-2));
        assert_eq!(tlv.int64(2), Some(-3));
        assert_eq!(tlv.int(3), None);
        assert_eq!(tlv.int64(3), None);
        assert_eq!(tlv.int(99), None);
        assert_eq!(tlv.keys().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn repeated_tags_and_trailing_bytes() {
        let mut buf = Vec::new();
        for v in [b"aa", b"bb"] {
            buf.extend_from_slice(&7u32.to_le_bytes());
            buf.extend_from_slice(&2u32.to_le_bytes());
            buf.extend_from_slice(v);
        }
        buf.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7]); // < header, ignored
        let tlv = TlvBox::parse(&buf).unwrap();
        assert_eq!(tlv.all(7), [b"aa".as_slice(), b"bb".as_slice()]);
        assert_eq!(tlv.bytes(7), Some(b"aa".as_slice()));
    }

    #[test]
    fn errors() {
        assert_eq!(TlvBox::parse(&[]), Err(TlvError::Empty));
        assert_eq!(
            TlvBox::parse(&[0x01, 0, 0, 0, 0xff, 0xff, 0, 0]),
            Err(TlvError::LengthOutOfBounds)
        );
        // Shorter than a header: parses to an empty box.
        assert_eq!(TlvBox::parse(&[1, 2, 3]).unwrap().keys().len(), 0);
    }

    #[test]
    fn big_endian_detected() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0bu32.to_be_bytes());
        buf.extend_from_slice(&2u32.to_be_bytes());
        buf.extend_from_slice(b"hi");
        let tlv = TlvBox::parse(&buf).unwrap();
        assert_eq!(tlv.endian(), Endian::Big);
        assert_eq!(tlv.bytes(0x0b), Some(b"hi".as_slice()));
    }
}
