//! What a QR code or an invitation link contains.

use std::fmt;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};

use crate::AccountId;

const VERSION: u8 = 1;
/// Version, account, fingerprint and secret.
const LENGTH: usize = 1 + 16 + 32 + 16;

/// Whoever opens it knows the real account key and can prove with the secret that it was invited.
#[derive(Clone, PartialEq, Eq)]
pub struct Invitation {
    pub account: AccountId,
    /// SHA-256 of the account key.
    pub fingerprint: [u8; 32],
    /// Works once.
    pub secret: [u8; 16],
}

impl fmt::Debug for Invitation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invitation")
            .field("account", &self.account)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvitationError {
    NotClearito,
    NewerVersion,
    Damaged,
}

impl fmt::Display for InvitationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InvitationError::NotClearito => "not an invitation to clearito",
            InvitationError::NewerVersion => "the invitation needs a newer version of clearito",
            InvitationError::Damaged => "the invitation is damaged",
        })
    }
}

impl std::error::Error for InvitationError {}

impl Invitation {
    /// Everything secret comes after the `#`, which browsers do not send to the server.
    pub fn link(&self, base: &str) -> String {
        let bytes = [&[VERSION][..], &self.account, &self.fingerprint, &self.secret].concat();
        format!("{base}/i#{}", BASE64_URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Accepts any address before `/i#`, because the domain may change.
    pub fn parse(text: &str) -> Result<Invitation, InvitationError> {
        let (_, code) = text
            .trim()
            .rsplit_once("/i#")
            .ok_or(InvitationError::NotClearito)?;
        let bytes = BASE64_URL_SAFE_NO_PAD
            .decode(code)
            .map_err(|_| InvitationError::Damaged)?;
        if bytes.first().is_some_and(|version| *version > VERSION) {
            return Err(InvitationError::NewerVersion);
        }
        if bytes.len() != LENGTH || bytes[0] != VERSION {
            return Err(InvitationError::Damaged);
        }
        let part = |from: usize, to: usize| &bytes[from..to];
        Ok(Invitation {
            account: part(1, 17).try_into().expect("16 bytes"),
            fingerprint: part(17, 49).try_into().expect("32 bytes"),
            secret: part(49, 65).try_into().expect("16 bytes"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://example.org";

    fn invitation() -> Invitation {
        Invitation {
            account: [1; 16],
            fingerprint: [250; 32],
            secret: [0xab; 16],
        }
    }

    #[test]
    fn invitation_survives() {
        let link = invitation().link(BASE);
        let code = link.strip_prefix("https://example.org/i#").unwrap();
        assert_eq!(code.len(), 87);
        assert!(Invitation::parse(&link) == Ok(invitation()));
        // The address does not matter, and copying often adds spaces.
        assert!(Invitation::parse(&format!(" http://127.0.0.1:8080/i#{code}\n")) == Ok(invitation()));
    }

    #[test]
    fn invitation_errors() {
        let error = |text: &str| Invitation::parse(text).err().unwrap();
        for text in [
            "https://example.com",
            "",
            "/i",
            "https://example.com/i/#abc",
            "WIFI:S:home;;",
        ] {
            assert_eq!(error(text), InvitationError::NotClearito, "{text}");
        }
        let link = invitation().link(BASE);
        for damaged in [
            &link[..link.len() - 1],
            &format!("{link}A"),
            &format!("{link}AAAA"),
            &format!("{BASE}/i#"),
        ] {
            assert_eq!(error(damaged), InvitationError::Damaged, "{damaged}");
        }
        assert_eq!(error(&link.replacen("#", "#!", 1)), InvitationError::Damaged);
        // A later version may have another length.
        for length in [65, 100] {
            let mut bytes = vec![7; length];
            bytes[0] = 2;
            let newer = format!("{BASE}/i#{}", BASE64_URL_SAFE_NO_PAD.encode(bytes));
            assert_eq!(error(&newer), InvitationError::NewerVersion);
        }
    }

    #[test]
    fn debug_hides_the_secret() {
        let text = format!("{:?}", invitation());
        assert!(
            !text.contains("171") && !text.to_lowercase().contains("ab, "),
            "{text}"
        );
        assert!(text.contains("250"), "{text}");
    }
}
