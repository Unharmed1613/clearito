//! OpenMLS behind [`MlsEngine`].

use std::fmt::Display;

use clearito_mls_api::{
    AccountId, ChatId, ContentType, Decrypted, DeviceId, DeviceRecord, EnvelopeKey, Header, KeyPair,
    MlsEngine, MlsError, Peer,
};
use openmls::prelude::tls_codec::{DeserializeBytes, Serialize as _};
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::CryptoProvider;
use openmls_sqlite_storage::{Codec, SqliteStorageProvider};
use openmls_traits::OpenMlsProvider;
use openmls_traits::crypto::OpenMlsCrypto;
use openmls_traits::random::OpenMlsRand;
use openmls_traits::signatures::Signer as _;
use openmls_traits::types::HpkeCiphertext;
use rusqlite::{Connection, OptionalExtension, Transaction};
use zeroize::Zeroizing;

/// MLS pads the plaintext to a multiple of this, so that the length says less about the text.
const PADDING: usize = 256;
/// Tolerated reordering and loss within one round. The second value matches the longest queue the
/// server keeps for a device.
const OUT_OF_ORDER: u32 = 32;
const MAX_SKIPPED: u32 = 5000;
/// What X-Wing, the key exchange of both cipher suites, puts in front of the encrypted text.
const KEM_OUTPUT: usize = 1120;

pub struct OpenMlsEngine {
    suite: Ciphersuite,
    crypto: CryptoProvider,
}

impl OpenMlsEngine {
    /// ML-KEM-768 with X25519 and ML-DSA-44 signatures.
    pub fn new_0020() -> Self {
        Self::new(Ciphersuite::MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44)
    }

    /// ML-KEM-768 with X25519 and classic Ed25519 signatures.
    pub fn new_0011() -> Self {
        Self::new(Ciphersuite::MLS_128_MLKEM768X25519_AES256GCM_SHA384_Ed25519)
    }

    fn new(suite: Ciphersuite) -> Self {
        let crypto = CryptoProvider::new().expect("the operating system provides randomness");
        Self { suite, crypto }
    }

    fn provider<'a>(&'a self, tx: &'a Transaction) -> Provider<'a> {
        Provider {
            crypto: &self.crypto,
            storage: SqliteStorageProvider::new(tx),
        }
    }

    fn identity(&self, tx: &Transaction) -> Result<(SignatureKeyPair, CredentialWithKey), MlsError> {
        let own = self.own_record(tx)?;
        let public = own.device_key.clone();
        let keys = self.signature_keys(tx, &public)?;
        let credential = CredentialWithKey {
            credential: BasicCredential::new(identity(&own)).into(),
            signature_key: public.into(),
        };
        Ok((keys, credential))
    }

    fn signature_keys(&self, tx: &Transaction, public: &[u8]) -> Result<SignatureKeyPair, MlsError> {
        let scheme = self.suite.signature_algorithm();
        SignatureKeyPair::read(&self.provider(tx).storage, public, scheme)
            .ok_or_else(|| MlsError::Storage("signature key is missing".into()))
    }

    fn own_record(&self, tx: &Transaction) -> Result<DeviceRecord, MlsError> {
        let record: Option<Vec<u8>> = tx
            .query_row("SELECT record FROM openmls_identity", [], |r| r.get(0))
            .optional()?;
        DeviceRecord::decode(&record.ok_or_else(|| MlsError::Invalid("no identity yet".into()))?)
    }

    fn load(&self, tx: &Transaction, chat: &ChatId) -> Result<MlsGroup, MlsError> {
        MlsGroup::load(&self.provider(tx).storage, &GroupId::from_slice(chat))?.ok_or(MlsError::UnknownChat)
    }

    /// Checks a signature of an account key.
    fn verify(
        &self,
        scheme: u16,
        signed: &[u8],
        account_key: &[u8],
        signature: &[u8],
    ) -> Result<(), MlsError> {
        let own = self.suite.signature_algorithm();
        if scheme != own as u16 {
            return Err(MlsError::Invalid("other signature scheme".into()));
        }
        self.crypto
            .verify_signature(own, signed, account_key, signature)
            .map_err(|_| MlsError::Invalid("the account key does not vouch for this".into()))
    }

    fn signed_record(&self, record: &[u8]) -> Result<DeviceRecord, MlsError> {
        let record = DeviceRecord::decode(record)?;
        let signed = record.signed_part();
        self.verify(record.scheme, &signed, &record.account_key, &record.signature)?;
        Ok(record)
    }

    /// Checks everything about a record from the other side that does not need the MLS group.
    fn verified_record(&self, tx: &Transaction, record: &[u8]) -> Result<DeviceRecord, MlsError> {
        let record = self.signed_record(record)?;
        if record.account == self.own_record(tx)?.account {
            return Err(MlsError::Invalid("chat with the own account".into()));
        }
        Ok(record)
    }

    fn must_not_exist(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        match self.load(tx, chat) {
            Ok(_) => Err(MlsError::Invalid("chat exists".into())),
            Err(MlsError::UnknownChat) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Checks the readable header first, so that a message of the wrong kind uses up no key.
    fn process(
        &self,
        tx: &Transaction,
        group: &mut MlsGroup,
        bytes: &[u8],
        expected: ContentType,
    ) -> Result<ProcessedMessage, MlsError> {
        match Header::parse(bytes) {
            Some(header) if header.content == expected => {}
            Some(_) => return Err(MlsError::Invalid("unexpected content type".into())),
            None => return Err(MlsError::Undecryptable),
        }
        let message =
            MlsMessageIn::tls_deserialize_exact_bytes(bytes).map_err(|_| MlsError::Undecryptable)?;
        let message = message
            .try_into_protocol_message()
            .map_err(|_| MlsError::Undecryptable)?;
        group
            .process_message(&self.provider(tx), message)
            .map_err(|e| match e {
                ProcessMessageError::StorageError(e) => e.into(),
                // OpenMLS does not export the inner error types. A test in tests/contract.rs notices a rename.
                ProcessMessageError::ValidationError(ValidationError::UnableToDecrypt(inner))
                    if format!("{inner:?}").contains("SecretReuseError") =>
                {
                    MlsError::AlreadyUsed
                }
                e => match failed(tx, e) {
                    MlsError::Invalid(_) => MlsError::Undecryptable,
                    storage => storage,
                },
            })
    }
}

struct Provider<'a> {
    crypto: &'a CryptoProvider,
    storage: SqliteStorageProvider<Cbor, &'a Connection>,
}

impl<'a> OpenMlsProvider for Provider<'a> {
    type CryptoProvider = CryptoProvider;
    type RandProvider = CryptoProvider;
    type StorageProvider = SqliteStorageProvider<Cbor, &'a Connection>;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &CryptoProvider {
        self.crypto
    }

    fn rand(&self) -> &CryptoProvider {
        self.crypto
    }
}

#[derive(Default)]
struct Cbor;

#[derive(Debug)]
struct CborError(String);

impl Display for CborError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CborError {}

impl Codec for Cbor {
    type Error = CborError;

    fn to_vec<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, CborError> {
        let mut out = Vec::new();
        ciborium::into_writer(value, &mut out).map_err(|e| CborError(e.to_string()))?;
        Ok(out)
    }

    fn from_slice<T: serde::de::DeserializeOwned>(slice: &[u8]) -> Result<T, CborError> {
        ciborium::from_reader(slice).map_err(|e| CborError(e.to_string()))
    }
}

/// Tells database errors apart from bad input. OpenMLS nests them differently in every error type and
/// drops some, so this asks SQLite how its last call went. The contract tests let the database fail at
/// every step of every call.
fn failed(tx: &Transaction, e: impl Display) -> MlsError {
    // SAFETY: the handle is valid as long as the borrowed transaction, and only read here.
    let code = unsafe { rusqlite::ffi::sqlite3_errcode(tx.handle()) };
    match code {
        rusqlite::ffi::SQLITE_OK | rusqlite::ffi::SQLITE_ROW | rusqlite::ffi::SQLITE_DONE => invalid(e),
        code => MlsError::Storage(format!("{e} (SQLite error {code})")),
    }
}

/// What MLS knows a device by: the account and the device id.
fn identity(record: &DeviceRecord) -> Vec<u8> {
    [record.account, record.device].concat()
}

/// The record has to name exactly the device that takes part in the MLS group.
fn belongs_to(leaf: &LeafNode, record: &DeviceRecord) -> Result<(), MlsError> {
    let same_name = BasicCredential::try_from(leaf.credential().clone())
        .is_ok_and(|credential| credential.identity() == identity(record));
    if !same_name || leaf.signature_key().as_slice() != record.device_key {
        return Err(MlsError::Invalid("device record of another device".into()));
    }
    Ok(())
}

fn invalid(e: impl Display) -> MlsError {
    MlsError::Invalid(e.to_string())
}

fn bytes(message: &MlsMessageOut) -> Result<Vec<u8>, MlsError> {
    message.tls_serialize_detached().map_err(invalid)
}

fn join_config() -> MlsGroupJoinConfig {
    MlsGroupJoinConfig::builder()
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .use_ratchet_tree_extension(true)
        .padding_size(PADDING)
        .sender_ratchet_configuration(SenderRatchetConfiguration::new(OUT_OF_ORDER, MAX_SKIPPED))
        .set_past_epoch_deletion_policy(PastEpochDeletionPolicy::MaxEpochs(1))
        .build()
}

impl MlsEngine for OpenMlsEngine {
    fn name(&self) -> &'static str {
        match self.suite {
            Ciphersuite::MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44 => "openmls-0020",
            _ => "openmls-0011",
        }
    }

    fn migrate(&self, db: &mut Connection) -> Result<(), MlsError> {
        SqliteStorageProvider::<Cbor, &mut Connection>::new(db)
            .run_migrations()
            .map_err(|e| MlsError::Storage(e.to_string()))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS openmls_identity (
                id INTEGER PRIMARY KEY CHECK (id = 1), record BLOB NOT NULL
            ) STRICT",
        )?;
        Ok(())
    }

    fn create_identity(
        &self,
        tx: &Transaction,
        account: &AccountId,
        device: &DeviceId,
    ) -> Result<Vec<u8>, MlsError> {
        let scheme = self.suite.signature_algorithm();
        let generate = || SignatureKeyPair::generate(&self.crypto, scheme).map_err(|e| failed(tx, e));
        let (account_keys, device_keys) = (generate()?, generate()?);
        let mut record = DeviceRecord {
            scheme: scheme as u16,
            account: *account,
            device: *device,
            account_key: account_keys.to_public_vec(),
            device_key: device_keys.to_public_vec(),
            signature: Vec::new(),
        };
        record.signature = account_keys
            .signer(&self.crypto)
            .sign(&record.signed_part())
            .map_err(|_| MlsError::Invalid("signing failed".into()))?;
        let encoded = record.encode();
        tx.execute(
            "INSERT INTO openmls_identity (id, record) VALUES (1, ?1)",
            [&encoded],
        )?;
        let provider = self.provider(tx);
        account_keys.store(&provider.storage)?;
        device_keys.store(&provider.storage)?;
        Ok(encoded)
    }

    fn delete_identity(&self, tx: &Transaction) -> Result<(), MlsError> {
        let own = self.own_record(tx)?;
        let scheme = self.suite.signature_algorithm();
        for key in [&own.account_key, &own.device_key] {
            SignatureKeyPair::delete(&self.provider(tx).storage, key, scheme)?;
        }
        tx.execute("DELETE FROM openmls_identity", [])?;
        Ok(())
    }

    fn key_packages(
        &self,
        tx: &Transaction,
        count: usize,
        last_resort: bool,
    ) -> Result<Vec<Vec<u8>>, MlsError> {
        let (keys, credential) = self.identity(tx)?;
        let provider = self.provider(tx);
        let one = || {
            let mut builder = KeyPackage::builder();
            if last_resort {
                builder = builder.mark_as_last_resort();
            }
            let bundle = builder
                .build(
                    self.suite,
                    &provider,
                    &keys.signer(&self.crypto),
                    credential.clone(),
                )
                .map_err(|e| failed(tx, e))?;
            bytes(&bundle.key_package().clone().into())
        };
        (0..count).map(|_| one()).collect()
    }

    fn start_chat(
        &self,
        tx: &Transaction,
        chat: &ChatId,
        record: &[u8],
        key_package: &[u8],
    ) -> Result<(Vec<u8>, Peer), MlsError> {
        self.must_not_exist(tx, chat)?;
        let record = self.verified_record(tx, record)?;
        let message = MlsMessageIn::tls_deserialize_exact_bytes(key_package).map_err(|e| failed(tx, e))?;
        let MlsMessageBodyIn::KeyPackage(package) = message.extract() else {
            return Err(MlsError::Invalid("not a key package".into()));
        };
        let package = package
            .validate(&self.crypto, ProtocolVersion::Mls10)
            .map_err(|e| failed(tx, e))?;
        if package.ciphersuite() != self.suite {
            return Err(MlsError::Invalid("other cipher suite".into()));
        }
        belongs_to(package.leaf_node(), &record)?;

        let (keys, credential) = self.identity(tx)?;
        let signer = keys.signer(&self.crypto);
        let provider = self.provider(tx);
        let mut group = MlsGroup::builder()
            .with_group_id(GroupId::from_slice(chat))
            .ciphersuite(self.suite)
            .with_wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .use_ratchet_tree_extension(true)
            .padding_size(PADDING)
            .sender_ratchet_configuration(SenderRatchetConfiguration::new(OUT_OF_ORDER, MAX_SKIPPED))
            .set_past_epoch_deletion_policy(PastEpochDeletionPolicy::MaxEpochs(1))
            .build(&provider, &signer, credential)
            .map_err(|e| failed(tx, e))?;
        // Nobody else is in the group yet, so only the welcome has to be sent, not the commit.
        let (_commit, welcome, _info) = group
            .add_members(&provider, &signer, &[package])
            .map_err(|e| failed(tx, e))?;
        group.merge_pending_commit(&provider).map_err(|e| failed(tx, e))?;
        Ok((bytes(&welcome)?, record.peer()))
    }

    fn join_chat(&self, tx: &Transaction, welcome: &[u8], record: &[u8]) -> Result<(ChatId, Peer), MlsError> {
        let record = self.verified_record(tx, record)?;
        let message = MlsMessageIn::tls_deserialize_exact_bytes(welcome).map_err(|e| failed(tx, e))?;
        let MlsMessageBodyIn::Welcome(welcome) = message.extract() else {
            return Err(MlsError::Invalid("not a welcome".into()));
        };
        if welcome.ciphersuite() != self.suite {
            return Err(MlsError::Invalid("other cipher suite".into()));
        }
        let provider = self.provider(tx);
        let staged = StagedWelcome::new_from_welcome(&provider, &join_config(), welcome, None)
            .map_err(|e| failed(tx, e))?;
        let chat: ChatId = staged
            .group_context()
            .group_id()
            .as_slice()
            .try_into()
            .map_err(|_| MlsError::Invalid("group id has the wrong length".into()))?;
        if staged.members().count() != 2 {
            return Err(MlsError::Invalid("a chat has two members".into()));
        }
        let sender = staged.welcome_sender().map_err(invalid)?;
        belongs_to(sender, &record)?;
        self.must_not_exist(tx, &chat)?;
        staged.into_group(&provider).map_err(|e| failed(tx, e))?;
        Ok((chat, record.peer()))
    }

    fn encrypt(&self, tx: &Transaction, chat: &ChatId, plaintext: &[u8]) -> Result<Vec<u8>, MlsError> {
        let mut group = self.load(tx, chat)?;
        let (keys, _) = self.identity(tx)?;
        let message = group
            .create_message(&self.provider(tx), &keys.signer(&self.crypto), plaintext)
            .map_err(|e| failed(tx, e))?;
        bytes(&message)
    }

    fn decrypt(&self, tx: &Transaction, chat: &ChatId, message: &[u8]) -> Result<Decrypted, MlsError> {
        let mut group = self.load(tx, chat)?;
        let processed = self.process(tx, &mut group, message, ContentType::Application)?;
        let round = processed.epoch().as_u64();
        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(m) => Ok(Decrypted {
                plaintext: m.into_bytes(),
                round,
            }),
            _ => Err(MlsError::Invalid("not a message from the other side".into())),
        }
    }

    fn renew(&self, tx: &Transaction, chat: &ChatId) -> Result<Vec<u8>, MlsError> {
        let mut group = self.load(tx, chat)?;
        let (keys, _) = self.identity(tx)?;
        let provider = self.provider(tx);
        let bundle = group
            .self_update(
                &provider,
                &keys.signer(&self.crypto),
                LeafNodeParameters::default(),
            )
            .map_err(|e| failed(tx, e))?;
        let commit = bytes(bundle.commit())?;
        group.merge_pending_commit(&provider).map_err(|e| failed(tx, e))?;
        Ok(commit)
    }

    fn apply_renewal(&self, tx: &Transaction, chat: &ChatId, commit: &[u8]) -> Result<(), MlsError> {
        let mut group = self.load(tx, chat)?;
        let processed = self.process(tx, &mut group, commit, ContentType::Commit)?;
        let ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
            return Err(MlsError::Invalid("not a renewal".into()));
        };
        // A renewal replaces keys and nothing else: no members come or go, nobody changes identity.
        if staged.queued_proposals().next().is_some() {
            return Err(MlsError::Invalid("renewal contains proposals".into()));
        }
        let own = group.own_leaf_index();
        let same_identity = staged.update_path_leaf_node().is_some_and(|leaf| {
            group.members().any(|m| {
                m.index != own
                    && m.credential == *leaf.credential()
                    && m.signature_key == leaf.signature_key().as_slice()
            })
        });
        if !same_identity {
            return Err(MlsError::Invalid("renewal changes the identity".into()));
        }
        group
            .merge_staged_commit(&self.provider(tx), *staged)
            .map_err(|e| failed(tx, e))
    }

    fn forget_previous_round(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        let mut group = self.load(tx, chat)?;
        let provider = self.provider(tx);
        for keep in [0, 1] {
            group
                .set_past_epoch_deletion_policy(&provider, PastEpochDeletionPolicy::MaxEpochs(keep))
                .map_err(|e| failed(tx, e))?;
        }
        Ok(())
    }

    fn round(&self, tx: &Transaction, chat: &ChatId) -> Result<u64, MlsError> {
        Ok(self.load(tx, chat)?.epoch().as_u64())
    }

    fn delete_chat(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        self.load(tx, chat)?.delete(&self.provider(tx).storage)?;
        Ok(())
    }

    fn envelope_keys(&self) -> Result<KeyPair, MlsError> {
        let seed = Zeroizing::new(self.crypto.random_vec(32).map_err(invalid)?);
        let keys = self
            .crypto
            .derive_hpke_keypair(self.suite.hpke_config(), &seed)
            .map_err(invalid)?;
        Ok((Zeroizing::new(keys.private.to_vec()), keys.public))
    }

    fn sign_envelope_key(&self, tx: &Transaction, public: &[u8]) -> Result<Vec<u8>, MlsError> {
        let own = self.own_record(tx)?;
        let mut key = EnvelopeKey {
            scheme: own.scheme,
            account: own.account,
            device: own.device,
            public: public.to_vec(),
            signature: Vec::new(),
        };
        key.signature = self
            .signature_keys(tx, &own.account_key)?
            .signer(&self.crypto)
            .sign(&key.signed_part())
            .map_err(|_| MlsError::Invalid("signing failed".into()))?;
        Ok(key.encode())
    }

    fn verify_envelope_key(&self, key: &[u8], peer: &Peer) -> Result<Vec<u8>, MlsError> {
        let key = EnvelopeKey::decode(key)?;
        if (key.account, key.device) != (peer.account, peer.device) {
            return Err(MlsError::Invalid("envelope key of another device".into()));
        }
        self.verify(key.scheme, &key.signed_part(), &peer.account_key, &key.signature)?;
        Ok(key.public)
    }

    fn verify_record(&self, record: &[u8]) -> Result<Peer, MlsError> {
        Ok(self.signed_record(record)?.peer())
    }

    fn seal(&self, public: &[u8], info: &[u8], text: &[u8]) -> Result<Vec<u8>, MlsError> {
        let sealed = self
            .crypto
            .hpke_seal(self.suite.hpke_config(), public, info, &[], text)
            .map_err(invalid)?;
        if sealed.kem_output.as_slice().len() != KEM_OUTPUT {
            return Err(MlsError::Invalid("unexpected size of the HPKE output".into()));
        }
        Ok([sealed.kem_output.as_slice(), sealed.ciphertext.as_slice()].concat())
    }

    fn open(&self, private: &[u8], info: &[u8], sealed: &[u8]) -> Result<Vec<u8>, MlsError> {
        let (kem_output, ciphertext) = sealed
            .split_at_checked(KEM_OUTPUT)
            .ok_or(MlsError::Undecryptable)?;
        let sealed = HpkeCiphertext {
            kem_output: kem_output.to_vec().into(),
            ciphertext: ciphertext.to_vec().into(),
        };
        self.crypto
            .hpke_open(self.suite.hpke_config(), &sealed, private, info, &[])
            .map_err(|_| MlsError::Undecryptable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearito_mls_api::contract::{CHAT, Phone, pair};

    /// A modified app on the other side sends a commit that does more than renew keys.
    #[test]
    fn membership_changes_are_rejected() {
        let make = || Box::new(OpenMlsEngine::new_0011()) as Box<dyn MlsEngine>;
        let raw = OpenMlsEngine::new_0011();
        let third = Phone::new(&make, 3).package(false);
        for add in [true, false] {
            let (mut a, mut b) = pair(&make);
            let commit = a.tx(|_, tx| {
                let mut group = raw.load(tx, &CHAT).unwrap();
                let (keys, _) = raw.identity(tx).unwrap();
                let (provider, signer) = (raw.provider(tx), keys.signer(&raw.crypto));
                let commit = if add {
                    let message = MlsMessageIn::tls_deserialize_exact_bytes(&third).unwrap();
                    let MlsMessageBodyIn::KeyPackage(package) = message.extract() else {
                        panic!()
                    };
                    let package = package.validate(&raw.crypto, ProtocolVersion::Mls10).unwrap();
                    group.add_members(&provider, &signer, &[package]).unwrap().0
                } else {
                    let other = group
                        .members()
                        .find(|m| m.index != group.own_leaf_index())
                        .unwrap()
                        .index;
                    group.remove_members(&provider, &signer, &[other]).unwrap().0
                };
                bytes(&commit).unwrap()
            });
            let result = b.tx(|mls, tx| mls.apply_renewal(tx, &CHAT, &commit));
            assert_eq!(
                result,
                Err(MlsError::Invalid("renewal contains proposals".into())),
                "add: {add}"
            );
            assert_eq!(b.tx(|mls, tx| mls.round(tx, &CHAT)).unwrap(), 1);
        }
    }
}
