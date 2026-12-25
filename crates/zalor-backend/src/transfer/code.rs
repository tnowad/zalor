//! The code the sending side shows: where it listens and the one-time secret, as text a QR code
//! holds and a person can type.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

use sha2::{Digest as _, Sha256};

/// Crockford's base32: no I, L, O or U to mistake.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const PREFIX: &str = "ZALORMOVE:";
pub(super) const SECRET: usize = 8;
/// Address, port and secret.
const BYTES: usize = 4 + 2 + SECRET;
/// Their characters, without the one that checks them.
const CHARS: usize = (BYTES * 8).div_ceil(5);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Code {
    pub address: SocketAddr,
    pub secret: [u8; SECRET],
}

fn check(chars: &[u8]) -> u8 {
    ALPHABET[usize::from(Sha256::digest(chars)[0] % 32)]
}

impl Code {
    /// `XXXX-XXXX-…`, six groups of four. `None` for an address that is not IPv4.
    pub(super) fn text(&self) -> Option<String> {
        let SocketAddr::V4(address) = self.address else {
            return None;
        };
        let mut bytes = address.ip().octets().to_vec();
        bytes.extend_from_slice(&address.port().to_be_bytes());
        bytes.extend_from_slice(&self.secret);
        let (mut chars, mut buffer, mut bits) = (Vec::new(), 0u32, 0);
        for byte in bytes {
            buffer = (buffer << 8 | u32::from(byte)) & 0xFFF;
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                chars.push(ALPHABET[(buffer >> bits) as usize % 32]);
            }
        }
        chars.push(ALPHABET[(buffer << (5 - bits)) as usize % 32]);
        chars.push(check(&chars));
        let groups: Vec<_> = chars.chunks(4).map(String::from_utf8_lossy).collect();
        Some(groups.join("-"))
    }

    /// What the QR code holds.
    pub(super) fn qr_text(&self) -> Option<String> {
        Some(format!("{PREFIX}{}", self.text()?))
    }
}

/// Reads a scanned or typed code; small letters, spaces and look-alikes are forgiven.
pub(super) fn parse(text: &str) -> Option<Code> {
    if text.len() > 100 {
        return None;
    }
    let upper = text.trim().to_uppercase();
    let upper = upper.strip_prefix(PREFIX).unwrap_or(&upper);
    let chars: Vec<u8> = upper
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'-')
        .map(|b| match b {
            b'O' => b'0',
            b'I' | b'L' => b'1',
            b => b,
        })
        .collect();
    let (last, chars) = chars.split_last()?;
    if chars.len() != CHARS || *last != check(chars) {
        return None;
    }
    let (mut bytes, mut buffer, mut bits) = (Vec::new(), 0u32, 0);
    for c in chars {
        let value = ALPHABET.iter().position(|a| a == c)?;
        buffer = (buffer << 5 | u32::try_from(value).ok()?) & 0xFFF;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push(u8::try_from(buffer >> bits & 0xFF).ok()?);
        }
    }
    let ip: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    let port = u16::from_be_bytes(bytes.get(4..6)?.try_into().ok()?);
    Some(Code {
        address: SocketAddrV4::new(Ipv4Addr::from(ip), port).into(),
        secret: bytes.get(6..BYTES)?.try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_reads_back_also_typed_badly_and_a_typo_is_noticed() {
        let code = Code {
            address: "192.168.1.20:40123".parse().unwrap(),
            secret: [0, 255, 1, 128, 7, 9, 200, 33],
        };
        let text = code.text().unwrap();
        assert_eq!(text.len(), 24 + 5);
        for typed in [
            text.clone(),
            code.qr_text().unwrap(),
            text.to_lowercase().replace('-', " "),
        ] {
            assert!(parse(&typed) == Some(code.clone()), "{typed}");
        }
        let mut wrong = 0;
        for i in 0..text.len() {
            let mut other = text.clone().into_bytes();
            if other[i] != b'-' {
                other[i] = if other[i] == b'7' { b'8' } else { b'7' };
                wrong += usize::from(parse(&String::from_utf8(other).unwrap()).is_some());
            }
        }
        // One check character: a few typos pass it, and then nothing answers there.
        assert!(wrong <= 4, "{wrong}");
        for bad in ["", "hello", &text[..20], &"A".repeat(1000)] {
            assert!(parse(bad).is_none());
        }
    }
}
