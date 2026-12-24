//! What one device puts into the other device's queue.
//!
//! Layout: version (1 byte), chat (16 bytes), then welcome, device record, renewal
//! and message, each as a 4-byte big-endian length and the bytes. Length 0 means the part is missing. The
//! record is there if and only if the welcome is. Nothing in a packet is
//! trusted before MLS has verified it.

use std::fmt;

use clearito_mls_api::ChatId;

pub const VERSION: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub version: u8,
    pub chat: ChatId,
    pub welcome: Option<Vec<u8>>,
    /// Proves which account the welcome comes from.
    pub record: Option<Vec<u8>>,
    pub renewal: Option<Vec<u8>>,
    pub message: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketError {
    UnknownVersion(u8),
    Malformed,
    /// Does not fit into the largest envelope.
    TooLarge,
}

impl fmt::Display for PacketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PacketError::UnknownVersion(v) => write!(f, "unknown packet version {v}"),
            PacketError::Malformed => f.write_str("malformed packet"),
            PacketError::TooLarge => f.write_str("packet is too large"),
        }
    }
}

impl std::error::Error for PacketError {}

impl Packet {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.version];
        out.extend(self.chat);
        for part in [&self.welcome, &self.record, &self.renewal, &self.message] {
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
        let (welcome, record, renewal, message) = (part()?, part()?, part()?, part()?);
        if !rest.is_empty() || welcome.is_some() != record.is_some() {
            return Err(PacketError::Malformed);
        }
        Ok(Packet {
            version,
            chat: *chat,
            welcome,
            record,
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
                version: VERSION,
                chat: [n; 16],
                welcome: part(1),
                record: part(1),
                renewal: part(2),
                message: part(4),
            };
            assert_eq!(Packet::decode(&p.encode()), Ok(p));
        }
    }

    #[test]
    fn rejects_damage() {
        let p = Packet {
            version: VERSION,
            chat: [3; 16],
            welcome: None,
            record: None,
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
            Packet::decode(&[&[1], &good[1..]].concat()),
            Err(PacketError::UnknownVersion(1))
        );
        for (welcome, record) in [(Some(vec![1]), None), (None, Some(vec![1]))] {
            let half = Packet {
                welcome,
                record,
                ..p.clone()
            };
            assert_eq!(Packet::decode(&half.encode()), Err(PacketError::Malformed));
        }
        let huge = [&good[..17], &[0xff; 4]].concat();
        assert_eq!(Packet::decode(&huge), Err(PacketError::Malformed));
    }
}
