//! The proof that a device belongs to an account. It travels next to the key package or the welcome,
//! not inside MLS, see docs/adr/0003-account-keys.md.

use clearito_wire::{AccountId, DeviceId};

use crate::MlsError;

/// The account key vouches for the device key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRecord {
    /// IANA number of the signature scheme, for both keys.
    pub scheme: u16,
    pub account: AccountId,
    pub device: DeviceId,
    pub account_key: Vec<u8>,
    pub device_key: Vec<u8>,
    pub signature: Vec<u8>,
}

/// The other side of a chat, as proven by its [`DeviceRecord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub account: AccountId,
    pub device: DeviceId,
    pub account_key: Vec<u8>,
}

impl DeviceRecord {
    /// The signature covers exactly these bytes.
    pub fn signed_part(&self) -> Vec<u8> {
        [b"clearito device v1\0", &self.fields()[..]].concat()
    }

    fn fields(&self) -> Vec<u8> {
        let mut out = head(self.scheme, &self.account, &self.device);
        put(&mut out, &self.account_key);
        put(&mut out, &self.device_key);
        out
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.fields();
        put(&mut out, &self.signature);
        out
    }

    /// Reads the fields. The signature still has to be checked.
    pub fn decode(bytes: &[u8]) -> Result<Self, MlsError> {
        let (scheme, account, device, [account_key, device_key, signature]) =
            parse(bytes).ok_or_else(|| MlsError::Invalid("malformed device record".into()))?;
        Ok(DeviceRecord {
            scheme,
            account,
            device,
            account_key,
            device_key,
            signature,
        })
    }

    pub fn peer(&self) -> Peer {
        Peer {
            account: self.account,
            device: self.device,
            account_key: self.account_key.clone(),
        }
    }
}

/// The account key vouches for the key that envelopes for a device are encrypted with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeKey {
    pub scheme: u16,
    pub account: AccountId,
    pub device: DeviceId,
    pub public: Vec<u8>,
    pub signature: Vec<u8>,
}

impl EnvelopeKey {
    /// The signature covers exactly these bytes.
    pub fn signed_part(&self) -> Vec<u8> {
        [b"clearito envelope v1\0", &self.fields()[..]].concat()
    }

    fn fields(&self) -> Vec<u8> {
        let mut out = head(self.scheme, &self.account, &self.device);
        put(&mut out, &self.public);
        out
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.fields();
        put(&mut out, &self.signature);
        out
    }

    /// Reads the fields. The signature still has to be checked.
    pub fn decode(bytes: &[u8]) -> Result<Self, MlsError> {
        let (scheme, account, device, [public, signature]) =
            parse(bytes).ok_or_else(|| MlsError::Invalid("malformed envelope key".into()))?;
        Ok(EnvelopeKey {
            scheme,
            account,
            device,
            public,
            signature,
        })
    }
}

fn head(scheme: u16, account: &AccountId, device: &DeviceId) -> Vec<u8> {
    [&scheme.to_be_bytes()[..], account, device].concat()
}

/// Appends a 2-byte big-endian length and the bytes. Keys and signatures take a few kilobytes.
fn put(out: &mut Vec<u8>, part: &[u8]) {
    let len = u16::try_from(part.len()).expect("keys and signatures are far below 64 KB");
    out.extend(len.to_be_bytes());
    out.extend(part);
}

/// Scheme, account, device and `N` parts with a length.
fn parse<const N: usize>(bytes: &[u8]) -> Option<(u16, AccountId, DeviceId, [Vec<u8>; N])> {
    let (scheme, rest) = bytes.split_first_chunk()?;
    let (account, rest) = rest.split_first_chunk()?;
    let (device, mut rest) = rest.split_first_chunk()?;
    let mut parts = std::array::from_fn(|_| Vec::new());
    for part in &mut parts {
        let (len, tail) = rest.split_first_chunk()?;
        let (bytes, tail) = tail.split_at_checked(usize::from(u16::from_be_bytes(*len)))?;
        *part = bytes.to_vec();
        rest = tail;
    }
    rest.is_empty()
        .then_some((u16::from_be_bytes(*scheme), *account, *device, parts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_survives_encoding_and_rejects_damage() {
        let record = DeviceRecord {
            scheme: 0x0807,
            account: [1; 16],
            device: [2; 16],
            account_key: vec![3; 300],
            device_key: vec![4; 32],
            signature: vec![5; 64],
        };
        let bytes = record.encode();
        assert_eq!(DeviceRecord::decode(&bytes), Ok(record.clone()));
        for len in 0..bytes.len() {
            assert!(DeviceRecord::decode(&bytes[..len]).is_err(), "cut to {len}");
        }
        assert!(DeviceRecord::decode(&[&bytes[..], &[0]].concat()).is_err());

        let signed = record.signed_part();
        assert!(signed.starts_with(b"clearito device v1\0"));
        // Moving a byte from one key to the other must change what is signed.
        let mut moved = record;
        moved.device_key.insert(0, moved.account_key.pop().unwrap());
        assert_ne!(moved.signed_part(), signed);
    }
}
