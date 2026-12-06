//! AES-256-CBC primitives used by Zalo backups (no padding, zero IV).

use aes::Aes256;
use cbc::Decryptor;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};

type Aes256CbcDec = Decryptor<Aes256>;

/// Zalo "v2" key derivation: the first 32 bytes of the private key string,
/// ASCII-uppercased and zero-padded.
pub fn derive_key_v2(private_key: &str) -> [u8; 32] {
    let mut key = [0u8; 32];
    for (i, &b) in private_key.as_bytes().iter().take(32).enumerate() {
        key[i] = b.to_ascii_uppercase();
    }
    key
}

pub fn decrypt_nopad(ct: &[u8], key: &[u8; 32], iv: &[u8; 16]) -> Option<Vec<u8>> {
    if ct.is_empty() || !ct.len().is_multiple_of(16) {
        return None;
    }
    let mut pt = ct.to_vec();
    let mut dec = Aes256CbcDec::new(key.into(), iv.into());
    for block in pt.as_chunks_mut::<16>().0 {
        dec.decrypt_block(block.into());
    }
    Some(pt)
}

/// Decrypts in 64 KiB chunks, resetting the IV to zero for every chunk.
pub fn decrypt_nopad_chunked(ct: &[u8], key: &[u8; 32]) -> Option<Vec<u8>> {
    const CHUNK: usize = 0x10000;
    if ct.is_empty() || !ct.len().is_multiple_of(16) {
        return None;
    }
    let mut out = Vec::with_capacity(ct.len());
    for chunk in ct.chunks(CHUNK) {
        out.extend_from_slice(&decrypt_nopad(chunk, key, &[0u8; 16])?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_key_uppercases_and_pads() {
        let key = derive_key_v2("abcdef123456");
        assert_eq!(&key[..12], b"ABCDEF123456");
        assert_eq!(&key[12..], &[0u8; 20]);
    }
}
