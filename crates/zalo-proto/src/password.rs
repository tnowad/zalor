//! `PasswordCipher` of the PC client's phone-number login (`docs/re/pc-network.md`,
//! "Password login"): the password travels reversed, salted and AES-256-CBC encrypted under a
//! key derived from the phone number, the device id and the salt.
//!
//! ```text
//! src      = UPPER(sha256_hex("<key>-<phone>-<imei>-<salt>"))
//! enk      = even(src)[0..16] + reverse(odd(src))[0..16]        // 32 bytes -> AES-256
//! password = base64(AES-CBC(enk, iv=0, PKCS7, salt + reverse(password)))
//! ```

use sha2::{Digest, Sha256};

use crate::crypto::{CbcKey, hex_lower};

/// `getPasswordCipherKey` of the official client, the same on every install.
const PASSWORD_KEY: &str = "9fc5vEW3";

/// The `password` field of `loginByPasswv2`, sent along with `salt`.
pub fn encrypt_password(phone: &str, imei: &str, salt: &str, password: &str) -> String {
    let source = format!("{PASSWORD_KEY}-{phone}-{imei}-{salt}");
    let digest = hex_lower(&Sha256::digest(source.as_bytes())).to_ascii_uppercase();
    let even = digest.chars().step_by(2).take(16);
    let odd: Vec<char> = digest.chars().skip(1).step_by(2).collect();
    let key: String = even.chain(odd.into_iter().rev().take(16)).collect();
    let plain: String = salt.chars().chain(password.chars().rev()).collect();
    // 32 ASCII characters are always an AES-256 key.
    CbcKey::from_slice(key.as_bytes())
        .map(|k| k.encrypt_b64(&plain))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depends_on_phone_imei_and_salt_and_carries_the_password_reversed() {
        let a = encrypt_password("0900000000", "imei", "abcdef01", "secret");
        assert_ne!(
            a,
            encrypt_password("0900000001", "imei", "abcdef01", "secret")
        );
        assert_ne!(
            a,
            encrypt_password("0900000000", "other", "abcdef01", "secret")
        );
        let source = "9fc5vEW3-0900000000-imei-abcdef01";
        let digest = hex_lower(&Sha256::digest(source.as_bytes())).to_ascii_uppercase();
        let chars: Vec<char> = digest.chars().collect();
        let key: String = (0..16)
            .map(|i| chars[2 * i])
            .chain((0..16).map(|i| chars[63 - 2 * i]))
            .collect();
        let plain = CbcKey::from_slice(key.as_bytes())
            .unwrap()
            .decrypt_b64(&a)
            .unwrap();
        assert_eq!(plain, "abcdef01terces");
    }
}
