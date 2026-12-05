//! Check-in codes and invitation tokens: `EV1-` / `INV1-` + base32 (RFC 4648, upper-case,
//! unpadded) of 20 random bytes, stored as their SHA-256 only (the PHP `RandomCheckInCodes` and
//! `InvitationTokens`). A lookup goes by the hash; equal hashes are compared in constant time.

use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::EventsError;

/// The check-in code prefix.
pub const CODE_PREFIX: &str = "EV1-";
/// The invitation token prefix.
pub const TOKEN_PREFIX: &str = "INV1-";

static CODE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"EV1-[A-Z2-7]{32}").ok());
static TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^INV1-[A-Z2-7]{32}$").ok());

/// How check-in codes are made and read (the PHP `CheckInCodes` contract). Bind another in the
/// container to change the format.
pub trait CheckInCodes: Send + Sync + 'static {
    /// A new code.
    ///
    /// # Errors
    ///
    /// When the system's random source fails.
    fn issue(&self) -> Result<String, EventsError>;

    /// The code inside scanner input, or `None`.
    fn extract(&self, input: &str) -> Option<String>;

    /// The lookup hash of a code.
    fn hash(&self, code: &str) -> String;
}

/// The default codes: 160 random bits, QR alphanumeric-friendly.
#[derive(Debug, Clone, Copy, Default)]
pub struct RandomCheckInCodes;

impl CheckInCodes for RandomCheckInCodes {
    fn issue(&self) -> Result<String, EventsError> {
        Ok(format!("{CODE_PREFIX}{}", random_base32()?))
    }

    fn extract(&self, input: &str) -> Option<String> {
        let upper = input.trim().to_uppercase();
        CODE.as_ref()?.find(&upper).map(|found| found.as_str().to_owned())
    }

    fn hash(&self, code: &str) -> String {
        sha256(code)
    }
}

fn random_base32() -> Result<String, EventsError> {
    let bytes = crypto_for_rust_laravel::random::bytes(20)
        .map_err(|error| EventsError::usage(format!("The random source failed: {error}")))?;
    Ok(crypto_for_rust_laravel::codec::base32::encode(bytes))
}

/// The lowercase hex SHA-256 of `value`.
#[must_use]
pub fn sha256(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

/// Whether two hashes are equal, in constant time.
#[must_use]
pub fn same_hash(left: &str, right: &str) -> bool {
    left.len() == right.len() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

/// A new invitation token.
///
/// # Errors
///
/// When the system's random source fails.
pub fn issue_token() -> Result<String, EventsError> {
    Ok(format!("{TOKEN_PREFIX}{}", random_base32()?))
}

/// The hash of a well-formed invitation token, or `None`.
#[must_use]
pub fn token_hash(token: &str) -> Option<String> {
    let token = token.trim().to_uppercase();
    TOKEN
        .as_ref()
        .is_some_and(|regex| regex.is_match(&token))
        .then(|| sha256(&token))
}
