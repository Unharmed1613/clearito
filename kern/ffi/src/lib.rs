//! Kotlin bindings for the core. Ids are hexadecimal text.

use std::fmt::Display;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use clearito_chat::{ChatEngine, ChatError};
use clearito_mls_api::MlsEngine;

uniffi::setup_scaffolding!();

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum KernError {
    /// The database did not work, for example because the disk is full. The same call can succeed later.
    Temporary(String),
    /// Trying again gives the same result.
    Failed(String),
}

impl Display for KernError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (KernError::Temporary(text) | KernError::Failed(text)) = self;
        f.write_str(text)
    }
}

impl std::error::Error for KernError {}

fn failed(e: impl Display) -> KernError {
    KernError::Failed(e.to_string())
}

impl From<ChatError> for KernError {
    fn from(e: ChatError) -> Self {
        match e.is_temporary() {
            true => KernError::Temporary(e.to_string()),
            false => failed(e),
        }
    }
}

#[derive(uniffi::Record)]
pub struct StoredMessage {
    pub id: String,
    pub mine: bool,
    pub text: String,
}

#[derive(uniffi::Enum)]
pub enum Event {
    Joined { chat: String },
    Message { chat: String, id: String, text: String },
    Duplicate,
    SendNow { chat: String, packet: Vec<u8> },
}

impl From<clearito_chat::Event> for Event {
    fn from(event: clearito_chat::Event) -> Self {
        use clearito_chat::Event as E;
        match event {
            E::Joined { chat } => Event::Joined { chat: hex(&chat) },
            E::Message { chat, id, text } => Event::Message {
                chat: hex(&chat),
                id: hex(&id),
                text,
            },
            E::Duplicate => Event::Duplicate,
            E::SendNow { chat, packet } => Event::SendNow {
                chat: hex(&chat),
                packet,
            },
        }
    }
}

fn hex(bytes: &[u8; 16]) -> String {
    format!("{:032x}", u128::from_be_bytes(*bytes))
}

fn unhex(text: &str) -> Result<[u8; 16], KernError> {
    if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(failed("not an id"));
    }
    Ok(u128::from_str_radix(text, 16).map_err(failed)?.to_be_bytes())
}

fn library(name: &str) -> Result<Box<dyn MlsEngine>, KernError> {
    match name {
        #[cfg(feature = "openmls")]
        "openmls-0020" => Ok(Box::new(clearito_mls_openmls::OpenMlsEngine::new_0020())),
        #[cfg(feature = "openmls")]
        "openmls-0011" => Ok(Box::new(clearito_mls_openmls::OpenMlsEngine::new_0011())),
        #[cfg(feature = "mls-rs")]
        "mls-rs" => Ok(Box::new(clearito_mls_rs_engine::MlsRsEngine::new())),
        _ => Err(failed(format!("unknown library {name}"))),
    }
}

#[derive(uniffi::Object)]
pub struct TestChat(Mutex<ChatEngine>);

impl TestChat {
    fn engine(&self) -> MutexGuard<'_, ChatEngine> {
        // The engine keeps no state in memory that a panic could have left half done.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[uniffi::export]
impl TestChat {
    /// Each library gets its own database in `dir`.
    #[uniffi::constructor]
    pub fn open(dir: String, key: Vec<u8>, engine: String) -> Result<Self, KernError> {
        let key = key.try_into().map_err(|_| failed("the key needs 32 bytes"))?;
        let path = Path::new(&dir).join(format!("{engine}.db"));
        Ok(Self(Mutex::new(ChatEngine::open(
            &path,
            &key,
            library(&engine)?,
        )?)))
    }

    pub fn device_id(&self) -> String {
        hex(&self.engine().device_id())
    }

    pub fn key_packages(&self, count: u32, last_resort: bool) -> Result<Vec<Vec<u8>>, KernError> {
        Ok(self.engine().key_packages(count as usize, last_resort)?)
    }

    pub fn start(&self, peer_key_package: Vec<u8>) -> Result<String, KernError> {
        Ok(hex(&self.engine().start(&peer_key_package)?))
    }

    pub fn send(&self, chat: String, text: String) -> Result<Vec<u8>, KernError> {
        Ok(self.engine().send(&unhex(&chat)?, &text)?)
    }

    pub fn receive(&self, packet: Vec<u8>) -> Result<Vec<Event>, KernError> {
        let events = self.engine().receive(&packet)?;
        Ok(events.into_iter().map(Event::from).collect())
    }

    pub fn history(&self, chat: String) -> Result<Vec<StoredMessage>, KernError> {
        let messages = self.engine().history(&unhex(&chat)?)?;
        Ok(messages
            .into_iter()
            .map(|m| StoredMessage {
                id: hex(&m.id),
                mine: m.mine,
                text: m.text,
            })
            .collect())
    }

    pub fn round(&self, chat: String) -> Result<u64, KernError> {
        Ok(self.engine().round(&unhex(&chat)?)?)
    }
}

/// Measures one library with temporary databases in `dir`. Takes a while.
#[uniffi::export]
pub fn measure(dir: String, engine: String, runs: u32) -> Result<String, KernError> {
    clearito_measure::measure(&*library(&engine)?, Path::new(&dir), runs.max(1) as usize).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_survive_conversion() {
        let id = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255];
        assert_eq!(unhex(&hex(&id)).unwrap(), id);
        for bad in [
            "",
            "00",
            "+0000000000000000000000000000001",
            &"g".repeat(32),
            &"0".repeat(33),
        ] {
            assert!(unhex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_library_chats_through_the_bindings() {
        for name in ["openmls-0020", "openmls-0011", "mls-rs"] {
            let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let open = |dir: &tempfile::TempDir| {
                TestChat::open(dir.path().to_str().unwrap().into(), vec![1; 32], name.into()).unwrap()
            };
            let (a, b) = (open(&dir_a), open(&dir_b));
            let package = b.key_packages(1, false).unwrap().remove(0);
            let chat = a.start(package).unwrap();
            let events = b.receive(a.send(chat.clone(), "hi".into()).unwrap()).unwrap();
            assert!(
                matches!(&events[..], [Event::Joined { .. }, Event::Message { text, .. }] if text == "hi")
            );
            assert_eq!(b.history(chat.clone()).unwrap().len(), 1);
            assert_eq!(a.round(chat.clone()).unwrap(), b.round(chat).unwrap());
        }
    }

    /// The app may only delete a packet from the server if trying again is pointless.
    #[test]
    fn only_temporary_errors_are_worth_another_try() {
        let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let open = |dir: &tempfile::TempDir| {
            TestChat::open(
                dir.path().to_str().unwrap().into(),
                vec![1; 32],
                "openmls-0011".into(),
            )
            .unwrap()
        };
        let (a, b) = (open(&dir_a), open(&dir_b));
        let chat = a.start(b.key_packages(1, false).unwrap().remove(0)).unwrap();
        let packet = a.send(chat.clone(), "kept".into()).unwrap();

        let other = clearito_chat::db::open(&dir_b.path().join("openmls-0011.db"), &[1; 32]).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(matches!(b.receive(packet.clone()), Err(KernError::Temporary(_))));
        other.execute_batch("ROLLBACK").unwrap();
        b.receive(packet).unwrap();
        assert_eq!(b.history(chat).unwrap()[0].text, "kept");

        assert!(matches!(b.receive(vec![1, 2, 3]), Err(KernError::Failed(_))));
    }

    #[test]
    fn measures_every_library() {
        for name in ["openmls-0020", "openmls-0011", "mls-rs"] {
            let dir = tempfile::tempdir().unwrap();
            let table = measure(dir.path().to_str().unwrap().into(), name.into(), 2).unwrap();
            assert!(
                table.contains(name) && table.contains("| apply renewal |"),
                "{table}"
            );
        }
    }
}
