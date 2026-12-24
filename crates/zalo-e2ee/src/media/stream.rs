//! [`super::encrypt`] and [`super::decrypt`] for files that are not held in memory: the same
//! bytes (AES-256-GCM, no associated data, the tag kept in the key), a piece at a time. The
//! `aes-gcm` crate has no streaming form, so the counter mode and GHASH are put together here
//! (NIST SP 800-38D) and checked against it in the tests.

use std::io::{self, Read, Write};

use aes::Aes256;
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use ctr::cipher::{KeyIvInit, StreamCipher};
use ghash::GHash;
use ghash::universal_hash::UniversalHash;
use rand_core::{CryptoRng, RngCore};
use zeroize::Zeroizing;

use super::{BLOCK_SIZE, GCM_IV_LEN, KEY_LEN, MediaKey, MediaMode, TAG_LEN};

/// Bytes handled at a time: a multiple of the GHASH block and of [`BLOCK_SIZE`].
const PIECE: usize = 64 * 1024;

type Counter = ctr::Ctr32BE<Aes256>;

struct Gcm {
    ctr: Counter,
    hash: GHash,
    /// `E(K, J0)`, what the tag is masked with.
    mask: [u8; TAG_LEN],
    len: u64,
}

impl Gcm {
    fn new(key: &[u8; KEY_LEN], iv: &[u8; GCM_IV_LEN]) -> Self {
        let cipher = Aes256::new(key.into());
        let mut h = [0u8; TAG_LEN].into();
        cipher.encrypt_block(&mut h);
        let mut j0 = [0u8; TAG_LEN];
        j0[..GCM_IV_LEN].copy_from_slice(iv);
        j0[TAG_LEN - 1] = 1;
        let mut mask = j0.into();
        cipher.encrypt_block(&mut mask);
        // The data's counter starts one after J0.
        let mut first = j0;
        first[TAG_LEN - 1] = 2;
        Self {
            ctr: Counter::new(key.into(), (&first).into()),
            hash: GHash::new(&h),
            mask: mask.into(),
            len: 0,
        }
    }

    /// Adds ciphertext to the hash. Every piece but the last must be a multiple of 16 bytes.
    fn authenticate(&mut self, ciphertext: &[u8]) {
        self.hash.update_padded(ciphertext);
        self.len += ciphertext.len() as u64;
    }

    fn tag(mut self) -> [u8; TAG_LEN] {
        let mut lengths = [0u8; TAG_LEN];
        lengths[8..].copy_from_slice(&(self.len * 8).to_be_bytes());
        self.hash.update(&[lengths.into()]);
        let mut tag: [u8; TAG_LEN] = self.hash.finalize().into();
        for (t, m) in tag.iter_mut().zip(self.mask) {
            *t ^= m;
        }
        tag
    }
}

/// Fills `buf` from `from`; less than its length only at the end.
fn fill(from: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match from.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(read) => n += read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Encrypts `from` into `to` with a new key. `plain` sees every piece before it is encrypted
/// (for the checksum of the plaintext). `stop` is asked before every piece; when it says so,
/// the error is [`io::ErrorKind::Interrupted`].
pub fn encrypt_stream<R: RngCore + CryptoRng>(
    rng: &mut R,
    from: &mut impl Read,
    to: &mut impl Write,
    mut plain: impl FnMut(&[u8]),
    stop: impl Fn() -> bool,
) -> io::Result<MediaKey> {
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    let mut iv = [0u8; GCM_IV_LEN];
    rng.fill_bytes(key.as_mut_slice());
    rng.fill_bytes(&mut iv);
    let mut gcm = Gcm::new(&key, &iv);
    let mut buf = Zeroizing::new(vec![0u8; PIECE]);
    loop {
        if stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = fill(from, &mut buf)?;
        let piece = &mut buf[..n];
        plain(piece);
        gcm.ctr.apply_keystream(piece);
        gcm.authenticate(piece);
        to.write_all(piece)?;
        if n < PIECE {
            break;
        }
    }
    to.flush()?;
    Ok(MediaKey {
        mode: MediaMode::Linear,
        key: *key,
        iv: iv.to_vec(),
        tag: Some(gcm.tag()),
    })
}

/// Decrypts `from` into `to`. For [`MediaMode::Linear`] the tag is only known to be right at
/// the end: what was written must be thrown away when this fails.
pub fn decrypt_stream(key: &MediaKey, from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let bad = |what| io::Error::new(io::ErrorKind::InvalidData, what);
    let mut buf = vec![0u8; PIECE];
    let mut gcm = match key.mode {
        MediaMode::Linear => {
            let iv = key.iv.as_slice().try_into().map_err(|_| bad("media iv"))?;
            Some(Gcm::new(&key.key, iv))
        }
        MediaMode::BlockByBlock => None,
    };
    loop {
        let n = fill(from, &mut buf)?;
        let piece = &mut buf[..n];
        if let Some(gcm) = &mut gcm {
            gcm.authenticate(piece);
            gcm.ctr.apply_keystream(piece);
        } else {
            let iv: &[u8; 16] = key.iv.as_slice().try_into().map_err(|_| bad("media iv"))?;
            // Full blocks only, each from the start of the key stream; the tail is plain.
            for block in piece.as_chunks_mut::<BLOCK_SIZE>().0 {
                ctr::Ctr128BE::<Aes256>::new((&key.key).into(), iv.into()).apply_keystream(block);
            }
        }
        to.write_all(piece)?;
        if n < PIECE {
            break;
        }
    }
    if let Some(gcm) = gcm {
        let expected = key.tag.ok_or_else(|| bad("media key tag"))?;
        if !bool::from(subtle::ConstantTimeEq::ct_eq(&gcm.tag()[..], &expected[..])) {
            return Err(bad("the file does not match its key"));
        }
    }
    to.flush()
}

#[cfg(test)]
mod tests {
    use rand_core::OsRng;

    use super::*;

    #[test]
    fn pieces_give_the_same_bytes_as_the_whole() {
        for len in [
            0,
            1,
            15,
            16,
            17,
            PIECE - 1,
            PIECE,
            PIECE + 1,
            3 * PIECE + 77,
        ] {
            let plain: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let mut out = Vec::new();
            let mut seen = Vec::new();
            let key = encrypt_stream(
                &mut OsRng,
                &mut plain.as_slice(),
                &mut out,
                |p| seen.extend_from_slice(p),
                || false,
            )
            .unwrap();
            assert_eq!(seen, plain);
            // The one-shot cipher reads it, so the counter and the tag are right.
            assert_eq!(super::super::decrypt(&key, &out).unwrap(), plain, "{len}");
            let (whole, whole_key) = super::super::encrypt(&mut OsRng, &plain);
            let mut back = Vec::new();
            decrypt_stream(&whole_key, &mut whole.as_slice(), &mut back).unwrap();
            assert_eq!(back, plain, "{len}");
        }
    }

    #[test]
    fn a_changed_file_is_refused_and_a_stop_is_heard() {
        let (mut c, key) = super::super::encrypt(&mut OsRng, b"file bytes");
        c[0] ^= 1;
        assert!(decrypt_stream(&key, &mut c.as_slice(), &mut Vec::new()).is_err());
        let stopped = encrypt_stream(
            &mut OsRng,
            &mut b"x".as_slice(),
            &mut Vec::new(),
            |_| {},
            || true,
        );
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
    }
}
