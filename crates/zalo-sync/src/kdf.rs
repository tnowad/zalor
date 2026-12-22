//! Key derivation helpers shared by the sync and trust code.

use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use hkdf::Hkdf;
use sha2::Sha256;

/// HKDF-SHA256 with a 32-byte output.
pub(crate) fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[&[u8]]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut okm = [0u8; 32];
    hk.expand_multi_info(info, &mut okm)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    okm
}

/// The two `u64` words the wasm derives from a session's `session_aad`.
///
/// The wasm seeds a `ChaCha20` block RNG with `seed_from_u64(session_aad)` (the
/// PCG32 expansion of `rand_core::SeedableRng::seed_from_u64`, recognisable by
/// its constants in the WAT) and reads two `next_u64()` values. The first goes
/// into the key-transport HKDF info, the second into the metadata AAD. That
/// equals the first 16 bytes of the `ChaCha20` keystream (key = seed, counter 0,
/// nonce 0) read as two little-endian `u64`s.
pub(crate) fn session_aad_words(session_aad: u64) -> [u64; 2] {
    const MUL: u64 = 6_364_136_223_846_793_005;
    const INC: u64 = 11_634_580_027_462_260_723;

    let mut state = session_aad;
    let mut seed = [0u8; 32];
    for chunk in seed.as_chunks_mut::<4>().0 {
        state = state.wrapping_mul(MUL).wrapping_add(INC);
        let xorshifted = (((state >> 18) ^ state) >> 27) as u32;
        let rot = (state >> 59) as u32;
        chunk.copy_from_slice(&xorshifted.rotate_right(rot).to_le_bytes());
    }

    let mut cipher = ChaCha20::new(&seed.into(), &[0u8; 12].into());
    let mut block = [0u8; 16];
    cipher.apply_keystream(&mut block);
    let (lo, hi) = block.split_at(8);
    [
        u64::from_le_bytes(lo.try_into().expect("8 bytes")),
        u64::from_le_bytes(hi.try_into().expect("8 bytes")),
    ]
}
