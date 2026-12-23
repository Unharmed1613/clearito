//! Kotlin bindings for the core. Ids are hexadecimal text.

use std::fmt::Display;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use clearito_chat::{ChatEngine, ChatError};
use clearito_mls_openmls::OpenMlsEngine;
use clearito_wire::api::{from_hex, to_hex};

uniffi::setup_scaffolding!();

const DATABASE: &str = "clearito.db";

/// The cipher suite of every chat. Changing it makes existing databases unreadable.
fn new_engine() -> OpenMlsEngine {
    OpenMlsEngine::new_0020()
}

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

fn hex(id: &[u8; 16]) -> String {
    to_hex(id)
}

fn unhex(text: &str) -> Result<[u8; 16], KernError> {
    from_hex(text).ok_or_else(|| failed("not an id"))
}

/// One per process. Holds the account, the chats and every private key.
#[derive(uniffi::Object)]
pub struct Core(Mutex<ChatEngine>);

impl Core {
    fn engine(&self) -> MutexGuard<'_, ChatEngine> {
        // The engine keeps no state in memory that a panic could have left half done.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AccountState {
    None,
    /// Keys exist, but the server has not confirmed them.
    Pending,
    Active,
    /// Another phone uses the account now.
    Replaced,
    Deleted,
    /// The server does not know the account.
    Unknown,
}

macro_rules! same_states {
    ($($state:ident)*) => {
        impl From<clearito_chat::AccountState> for AccountState {
            fn from(state: clearito_chat::AccountState) -> Self {
                match state { $(clearito_chat::AccountState::$state => AccountState::$state,)* }
            }
        }
        impl From<AccountState> for clearito_chat::AccountState {
            fn from(state: AccountState) -> Self {
                match state { $(AccountState::$state => clearito_chat::AccountState::$state,)* }
            }
        }
    };
}
same_states! { None Pending Active Replaced Deleted Unknown }

/// What the server gets to know when an account is created or recovered.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Registration {
    pub account: String,
    pub device: String,
    pub login_key: Vec<u8>,
    pub record: Vec<u8>,
}

impl From<clearito_chat::Registration> for Registration {
    fn from(r: clearito_chat::Registration) -> Self {
        Registration {
            account: hex(&r.account),
            device: hex(&r.device),
            login_key: r.login_key.into(),
            record: r.record,
        }
    }
}

/// The other side of a chat.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Peer {
    pub account: String,
    pub device: String,
    pub account_key: Vec<u8>,
}

#[uniffi::export]
impl Core {
    /// Opens or creates the database in `dir`. `key` has 32 bytes.
    #[uniffi::constructor]
    pub fn open(dir: String, key: Vec<u8>) -> Result<Self, KernError> {
        let key = key.try_into().map_err(|_| failed("the key needs 32 bytes"))?;
        let path = Path::new(&dir).join(DATABASE);
        Ok(Self(Mutex::new(ChatEngine::open(
            &path,
            &key,
            Box::new(new_engine()),
        )?)))
    }

    pub fn account_state(&self) -> Result<AccountState, KernError> {
        Ok(self.engine().account_state()?.into())
    }

    /// Creates new keys, for a new account or for `existing` after a recovery.
    pub fn prepare_account(&self, existing: Option<String>) -> Result<Registration, KernError> {
        let existing = existing.map(|id| unhex(&id)).transpose()?;
        Ok(self.engine().prepare_account(existing)?.into())
    }

    pub fn registration(&self) -> Result<Registration, KernError> {
        Ok(self.engine().registration()?.into())
    }

    pub fn set_account_state(&self, state: AccountState) -> Result<(), KernError> {
        Ok(self.engine().set_account_state(state.into())?)
    }

    pub fn sign_login(&self, nonce: Vec<u8>) -> Result<Vec<u8>, KernError> {
        let nonce = nonce.try_into().map_err(|_| failed("the nonce needs 32 bytes"))?;
        Ok(self.engine().sign_login(&nonce)?.into())
    }

    /// Returns the name as it was stored, without invisible characters.
    pub fn set_name(&self, name: String) -> Result<String, KernError> {
        Ok(self.engine().set_name(&name)?)
    }

    pub fn name(&self) -> Result<Option<String>, KernError> {
        Ok(self.engine().name()?)
    }

    pub fn last_resort_due(&self, now: i64) -> Result<bool, KernError> {
        Ok(self.engine().last_resort_due(now)?)
    }

    pub fn last_resort_uploaded(&self, now: i64) -> Result<(), KernError> {
        Ok(self.engine().last_resort_uploaded(now)?)
    }

    /// Whether the user has decided if others may find the account by its number.
    pub fn findable_answered(&self) -> Result<bool, KernError> {
        Ok(self.engine().findable_answered()?)
    }

    pub fn set_findable_answered(&self) -> Result<(), KernError> {
        Ok(self.engine().set_findable_answered()?)
    }

    pub fn key_packages(&self, count: u32, last_resort: bool) -> Result<Vec<Vec<u8>>, KernError> {
        Ok(self.engine().key_packages(count as usize, last_resort)?)
    }

    /// `record` and `key_package` as the server handed them out.
    pub fn start(&self, record: Vec<u8>, key_package: Vec<u8>) -> Result<String, KernError> {
        Ok(hex(&self.engine().start(&record, &key_package)?))
    }

    pub fn peer(&self, chat: String) -> Result<Peer, KernError> {
        let peer = self.engine().peer(&unhex(&chat)?)?;
        Ok(Peer {
            account: hex(&peer.account),
            device: hex(&peer.device),
            account_key: peer.account_key,
        })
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

/// The number in the form the server expects, or nothing if it is not a German mobile number.
#[uniffi::export]
pub fn german_mobile(input: String) -> Option<String> {
    clearito_wire::german_mobile(&input)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Error)]
pub enum NameError {
    Empty,
    TooLong,
}

impl Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for NameError {}

/// The name without invisible characters, as it would be stored.
#[uniffi::export]
pub fn clean_name(input: String) -> Result<String, NameError> {
    clearito_wire::clean_name(&input).map_err(|e| match e {
        clearito_wire::NameError::Empty => NameError::Empty,
        clearito_wire::NameError::TooLong => NameError::TooLong,
    })
}

/// When the account is deleted if the app is not opened again after `now`.
#[uniffi::export]
pub fn deletion_time_from(now: i64) -> i64 {
    clearito_wire::deletion_time(clearito_wire::month_of(now))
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

    fn open(dir: &tempfile::TempDir) -> Core {
        let core = Core::open(dir.path().to_str().unwrap().into(), vec![1; 32]).unwrap();
        core.prepare_account(None).unwrap();
        core.set_account_state(AccountState::Active).unwrap();
        core
    }

    fn start(a: &Core, b: &Core) -> String {
        let package = b.key_packages(1, false).unwrap().remove(0);
        a.start(b.registration().unwrap().record, package).unwrap()
    }

    #[test]
    fn chats_through_the_bindings() {
        let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (open(&dir_a), open(&dir_b));
        let chat = start(&a, &b);
        let events = b.receive(a.send(chat.clone(), "hi".into()).unwrap()).unwrap();
        assert!(matches!(&events[..], [Event::Joined { .. }, Event::Message { text, .. }] if text == "hi"));
        assert_eq!(b.history(chat.clone()).unwrap().len(), 1);
        let peer = b.peer(chat.clone()).unwrap();
        assert_eq!(peer.account, a.registration().unwrap().account);
        assert_eq!(a.round(chat.clone()).unwrap(), b.round(chat).unwrap());
    }

    /// The app may only delete a packet from the server if trying again is pointless.
    #[test]
    fn only_temporary_errors_are_worth_another_try() {
        let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (open(&dir_a), open(&dir_b));
        let chat = start(&a, &b);
        let packet = a.send(chat.clone(), "kept".into()).unwrap();

        let other = clearito_chat::db::open(&dir_b.path().join(DATABASE), &[1; 32]).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(matches!(b.receive(packet.clone()), Err(KernError::Temporary(_))));
        other.execute_batch("ROLLBACK").unwrap();
        b.receive(packet).unwrap();
        assert_eq!(b.history(chat).unwrap()[0].text, "kept");

        assert!(matches!(b.receive(vec![1, 2, 3]), Err(KernError::Failed(_))));
    }
}
