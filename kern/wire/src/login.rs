use crate::{AccountId, DeviceId};

/// Exactly these bytes are signed to log in.
pub fn login_message(account: &AccountId, device: &DeviceId, nonce: &[u8; 32]) -> Vec<u8> {
    [b"clearito login v1\0", &account[..], device, nonce].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_message_is_fixed() {
        let mut expected = b"clearito login v1\0".to_vec();
        expected.extend([1; 16]);
        expected.extend([2; 16]);
        expected.extend([3; 32]);
        assert_eq!(login_message(&[1; 16], &[2; 16], &[3; 32]), expected);
    }
}
