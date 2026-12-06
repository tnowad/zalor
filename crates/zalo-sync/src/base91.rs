//! basE91 (Joachim Henke's alphabet), as used for the linking QR body.
//! Implemented from the published algorithm; output matches the wasm's
//! `base91 0.1.0` byte for byte (see the QR vectors).

const ALPHABET: &[u8; 91] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$%&()*+,./:;<=>?@[]^_`{|}~\"";

pub(crate) fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 16 / 13 + 2);
    let mut push = |v: u32| out.push(char::from(ALPHABET[v as usize]));
    let mut b: u32 = 0;
    let mut n: u32 = 0;
    for &byte in data {
        b |= u32::from(byte) << n;
        n += 8;
        if n > 13 {
            let mut v = b & 8191;
            if v > 88 {
                b >>= 13;
                n -= 13;
            } else {
                v = b & 16383;
                b >>= 14;
                n -= 14;
            }
            push(v % 91);
            push(v / 91);
        }
    }
    if n > 0 {
        push(b % 91);
        if n > 7 || b > 90 {
            push(b / 91);
        }
    }
    out
}

pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 14 / 16 + 1);
    let mut v: Option<u32> = None;
    let mut b: u32 = 0;
    let mut n: u32 = 0;
    for ch in text.bytes() {
        let c = ALPHABET.iter().position(|&a| a == ch)? as u32;
        match v {
            None => v = Some(c),
            Some(lo) => {
                let val = lo + c * 91;
                b |= val << n;
                n += if val & 8191 > 88 { 13 } else { 14 };
                while n > 7 {
                    out.push(b as u8);
                    b >>= 8;
                    n -= 8;
                }
                v = None;
            }
        }
    }
    if let Some(lo) = v {
        out.push((b | lo << n) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trip() {
        for len in 0..80u8 {
            let data: Vec<u8> = (0..len)
                .map(|i| i.wrapping_mul(37).wrapping_add(len))
                .collect();
            assert_eq!(super::decode(&super::encode(&data)).unwrap(), data);
        }
    }

    #[test]
    fn rejects_foreign_characters() {
        assert!(super::decode("AB C").is_none());
    }
}
