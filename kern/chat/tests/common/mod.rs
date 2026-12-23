use std::path::PathBuf;

use clearito_chat::{ChatEngine, Event};
use clearito_mls_api::{ChatId, MlsEngine};
use tempfile::TempDir;

pub type Make = fn() -> Box<dyn MlsEngine>;

pub const KEY: [u8; 32] = [5; 32];

pub struct Phone {
    pub dir: TempDir,
    pub chat: ChatEngine,
}

impl Phone {
    pub fn new(make: Make) -> Phone {
        let dir = tempfile::tempdir().unwrap();
        let chat = ChatEngine::open(&dir.path().join("c.db"), &KEY, make()).unwrap();
        Phone { dir, chat }
    }

    #[allow(dead_code)]
    pub fn path(&self) -> PathBuf {
        self.dir.path().join("c.db")
    }

    pub fn texts(&self, chat: &ChatId) -> Vec<String> {
        self.chat
            .history(chat)
            .unwrap()
            .into_iter()
            .map(|m| m.text)
            .collect()
    }

    /// Receives a packet that must contain this new, readable message.
    pub fn reads(&mut self, packet: &[u8], text: &str) -> Vec<Event> {
        let events = self.chat.receive(packet).unwrap();
        let found = events
            .iter()
            .any(|e| matches!(e, Event::Message { text: t, .. } if t == text));
        assert!(found, "{text:?} not in {events:?}");
        events
    }
}

/// A has started a chat with B, but B has not received anything yet.
pub fn started(make: Make) -> (Phone, Phone, ChatId) {
    let (mut a, mut b) = (Phone::new(make), Phone::new(make));
    let package = b.chat.key_packages(1, false).unwrap().remove(0);
    let id = a.chat.start(&package).unwrap();
    (a, b, id)
}

/// Both sides have read a message from the other.
#[allow(dead_code)]
pub fn connected(make: Make) -> (Phone, Phone, ChatId) {
    let (mut a, mut b, id) = started(make);
    let p = a.chat.send(&id, "hello").unwrap();
    b.reads(&p, "hello");
    let p = b.chat.send(&id, "hi").unwrap();
    a.reads(&p, "hi");
    (a, b, id)
}

/// Declares the tests once per library and cipher suite.
#[macro_export]
macro_rules! for_all_libraries {
    ($($name:ident)*) => {
        mod openmls_0020 {
            $(#[test] fn $name() {
                super::$name(|| Box::new(clearito_mls_openmls::OpenMlsEngine::new_0020()));
            })*
        }
        mod openmls_0011 {
            $(#[test] fn $name() {
                super::$name(|| Box::new(clearito_mls_openmls::OpenMlsEngine::new_0011()));
            })*
        }
        mod mls_rs {
            $(#[test] fn $name() {
                super::$name(|| Box::new(clearito_mls_rs_engine::MlsRsEngine::new()));
            })*
        }
    };
}
