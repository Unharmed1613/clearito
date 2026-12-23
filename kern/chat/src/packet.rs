//! What one device puts into the other device's queue.
//!
//! Layout: version (1 byte), chat (16 bytes), then welcome, renewal and message, each as a 4-byte
//! big-endian length and the bytes. Length 0 means the part is missing. Nothing in a packet is
//! trusted before MLS has verified it.

use std::fmt;

use clearito_mls_api::ChatId;

pub const VERSION: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub version: u8,
    pub chat: ChatId,
    pub welcome: Option<Vec<u8>>,
    pub renewal: Option<Vec<u8>>,
    pub message: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketError {
    UnknownVersion(u8),
    Malformed,
}

impl fmt::Display for PacketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PacketError::UnknownVersion(v) => write!(f, "unknown packet version {v}"),
            PacketError::Malformed => f.write_str("malformed packet"),
        }
    }
}

impl std::error::Error for PacketError {}

impl Packet {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.version];
        out.extend(self.chat);
        for part in [&self.welcome, &self.renewal, &self.message] {
            let part = part.as_deref().unwrap_or_default();
            out.extend(
                u32::try_from(part.len())
                    .expect("parts are far below 4 GB")
                    .to_be_bytes(),
            );
            out.extend(part);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Packet, PacketError> {
        let (&version, rest) = bytes.split_first().ok_or(PacketError::Malformed)?;
        if version != VERSION {
            return Err(PacketError::UnknownVersion(version));
        }
        let (chat, mut rest) = rest.split_first_chunk().ok_or(PacketError::Malformed)?;
        let mut part = || {
            let (len, tail) = rest.split_first_chunk().ok_or(PacketError::Malformed)?;
            let len = usize::try_from(u32::from_be_bytes(*len)).map_err(|_| PacketError::Malformed)?;
            let (part, tail) = tail.split_at_checked(len).ok_or(PacketError::Malformed)?;
            rest = tail;
            Ok((!part.is_empty()).then(|| part.to_vec()))
        };
        let (welcome, renewal, message) = (part()?, part()?, part()?);
        if !rest.is_empty() {
            return Err(PacketError::Malformed);
        }
        Ok(Packet {
            version,
            chat: *chat,
            welcome,
            renewal,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_encoding() {
        for n in 0..8u8 {
            let part = |bit: u8| (n & bit != 0).then(|| vec![bit; 300]);
            let p = Packet {
                version: 1,
                chat: [n; 16],
                welcome: part(1),
                renewal: part(2),
                message: part(4),
            };
            assert_eq!(Packet::decode(&p.encode()), Ok(p));
        }
    }

    #[test]
    fn rejects_damage() {
        let p = Packet {
            version: 1,
            chat: [3; 16],
            welcome: None,
            renewal: None,
            message: Some(vec![1; 9]),
        };
        let good = p.encode();
        for len in 0..good.len() {
            assert_eq!(
                Packet::decode(&good[..len]),
                Err(PacketError::Malformed),
                "cut to {len}"
            );
        }
        assert_eq!(
            Packet::decode(&[&good[..], &[0]].concat()),
            Err(PacketError::Malformed)
        );
        assert_eq!(
            Packet::decode(&[&[2], &good[1..]].concat()),
            Err(PacketError::UnknownVersion(2))
        );
        let huge = [&good[..17], &[0xff; 4]].concat();
        assert_eq!(Packet::decode(&huge), Err(PacketError::Malformed));
    }
}
