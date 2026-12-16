//! Password hashing via Argon2id (the `argon2` crate's default algorithm),
//! the currently recommended choice for interactively-verified password
//! storage — unlike a fast general-purpose hash (SHA-256/512), it is
//! deliberately memory- and CPU-hard, which is what makes offline
//! brute-forcing a stolen `users.password_hash` column expensive.

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;

use crate::error::{DomainError, DomainResult};

const MIN_PASSWORD_LENGTH: usize = 8;

/// A password short enough to be trivially brute-forced regardless of the
/// hash algorithm behind it is rejected before it ever reaches Argon2 —
/// hashing it well would just be expensive theater.
pub fn validate_strength(password: &str) -> DomainResult<()> {
    if password.chars().count() < MIN_PASSWORD_LENGTH {
        return Err(DomainError::WeakPassword {
            reason: "deve ter pelo menos 8 caracteres",
        });
    }
    Ok(())
}

pub fn hash(password: &str) -> DomainResult<String> {
    validate_strength(password)?;

    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| DomainError::PasswordHash(e.to_string()))
}

/// Verifies a plaintext password against a stored PHC-formatted hash.
/// Returns `Ok(false)` for a simple mismatch, and `Err` only when the
/// stored hash itself is malformed — a condition that should never occur
/// for a hash this module produced, but a corrupted/hand-edited row must
/// not be mistaken for "password incorrect".
pub fn verify(password: &str, stored_hash: &str) -> DomainResult<bool> {
    let parsed_hash = PasswordHash::new(stored_hash)
        .map_err(|e| DomainError::PasswordHash(e.to_string()))?;

    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_verifies_round_trip() {
        let hashed = hash("correct-horse-battery").unwrap();
        assert!(verify("correct-horse-battery", &hashed).unwrap());
        assert!(!verify("wrong-password", &hashed).unwrap());
    }

    #[test]
    fn rejects_short_passwords() {
        assert!(matches!(hash("short"), Err(DomainError::WeakPassword { .. })));
    }

    #[test]
    fn two_hashes_of_the_same_password_differ() {
        // Each call generates a fresh random salt, so even identical
        // passwords never produce identical stored hashes.
        let first = hash("same-password-twice").unwrap();
        let second = hash("same-password-twice").unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn rejects_a_malformed_stored_hash_instead_of_treating_it_as_a_mismatch() {
        assert!(verify("anything", "not-a-real-phc-hash").is_err());
    }
}
