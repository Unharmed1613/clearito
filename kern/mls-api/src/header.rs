//! The part of an MLS message that anyone can read (RFC 9420, sections 6 and 6.3).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentType {
    Application,
    Proposal,
    Commit,
}

/// Readable fields of a `PrivateMessage`. They are not authenticated until the message is decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub group_id: Vec<u8>,
    pub round: u64,
    pub content: ContentType,
}

impl Header {
    /// Returns `None` for anything that is not an MLS 1.0 `PrivateMessage`.
    pub fn parse(message: &[u8]) -> Option<Header> {
        const MLS_10: [u8; 2] = [0, 1];
        const PRIVATE_MESSAGE: [u8; 2] = [0, 2];
        let rest = message.strip_prefix(&MLS_10)?.strip_prefix(&PRIVATE_MESSAGE)?;
        let (group_id, rest) = split_vector(rest)?;
        let (round, rest) = rest.split_first_chunk::<8>()?;
        let content = match rest.first()? {
            1 => ContentType::Application,
            2 => ContentType::Proposal,
            3 => ContentType::Commit,
            _ => return None,
        };
        Some(Header {
            group_id: group_id.to_vec(),
            round: u64::from_be_bytes(*round),
            content,
        })
    }
}

/// Splits off a vector with a variable-size length prefix (RFC 9420, section 2.1.2).
fn split_vector(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let first = *bytes.first()?;
    let size = match first >> 6 {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => return None,
    };
    let (prefix, rest) = bytes.split_at_checked(size)?;
    let len = prefix[1..]
        .iter()
        .fold(usize::from(first & 0x3f), |n, b| (n << 8) | usize::from(*b));
    rest.split_at_checked(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_private_message_header() {
        let mut m = vec![0, 1, 0, 2, 3, 7, 8, 9];
        m.extend(513u64.to_be_bytes());
        m.push(3);
        let header = Header {
            group_id: vec![7, 8, 9],
            round: 513,
            content: ContentType::Commit,
        };
        assert_eq!(Header::parse(&m), Some(header));
        for len in 0..m.len() {
            assert_eq!(Header::parse(&m[..len]), None, "cut to {len}");
        }
    }

    #[test]
    fn reads_a_two_byte_length() {
        let mut m = vec![0, 1, 0, 2, 0x40, 64];
        m.extend([5; 64]);
        m.extend(1u64.to_be_bytes());
        m.push(1);
        assert_eq!(Header::parse(&m).unwrap().group_id, vec![5; 64]);
    }

    #[test]
    fn rejects_other_messages() {
        let tail = [&[1, 7][..], &1u64.to_be_bytes(), &[1]].concat();
        let with = |start: [u8; 4]| Header::parse(&[&start[..], &tail].concat());
        assert!(with([0, 1, 0, 2]).is_some());
        assert_eq!(with([0, 2, 0, 2]), None, "other version");
        assert_eq!(with([0, 1, 0, 1]), None, "public message");
        assert_eq!(with([0, 1, 0, 3]), None, "welcome");
    }
}
