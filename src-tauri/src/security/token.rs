use rand::Rng;
use std::fmt;
use subtle::ConstantTimeEq;

/// Cryptographically random per-session bearer token used by the local Wi-Fi server.
///
/// `Debug` is manually redacted so tokens are never written to application logs.
#[derive(Clone)]
pub struct SessionToken(String);

impl SessionToken {
    /// Generates a fresh 256-bit (64 hex character) random session token.
    #[must_use]
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let mut hex = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        Self(hex)
    }

    /// Returns the raw token string for display in the local desktop UI / QR code.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Verifies `candidate` against the active session token in constant time.
    #[must_use]
    pub fn verify(&self, candidate: &str) -> bool {
        let expected = self.0.as_bytes();
        let actual = candidate.as_bytes();
        if expected.len() != actual.len() {
            return false;
        }
        bool::from(expected.ct_eq(actual))
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_unique_64_char_hex_tokens() {
        let t1 = SessionToken::generate();
        let t2 = SessionToken::generate();
        assert_eq!(t1.expose().len(), 64);
        assert!(t1.expose().bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(t1.expose(), t2.expose());
    }

    #[test]
    fn verifies_in_constant_time_and_redacts_debug() {
        let token = SessionToken::generate();
        assert!(token.verify(token.expose()));
        assert!(!token.verify("wrong"));

        let mut tampered = token.expose().as_bytes().to_vec();
        tampered[0] = if tampered[0] == b'a' { b'b' } else { b'a' };
        let tampered_str = String::from_utf8(tampered).unwrap();
        assert!(!token.verify(&tampered_str));

        let dbg = format!("{token:?}");
        assert_eq!(dbg, "SessionToken([REDACTED])");
        assert!(!dbg.contains(token.expose()));
    }
}
