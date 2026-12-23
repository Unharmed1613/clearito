//! The narrow interface between clearito and an MLS library.
//!
//! Every call works inside the caller's transaction and keeps no state in memory. Rolling the
//! transaction back therefore undoes everything, including used-up message keys. Callers must roll
//! back when a call returns an error.

use std::fmt;

use rusqlite::{Connection, Transaction};

#[cfg(feature = "contract")]
pub mod contract;
mod header;

pub use header::{ContentType, Header};

/// Doubles as the MLS group id.
pub type ChatId = [u8; 16];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decrypted {
    pub plaintext: Vec<u8>,
    /// The round the message was sent in, not necessarily the current one.
    pub round: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MlsError {
    UnknownChat,
    /// Damaged, forged, or the keys for it are gone.
    Undecryptable,
    /// The key for this message was already used, so it is a replay.
    AlreadyUsed,
    /// Well-formed at first glance, but not allowed here.
    Invalid(String),
    Storage(String),
}

impl fmt::Display for MlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MlsError::UnknownChat => f.write_str("unknown chat"),
            MlsError::Undecryptable => f.write_str("message cannot be decrypted"),
            MlsError::AlreadyUsed => f.write_str("message was already decrypted"),
            MlsError::Invalid(what) => write!(f, "invalid input: {what}"),
            MlsError::Storage(what) => write!(f, "storage error: {what}"),
        }
    }
}

impl std::error::Error for MlsError {}

impl From<rusqlite::Error> for MlsError {
    fn from(e: rusqlite::Error) -> Self {
        MlsError::Storage(e.to_string())
    }
}

pub trait MlsEngine: Send + Sync {
    /// Library and cipher suite.
    fn name(&self) -> &'static str;
    fn migrate(&self, db: &mut Connection) -> Result<(), MlsError>;
    fn create_identity(&self, tx: &Transaction, device: &[u8; 16]) -> Result<(), MlsError>;
    fn key_packages(
        &self,
        tx: &Transaction,
        count: usize,
        last_resort: bool,
    ) -> Result<Vec<Vec<u8>>, MlsError>;
    /// Returns the welcome for the other device.
    fn start_chat(
        &self,
        tx: &Transaction,
        chat: &ChatId,
        peer_key_package: &[u8],
    ) -> Result<Vec<u8>, MlsError>;
    fn join_chat(&self, tx: &Transaction, welcome: &[u8]) -> Result<ChatId, MlsError>;
    fn encrypt(&self, tx: &Transaction, chat: &ChatId, plaintext: &[u8]) -> Result<Vec<u8>, MlsError>;
    fn decrypt(&self, tx: &Transaction, chat: &ChatId, message: &[u8]) -> Result<Decrypted, MlsError>;
    /// Returns the commit. The own state moves on to the next round at once.
    fn renew(&self, tx: &Transaction, chat: &ChatId) -> Result<Vec<u8>, MlsError>;
    fn apply_renewal(&self, tx: &Transaction, chat: &ChatId, commit: &[u8]) -> Result<(), MlsError>;
    fn forget_previous_round(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError>;
    fn round(&self, tx: &Transaction, chat: &ChatId) -> Result<u64, MlsError>;
    fn delete_chat(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError>;
}
