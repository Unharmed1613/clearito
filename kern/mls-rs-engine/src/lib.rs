//! mls-rs behind [`MlsEngine`].

mod storage;

use std::fmt::Display;

use clearito_mls_api::{ChatId, ContentType, Decrypted, Header, MlsEngine, MlsError};
use mls_rs::client_builder::MlsConfig;
use mls_rs::error::MlsError as LibraryError;
use mls_rs::group::{CommitEffect, ReceivedMessage};
use mls_rs::identity::SigningIdentity;
use mls_rs::identity::basic::{BasicCredential, BasicIdentityProvider};
use mls_rs::mls_rules::{CommitOptions, DefaultMlsRules, EncryptionOptions};
use mls_rs::{CipherSuite, CipherSuiteProvider, Client, CryptoProvider, Group, MlsMessage};
use mls_rs_core::crypto::SignatureSecretKey;
use mls_rs_crypto_awslc::AwsLcCryptoProvider;
use rusqlite::{Connection, Transaction};

use storage::Buffer;

/// ML-KEM-768 with X25519, AES-128 and Ed25519, under a number that mls-rs assigned itself.
const SUITE: CipherSuite = CipherSuite::ML_KEM_768_X25519;
/// Tolerated loss within one round, matching the longest queue the server keeps for a device.
const MAX_SKIPPED: u32 = 5000;

pub struct MlsRsEngine {
    crypto: AwsLcCryptoProvider,
}

impl Default for MlsRsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MlsRsEngine {
    pub fn new() -> Self {
        Self {
            crypto: AwsLcCryptoProvider::with_enabled_cipher_suites(vec![SUITE]),
        }
    }

    fn client(&self, tx: &Transaction, buffer: &Buffer) -> Result<Client<impl MlsConfig + use<>>, MlsError> {
        let (device, public, secret): (Vec<u8>, Vec<u8>, Vec<u8>) = tx.query_row(
            "SELECT device, public_key, secret_key FROM mlsrs_identity",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let identity = SigningIdentity::new(BasicCredential::new(device).into_credential(), public.into());
        let rules = DefaultMlsRules::new()
            .with_commit_options(CommitOptions::new().with_path_required(true))
            .with_encryption_options(EncryptionOptions::new(true, Default::default()))
            .with_max_ratchet_back_history(MAX_SKIPPED);
        Ok(Client::builder()
            .identity_provider(BasicIdentityProvider)
            .crypto_provider(self.crypto.clone())
            .group_state_storage(buffer.clone())
            .key_package_repo(buffer.clone())
            .mls_rules(rules)
            .signing_identity(identity, SignatureSecretKey::new(secret), SUITE)
            .build())
    }

    /// Loads the chat, lets `work` change it and writes it back. Nothing is written after an error.
    fn with_chat<T>(
        &self,
        tx: &Transaction,
        chat: &ChatId,
        work: impl FnOnce(&mut dyn Chat) -> Result<T, MlsError>,
    ) -> Result<T, MlsError> {
        let buffer = Buffer::default();
        buffer.load_chat(tx, chat)?;
        let mut group = self.client(tx, &buffer)?.load_group(chat).map_err(invalid)?;
        let out = work(&mut group)?;
        group.write_to_storage().map_err(invalid)?;
        buffer.flush_chat(tx, chat)?;
        Ok(out)
    }
}

/// Hides the unnameable configuration type of [`Group`].
trait Chat {
    fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, MlsError>;
    fn process(&mut self, bytes: &[u8], expected: ContentType) -> Result<(ReceivedMessage, u64), MlsError>;
    fn renew(&mut self) -> Result<Vec<u8>, MlsError>;
    fn round(&self) -> u64;
    /// Everyone but this device.
    fn others(&self) -> Vec<(u32, SigningIdentity)>;
}

impl<C: MlsConfig> Chat for Group<C> {
    fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, MlsError> {
        let message = self
            .encrypt_application_message(plaintext, Vec::new())
            .map_err(invalid)?;
        message.to_bytes().map_err(invalid)
    }

    fn process(&mut self, bytes: &[u8], expected: ContentType) -> Result<(ReceivedMessage, u64), MlsError> {
        let round = match Header::parse(bytes) {
            Some(header) if header.content == expected => header.round,
            Some(_) => return Err(MlsError::Invalid("unexpected content type".into())),
            None => return Err(MlsError::Undecryptable),
        };
        let message = MlsMessage::from_bytes(bytes).map_err(|_| MlsError::Undecryptable)?;
        let received = self.process_incoming_message(message).map_err(|e| match e {
            LibraryError::GroupStorageError(e) => MlsError::Storage(e.to_string()),
            _ => MlsError::Undecryptable,
        })?;
        Ok((received, round))
    }

    fn renew(&mut self) -> Result<Vec<u8>, MlsError> {
        let output = self.commit_builder().build().map_err(invalid)?;
        self.apply_pending_commit().map_err(invalid)?;
        output.commit_message.to_bytes().map_err(invalid)
    }

    fn round(&self) -> u64 {
        self.current_epoch()
    }

    fn others(&self) -> Vec<(u32, SigningIdentity)> {
        let own = self.current_member_index();
        let members = self.roster().members();
        members
            .into_iter()
            .filter(|m| m.index != own)
            .map(|m| (m.index, m.signing_identity))
            .collect()
    }
}

fn invalid(e: impl Display) -> MlsError {
    MlsError::Invalid(e.to_string())
}

fn exists(tx: &Transaction, chat: &ChatId) -> Result<bool, MlsError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM mlsrs_group WHERE chat = ?1)",
        [chat],
        |r| r.get(0),
    )?)
}

impl MlsEngine for MlsRsEngine {
    fn name(&self) -> &'static str {
        "mls-rs"
    }

    fn migrate(&self, db: &mut Connection) -> Result<(), MlsError> {
        Ok(db.execute_batch(storage::SCHEMA)?)
    }

    fn create_identity(&self, tx: &Transaction, device: &[u8; 16]) -> Result<(), MlsError> {
        let suite = self
            .crypto
            .cipher_suite_provider(SUITE)
            .ok_or_else(|| invalid("unknown cipher suite"))?;
        let (secret, public) = suite.signature_key_generate().map_err(invalid)?;
        tx.execute(
            "INSERT INTO mlsrs_identity (id, device, public_key, secret_key) VALUES (1, ?1, ?2, ?3)",
            (device, public.as_bytes(), secret.as_bytes()),
        )?;
        Ok(())
    }

    fn key_packages(
        &self,
        tx: &Transaction,
        count: usize,
        last_resort: bool,
    ) -> Result<Vec<Vec<u8>>, MlsError> {
        let buffer = Buffer::default();
        let client = self.client(tx, &buffer)?;
        let one = || {
            let package = client.generate_key_package_message(Default::default(), Default::default(), None);
            package.map_err(invalid)?.to_bytes().map_err(invalid)
        };
        let packages = (0..count).map(|_| one()).collect::<Result<_, _>>()?;
        buffer.flush_new_packages(tx, last_resort)?;
        Ok(packages)
    }

    fn start_chat(
        &self,
        tx: &Transaction,
        chat: &ChatId,
        peer_key_package: &[u8],
    ) -> Result<Vec<u8>, MlsError> {
        if exists(tx, chat)? {
            return Err(MlsError::Invalid("chat exists".into()));
        }
        let package = MlsMessage::from_bytes(peer_key_package).map_err(invalid)?;
        let buffer = Buffer::default();
        let client = self.client(tx, &buffer)?;
        let mut group = client
            .create_group_with_id(chat.to_vec(), Default::default(), Default::default(), None)
            .map_err(invalid)?;
        let output = group
            .commit_builder()
            .add_member(package)
            .map_err(invalid)?
            .build()
            .map_err(invalid)?;
        group.apply_pending_commit().map_err(invalid)?;
        group.write_to_storage().map_err(invalid)?;
        buffer.flush_chat(tx, chat)?;
        let [welcome] = output.welcome_messages.as_slice() else {
            return Err(MlsError::Invalid("expected one welcome".into()));
        };
        welcome.to_bytes().map_err(invalid)
    }

    fn join_chat(&self, tx: &Transaction, welcome: &[u8]) -> Result<ChatId, MlsError> {
        let welcome = MlsMessage::from_bytes(welcome).map_err(invalid)?;
        let buffer = Buffer::default();
        for id in welcome.welcome_key_package_references() {
            buffer.load_package(tx, id)?;
        }
        let client = self.client(tx, &buffer)?;
        let (mut group, _) = client.join_group(None, &welcome, None).map_err(invalid)?;
        let chat: ChatId = group
            .group_id()
            .try_into()
            .map_err(|_| MlsError::Invalid("group id has the wrong length".into()))?;
        if group.others().len() != 1 {
            return Err(MlsError::Invalid("a chat has two members".into()));
        }
        if exists(tx, &chat)? {
            return Err(MlsError::Invalid("chat exists".into()));
        }
        group.write_to_storage().map_err(invalid)?;
        buffer.flush_chat(tx, &chat)?;
        Ok(chat)
    }

    fn encrypt(&self, tx: &Transaction, chat: &ChatId, plaintext: &[u8]) -> Result<Vec<u8>, MlsError> {
        self.with_chat(tx, chat, |group| group.encrypt(plaintext))
    }

    fn decrypt(&self, tx: &Transaction, chat: &ChatId, message: &[u8]) -> Result<Decrypted, MlsError> {
        self.with_chat(tx, chat, |group| {
            match group.process(message, ContentType::Application)? {
                (ReceivedMessage::ApplicationMessage(m), round) => Ok(Decrypted {
                    plaintext: m.data().to_vec(),
                    round,
                }),
                _ => Err(MlsError::Invalid("not a message from the other side".into())),
            }
        })
    }

    fn renew(&self, tx: &Transaction, chat: &ChatId) -> Result<Vec<u8>, MlsError> {
        self.with_chat(tx, chat, |group| group.renew())
    }

    fn apply_renewal(&self, tx: &Transaction, chat: &ChatId, commit: &[u8]) -> Result<(), MlsError> {
        self.with_chat(tx, chat, |group| {
            let before = group.others();
            let (ReceivedMessage::Commit(commit), _) = group.process(commit, ContentType::Commit)? else {
                return Err(MlsError::Invalid("not a renewal".into()));
            };
            // A renewal replaces keys and nothing else: no members come or go, nobody changes identity.
            let CommitEffect::NewEpoch(epoch) = &commit.effect else {
                return Err(MlsError::Invalid("renewal ends the chat".into()));
            };
            if commit.is_external || !epoch.applied_proposals().is_empty() {
                return Err(MlsError::Invalid("renewal contains proposals".into()));
            }
            if group.others() != before {
                return Err(MlsError::Invalid("renewal changes the identity".into()));
            }
            Ok(())
        })
    }

    fn forget_previous_round(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        if !exists(tx, chat)? {
            return Err(MlsError::UnknownChat);
        }
        tx.execute("DELETE FROM mlsrs_epoch WHERE chat = ?1", [chat])?;
        Ok(())
    }

    fn round(&self, tx: &Transaction, chat: &ChatId) -> Result<u64, MlsError> {
        let buffer = Buffer::default();
        buffer.load_chat(tx, chat)?;
        Ok(self
            .client(tx, &buffer)?
            .load_group(chat)
            .map_err(invalid)?
            .round())
    }

    fn delete_chat(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        tx.execute("DELETE FROM mlsrs_epoch WHERE chat = ?1", [chat])?;
        match tx.execute("DELETE FROM mlsrs_group WHERE chat = ?1", [chat])? {
            0 => Err(MlsError::UnknownChat),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearito_mls_api::contract::{CHAT, Peer, pair};

    /// A modified app on the other side sends a commit that does more than renew keys.
    #[test]
    fn membership_changes_are_rejected() {
        let make = || Box::new(MlsRsEngine::new()) as Box<dyn MlsEngine>;
        let raw = MlsRsEngine::new();
        let third = Peer::new(&make, 3).package(false);
        for add in [true, false] {
            let (mut a, mut b) = pair(&make);
            let commit = a.tx(|_, tx| {
                let buffer = Buffer::default();
                buffer.load_chat(tx, &CHAT).unwrap();
                let mut group = raw.client(tx, &buffer).unwrap().load_group(&CHAT).unwrap();
                let other = group.others()[0].0;
                let builder = group.commit_builder();
                let builder = if add {
                    builder
                        .add_member(MlsMessage::from_bytes(&third).unwrap())
                        .unwrap()
                } else {
                    builder.remove_member(other).unwrap()
                };
                builder.build().unwrap().commit_message.to_bytes().unwrap()
            });
            let result = b.tx(|mls, tx| mls.apply_renewal(tx, &CHAT, &commit));
            assert!(
                matches!(result, Err(MlsError::Invalid(_))),
                "add: {add}: {result:?}"
            );
            assert_eq!(b.tx(|mls, tx| mls.round(tx, &CHAT)).unwrap(), 1);
        }
    }
}
