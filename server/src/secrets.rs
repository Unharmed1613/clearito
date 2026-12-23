//! Keys that must never be stored next to the data they protect.

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::StartError;

/// Checksum of a phone number, only computable with the key.
pub(crate) type NumberHash = [u8; 32];

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Secrets {
    number_key: [u8; 32],
    pub(crate) pin_key: [u8; 32],
}

impl Secrets {
    /// Writes new keys. Losing them makes every account unreachable, so it never overwrites a file.
    pub fn create(file: &Path) -> Result<(), StartError> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut text = Zeroizing::new(String::with_capacity(160));
        for name in ["number_key", "pin_key"] {
            let mut key = Zeroizing::new([0; 32]);
            getrandom::fill(&mut *key).expect("the operating system provides randomness");
            write!(text, "{name}=").expect("writing to a string cannot fail");
            for byte in *key {
                write!(text, "{byte:02x}").expect("writing to a string cannot fail");
            }
            text.push('\n');
        }
        let mut file = options
            .open(file)
            .map_err(|e| StartError::Secrets(e.to_string()))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| StartError::Secrets(e.to_string()))
    }

    pub fn load(file: &Path) -> Result<Secrets, StartError> {
        let text = std::fs::read_to_string(file).map_err(|e| StartError::Secrets(e.to_string()))?;
        let text = Zeroizing::new(text);
        let key = |name: &str| {
            text.lines()
                .find_map(|line| parse(line.strip_prefix(name)?.strip_prefix('=')?))
                .ok_or_else(|| StartError::Secrets(format!("{name} is missing or damaged")))
        };
        Ok(Secrets {
            number_key: key("number_key")?,
            pin_key: key("pin_key")?,
        })
    }

    pub(crate) fn number_hash(&self, number: &str) -> NumberHash {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.number_key).expect("any length works");
        mac.update(number.as_bytes());
        mac.finalize().into_bytes().into()
    }
}

fn parse(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secrets");
        Secrets::create(&file).unwrap();
        let first = std::fs::read(&file).unwrap();
        assert!(Secrets::create(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), first);
        Secrets::load(&file).unwrap();

        let other = dir.path().join("other");
        Secrets::create(&other).unwrap();
        assert_ne!(std::fs::read(&other).unwrap(), first);
    }

    #[test]
    fn missing_file_stops_the_server() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Secrets::load(&dir.path().join("secrets")).is_err());
    }

    #[test]
    fn short_key_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secrets");
        Secrets::create(&file).unwrap();
        let good = std::fs::read_to_string(&file).unwrap();
        let first_line = good.lines().next().unwrap();
        for bad in [
            good.trim_end()[..good.trim_end().len() - 2].to_owned(),
            first_line.to_owned(),
            format!("{first_line}\n{first_line}\n"),
            String::new(),
        ] {
            std::fs::write(&file, bad).unwrap();
            assert!(Secrets::load(&file).is_err());
        }
    }
}
