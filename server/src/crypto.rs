//! Random tokens, password hashing and encryption of stored OAuth tokens.

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};

pub const MIN_PASSWORD_LEN: usize = 12;

/// Fills `buf` from the operating system's secure random source.
pub fn fill_random(buf: &mut [u8]) {
    // The OS source failing means the machine can't make secrets safely.
    getrandom::fill(buf).expect("operating system random source failed");
}

/// 32 random bytes, URL-safe. Used for sessions, invites, feeds and OAuth state.
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    fill_random(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// A setup code people can type: 4 groups of 5 from an unambiguous alphabet.
pub fn setup_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 20];
    fill_random(&mut b);
    let chars: Vec<char> = b
        .iter()
        .map(|x| ALPHABET[(*x as usize) % ALPHABET.len()] as char)
        .collect();
    chars
        .chunks(5)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

/// Tokens are stored only as SHA-256 hashes, so a leaked database cannot be
/// replayed as sessions.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    let (ha, hb) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    ha.ct_eq(&hb).into()
}

pub fn validate_password(pw: &str) -> AppResult<()> {
    if pw.chars().count() < MIN_PASSWORD_LEN {
        return Err(AppError::bad(format!(
            "Use at least {MIN_PASSWORD_LEN} characters for the password."
        )));
    }
    if pw.len() > 1024 {
        return Err(AppError::bad("That password is too long."));
    }
    Ok(())
}

pub fn hash_password(pw: &str) -> AppResult<String> {
    // Fresh 16-byte salt from the OS random source.
    let mut salt = [0u8; 16];
    fill_random(&mut salt);
    Argon2::default()
        .hash_password_with_salt(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::internal(format!("hash: {e}")))
}

#[cfg(test)]
thread_local! {
    /// Password checks this thread has done.
    pub static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    #[cfg(test)]
    CHECKS.set(CHECKS.get() + 1);
    Argon2::default()
        .verify_password(pw.as_bytes(), hash)
        .is_ok()
}

/// Spend the same time as a real check when the account does not exist.
pub fn burn_password_check(pw: &str) {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let h =
        DUMMY.get_or_init(|| hash_password("not-a-real-password-for-timing").unwrap_or_default());
    let _ = verify_password(pw, h);
}

pub fn encrypt(key: &[u8; 32], plaintext: &str) -> AppResult<String> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0u8; 24];
    fill_random(&mut nonce);
    let ct = cipher
        .encrypt(&XNonce::from(nonce), plaintext.as_bytes())
        .map_err(|_| AppError::internal("encrypt failed"))?;
    let mut out = nonce.to_vec();
    out.extend(ct);
    Ok(STANDARD.encode(out))
}

pub fn decrypt(key: &[u8; 32], encoded: &str) -> AppResult<String> {
    let raw = STANDARD
        .decode(encoded)
        .map_err(|_| AppError::internal("bad ciphertext"))?;
    if raw.len() < 25 {
        return Err(AppError::internal("bad ciphertext"));
    }
    let (nonce, ct) = raw.split_at(24);
    let nonce = XNonce::try_from(nonce).map_err(|_| AppError::internal("bad ciphertext"))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let pt = cipher
        .decrypt(&nonce, ct)
        .map_err(|_| AppError::internal("decrypt failed; was DASHBOARD_SECRET_KEY changed?"))?;
    String::from_utf8(pt).map_err(|_| AppError::internal("bad plaintext"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("wrong horse battery", &h));
        assert!(!verify_password("x", "not a hash"));
    }

    #[test]
    fn short_passwords_rejected() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("twelve chars").is_ok());
    }

    #[test]
    fn encryption_round_trip_and_tamper() {
        let key = [9u8; 32];
        let c = encrypt(&key, "refresh-token").unwrap();
        assert_eq!(decrypt(&key, &c).unwrap(), "refresh-token");
        assert!(decrypt(&[1u8; 32], &c).is_err());
        let mut raw = STANDARD.decode(&c).unwrap();
        *raw.last_mut().unwrap() ^= 1;
        assert!(decrypt(&key, &STANDARD.encode(raw)).is_err());
    }

    /// Made by the previous crate versions (argon2 0.5, chacha20poly1305
    /// 0.10). Existing databases hold these, so they must keep working.
    #[test]
    fn data_from_older_versions_still_reads() {
        let old_hash = "$argon2id$v=19$m=19456,t=2,p=1$wuv0My3oG3vragckZvvPWA$gVosp3eBy7DRnw6NIyr3WdPe/kQvChJeLbscEWDCQ5Q";
        assert!(verify_password("old password from 0.5", old_hash));
        assert!(!verify_password("old password from 0.4", old_hash));
        let old_ct = "lqursaDN/EJix//gNpgQmulGHsf0T8MinE4VTz2OBDTX649fpMf5+Aq/TTQhSoLfX0tSdiJQyA==";
        assert_eq!(decrypt(&[7u8; 32], old_ct).unwrap(), "old oauth token");
    }

    #[test]
    fn tokens_are_unique_and_hashed() {
        let a = random_token();
        assert_ne!(a, random_token());
        assert_eq!(hash_token(&a).len(), 64);
        assert!(constant_time_eq(&a, &a.clone()));
        assert!(!constant_time_eq(&a, "nope"));
        assert_eq!(setup_code().len(), 23);
    }
}
