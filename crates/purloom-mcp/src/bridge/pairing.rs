#![allow(dead_code)]

use std::fs::File;
use std::io::{self, Read};
use std::time::{Duration, Instant};

use crate::sha256;

pub(crate) const TOKEN_BYTES: usize = 32;
const TOKEN_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowBinding {
    pub app_instance: u64,
    pub window: u64,
    pub generation: u64,
}

pub(crate) struct PairingToken([u8; TOKEN_BYTES]);

impl PairingToken {
    pub(crate) fn as_bytes(&self) -> &[u8; TOKEN_BYTES] {
        &self.0
    }
}

#[derive(Default)]
pub(super) struct Pairing {
    issued: Option<IssuedToken>,
}

struct IssuedToken {
    digest: String,
    binding: WindowBinding,
    expires_at: Instant,
}

impl Pairing {
    pub(super) fn issue(
        &mut self,
        binding: WindowBinding,
        now: Instant,
    ) -> io::Result<PairingToken> {
        let token = PairingToken(os_random()?);
        self.issued = Some(IssuedToken {
            digest: sha256::digest(token.as_bytes()),
            binding,
            expires_at: now + TOKEN_LIFETIME,
        });
        Ok(token)
    }

    pub(super) fn claim(
        &mut self,
        binding: WindowBinding,
        token: &[u8; TOKEN_BYTES],
        now: Instant,
    ) -> Option<Instant> {
        let issued = self.issued.as_ref()?;
        if now >= issued.expires_at {
            self.issued = None;
            return None;
        }
        let digest_matches =
            digests_match(sha256::digest(token).as_bytes(), issued.digest.as_bytes());
        if binding != issued.binding || !digest_matches {
            return None;
        }
        self.issued.take().map(|issued| issued.expires_at)
    }
}

fn digests_match(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for (left, right) in left.iter().zip(right) {
        difference |= usize::from(left ^ right);
    }
    difference == 0
}

pub(super) fn os_random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINDING: WindowBinding = WindowBinding {
        app_instance: 1,
        window: 2,
        generation: 3,
    };

    #[test]
    fn only_the_issued_binding_can_claim_once() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let token = pairing.issue(BINDING, now).unwrap();
        for other_binding in [
            WindowBinding {
                app_instance: 9,
                ..BINDING
            },
            WindowBinding {
                window: 9,
                ..BINDING
            },
            WindowBinding {
                generation: 9,
                ..BINDING
            },
        ] {
            assert_eq!(pairing.claim(other_binding, token.as_bytes(), now), None);
        }
        assert_eq!(
            pairing.claim(BINDING, token.as_bytes(), now),
            Some(now + Duration::from_secs(60))
        );
        assert_eq!(pairing.claim(BINDING, token.as_bytes(), now), None);
    }

    #[test]
    fn token_expires_at_sixty_seconds() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let token = pairing.issue(BINDING, now).unwrap();
        let last_valid = now + Duration::from_millis(59_999);
        assert!(pairing
            .claim(BINDING, token.as_bytes(), last_valid)
            .is_some());

        let token = pairing.issue(BINDING, now).unwrap();
        let expiry = now + Duration::from_secs(60);
        assert_eq!(pairing.claim(BINDING, token.as_bytes(), expiry), None);
    }

    #[test]
    fn digest_comparison_covers_equal_shorter_longer_and_last_byte_cases() {
        let digest = sha256::digest(b"token");
        let bytes = digest.as_bytes();
        assert!(digests_match(bytes, bytes));
        assert!(digests_match(b"", b""));
        assert!(!digests_match(bytes, &bytes[..bytes.len() - 1]));
        assert!(!digests_match(&bytes[..bytes.len() - 1], bytes));
        assert!(!digests_match(bytes, b""));
        assert!(!digests_match(b"", bytes));
        let mut longer = bytes.to_vec();
        longer.push(bytes[0]);
        assert!(!digests_match(bytes, &longer));

        let mut last_byte_differs = bytes.to_vec();
        *last_byte_differs.last_mut().unwrap() ^= 1;
        assert!(!digests_match(bytes, &last_byte_differs));
        let mut first_byte_differs = bytes.to_vec();
        first_byte_differs[0] ^= 1;
        assert!(!digests_match(bytes, &first_byte_differs));
    }

    #[test]
    fn a_token_differing_in_one_byte_is_rejected_and_keeps_the_issued_token() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let token = pairing.issue(BINDING, now).unwrap();
        for index in [0, TOKEN_BYTES - 1] {
            let mut near = *token.as_bytes();
            near[index] ^= 1;
            assert_eq!(pairing.claim(BINDING, &near, now), None);
        }
        assert!(pairing.claim(BINDING, token.as_bytes(), now).is_some());
    }

    #[test]
    fn a_new_token_replaces_the_outstanding_token() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let previous = pairing.issue(BINDING, now).unwrap();
        let current = pairing.issue(BINDING, now).unwrap();
        assert_ne!(previous.as_bytes(), current.as_bytes());
        assert_eq!(pairing.claim(BINDING, previous.as_bytes(), now), None);
        assert!(pairing.claim(BINDING, current.as_bytes(), now).is_some());
    }
}
