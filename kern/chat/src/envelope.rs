//! The outermost layer: hides from the server and from other listeners who sends what.
//!
//! Layout: version (1 byte), then the output of HPKE (1120 bytes) and the encrypted packet. Before
//! sealing, the packet is padded with 0x80 and zeros, so that only four sizes exist. Nobody proves
//! anything with an envelope: who wrote a message is decided by MLS alone, see
//! docs/adr/0005-envelope.md.

use clearito_mls_api::{DeviceId, MlsEngine, MlsError};
use zeroize::Zeroizing;

use crate::{ChatError, PacketError};

const VERSION: u8 = 1;
const END: u8 = 0x80;
/// Version, HPKE output, authentication tag and the end of the packet.
const OVERHEAD: usize = 1 + 1120 + 16 + 1;

pub use clearito_wire::ENVELOPE_SIZES as SIZES;

fn info(device: &DeviceId) -> Vec<u8> {
    [b"clearito envelope v1\0", &device[..]].concat()
}

pub fn wrap(mls: &dyn MlsEngine, to: &DeviceId, public: &[u8], packet: &[u8]) -> Result<Vec<u8>, ChatError> {
    let size = SIZES.iter().find(|size| packet.len() + OVERHEAD <= **size);
    let size = size.ok_or(PacketError::TooLarge)?;
    let mut padded = Vec::with_capacity(size - OVERHEAD + 1);
    padded.extend(packet);
    padded.push(END);
    padded.resize(size - OVERHEAD + 1, 0);
    let mut envelope = vec![VERSION];
    envelope.extend(mls.seal(public, &info(to), &padded)?);
    Ok(envelope)
}

/// Tries every own private key, the current one first.
pub fn unwrap(
    mls: &dyn MlsEngine,
    own: &DeviceId,
    privates: &[Zeroizing<Vec<u8>>],
    envelope: &[u8],
) -> Result<Vec<u8>, ChatError> {
    let (&version, sealed) = envelope.split_first().ok_or(PacketError::Malformed)?;
    if version != VERSION {
        return Err(PacketError::UnknownVersion(version).into());
    }
    let info = info(own);
    let opened = privates.iter().find_map(|key| mls.open(key, &info, sealed).ok());
    let mut packet = opened.ok_or(MlsError::Undecryptable)?;
    let end = packet.iter().rposition(|b| *b != 0);
    let end = end.filter(|i| packet[*i] == END).ok_or(PacketError::Malformed)?;
    packet.truncate(end);
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use clearito_mls_openmls::OpenMlsEngine;

    use super::*;
    use crate::PacketError;

    const TO: DeviceId = [4; 16];

    fn engines() -> [OpenMlsEngine; 2] {
        [OpenMlsEngine::new_0020(), OpenMlsEngine::new_0011()]
    }

    #[test]
    fn sizes_are_fixed() {
        for mls in engines() {
            let (private, public) = mls.envelope_keys().unwrap();
            for (packet, envelope) in [
                (0, 4096),
                (1, 4096),
                (2655, 4096),
                (2958, 4096),
                (2959, 8192),
                (28_831, 32_768),
                (31_630, 32_768),
            ] {
                let packet = vec![0; packet];
                let sealed = wrap(&mls, &TO, &public, &packet).unwrap();
                assert_eq!(sealed.len(), envelope, "{}", packet.len());
                assert_eq!(
                    unwrap(&mls, &TO, std::slice::from_ref(&private), &sealed).unwrap(),
                    packet
                );
            }
        }
    }

    #[test]
    fn too_large_is_refused() {
        for mls in engines() {
            let (_, public) = mls.envelope_keys().unwrap();
            let result = wrap(&mls, &TO, &public, &vec![0; 31_631]);
            assert!(matches!(result, Err(ChatError::Packet(PacketError::TooLarge))));
        }
    }

    #[test]
    fn previous_key_still_opens() {
        for mls in engines() {
            let (old, old_public) = mls.envelope_keys().unwrap();
            let (new, _) = mls.envelope_keys().unwrap();
            let sealed = wrap(&mls, &TO, &old_public, b"late").unwrap();
            assert!(unwrap(&mls, &TO, std::slice::from_ref(&new), &sealed).is_err());
            assert_eq!(unwrap(&mls, &TO, &[new, old], &sealed).unwrap(), b"late");
        }
    }

    #[test]
    fn envelope_for_another_device_fails() {
        for mls in engines() {
            let (private, public) = mls.envelope_keys().unwrap();
            let sealed = wrap(&mls, &TO, &public, b"x").unwrap();
            assert!(unwrap(&mls, &[5; 16], std::slice::from_ref(&private), &sealed).is_err());
            let newer = [&[2], &sealed[1..]].concat();
            let result = unwrap(&mls, &TO, &[private], &newer);
            assert!(matches!(
                result,
                Err(ChatError::Packet(PacketError::UnknownVersion(2)))
            ));
        }
    }

    #[test]
    fn padding_is_checked() {
        for mls in engines() {
            let (private, public) = mls.envelope_keys().unwrap();
            for padded in [&[][..], &[0; 9], &[1, 0x80, 0, 1], &[0x81, 0]] {
                let sealed = mls.seal(&public, &info(&TO), padded).unwrap();
                let envelope = [&[VERSION][..], &sealed].concat();
                let result = unwrap(&mls, &TO, std::slice::from_ref(&private), &envelope);
                assert!(
                    matches!(result, Err(ChatError::Packet(PacketError::Malformed))),
                    "{padded:?}"
                );
            }
        }
    }
}
