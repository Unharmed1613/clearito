//! The narrow interface between clearito and an MLS library.
//!
//! Every call works inside the caller's transaction and keeps no state in memory. Rolling the
//! transaction back therefore undoes everything, including used-up message keys. Callers must roll
//! back when a call returns an error.

use std::fmt;

use rusqlite::{Connection, Transaction};
use zeroize::Zeroizing;

#[cfg(feature = "contract")]
pub mod contract;
mod header;
mod record;

pub use clearito_wire::{AccountId, DeviceId};
pub use header::{ContentType, Header};
pub use record::{DeviceRecord, EnvelopeKey, Peer};

/// A private key, wiped from memory after use, and its public key.
pub type KeyPair = (Zeroizing<Vec<u8>>, Vec<u8>);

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
    /// Creates the account key and the device key and returns the encoded [`DeviceRecord`].
    fn create_identity(
        &self,
        tx: &Transaction,
        account: &AccountId,
        device: &DeviceId,
    ) -> Result<Vec<u8>, MlsError>;
    /// Forgets the keys from `create_identity`, for a registration that was never completed.
    fn delete_identity(&self, tx: &Transaction) -> Result<(), MlsError>;
    fn key_packages(
        &self,
        tx: &Transaction,
        count: usize,
        last_resort: bool,
    ) -> Result<Vec<Vec<u8>>, MlsError>;
    /// Returns the welcome for the other device. `record` has to vouch for the key package.
    fn start_chat(
        &self,
        tx: &Transaction,
        chat: &ChatId,
        record: &[u8],
        key_package: &[u8],
    ) -> Result<(Vec<u8>, Peer), MlsError>;
    /// `record` has to vouch for the device that sent the welcome.
    fn join_chat(&self, tx: &Transaction, welcome: &[u8], record: &[u8]) -> Result<(ChatId, Peer), MlsError>;
    fn encrypt(&self, tx: &Transaction, chat: &ChatId, plaintext: &[u8]) -> Result<Vec<u8>, MlsError>;
    fn decrypt(&self, tx: &Transaction, chat: &ChatId, message: &[u8]) -> Result<Decrypted, MlsError>;
    /// Returns the commit. The own state moves on to the next round at once.
    fn renew(&self, tx: &Transaction, chat: &ChatId) -> Result<Vec<u8>, MlsError>;
    fn apply_renewal(&self, tx: &Transaction, chat: &ChatId, commit: &[u8]) -> Result<(), MlsError>;
    fn forget_previous_round(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError>;
    fn round(&self, tx: &Transaction, chat: &ChatId) -> Result<u64, MlsError>;
    fn delete_chat(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError>;

    /// New keys for envelopes. The caller stores them.
    fn envelope_keys(&self) -> Result<KeyPair, MlsError>;
    /// Returns the encoded [`EnvelopeKey`] of this device, signed with the account key.
    fn sign_envelope_key(&self, tx: &Transaction, public: &[u8]) -> Result<Vec<u8>, MlsError>;
    /// Returns the public key if the account key of `peer` vouches for it and it belongs to this device.
    fn verify_envelope_key(&self, key: &[u8], peer: &Peer) -> Result<Vec<u8>, MlsError>;
    /// Checks a [`DeviceRecord`] on its own, without a key package or a welcome.
    fn verify_record(&self, record: &[u8]) -> Result<Peer, MlsError>;
    /// Encrypts with HPKE (RFC 9180, base mode). Proves nothing about the sender.
    fn seal(&self, public: &[u8], info: &[u8], text: &[u8]) -> Result<Vec<u8>, MlsError>;
    fn open(&self, private: &[u8], info: &[u8], sealed: &[u8]) -> Result<Vec<u8>, MlsError>;
}
