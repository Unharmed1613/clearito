//! Memory buffer between mls-rs and the caller's transaction.
//!
//! mls-rs wants storage it can own, but the state has to land in the same transaction as the chat
//! history. So the needed rows are loaded into this buffer, mls-rs works on it, and [`Buffer::flush`]
//! writes the result back into the transaction.

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard};

use clearito_mls_api::{ChatId, MlsError};
use mls_rs::mls_rs_codec::{MlsDecode, MlsEncode};
use mls_rs_core::group::{EpochRecord, GroupState, GroupStateStorage};
use mls_rs_core::key_package::{KeyPackageData, KeyPackageStorage};
use rusqlite::{OptionalExtension, Transaction};
use zeroize::Zeroizing;

type Bytes = Zeroizing<Vec<u8>>;

pub const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS mlsrs_identity (
        id INTEGER PRIMARY KEY CHECK (id = 1), device BLOB NOT NULL,
        public_key BLOB NOT NULL, secret_key BLOB NOT NULL
    ) STRICT;
    CREATE TABLE IF NOT EXISTS mlsrs_key_package (
        id BLOB PRIMARY KEY, data BLOB NOT NULL, last_resort INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE IF NOT EXISTS mlsrs_group (chat BLOB PRIMARY KEY, state BLOB NOT NULL) STRICT;
    CREATE TABLE IF NOT EXISTS mlsrs_epoch (
        chat BLOB NOT NULL REFERENCES mlsrs_group (chat) ON DELETE CASCADE,
        epoch INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (chat, epoch)
    ) STRICT;";

#[derive(Default)]
struct Group {
    state: Bytes,
    epochs: BTreeMap<u64, Bytes>,
}

#[derive(Default)]
struct Data {
    groups: HashMap<Vec<u8>, Group>,
    packages: HashMap<Vec<u8>, KeyPackageData>,
    used_packages: Vec<Vec<u8>>,
}

/// Clones share their content, as mls-rs expects.
#[derive(Clone, Default)]
pub struct Buffer(Arc<Mutex<Data>>);

impl Buffer {
    fn data(&self) -> MutexGuard<'_, Data> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn load_chat(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        let state: Option<Vec<u8>> = tx
            .query_row("SELECT state FROM mlsrs_group WHERE chat = ?1", [chat], |r| {
                r.get(0)
            })
            .optional()?;
        let state = Zeroizing::new(state.ok_or(MlsError::UnknownChat)?);
        let epochs = tx
            .prepare("SELECT epoch, data FROM mlsrs_epoch WHERE chat = ?1")?
            .query_map([chat], |r| {
                Ok((r.get::<_, i64>(0)? as u64, Zeroizing::new(r.get(1)?)))
            })?
            .collect::<Result<_, _>>()?;
        self.data().groups.insert(chat.to_vec(), Group { state, epochs });
        Ok(())
    }

    pub fn load_package(&self, tx: &Transaction, id: &[u8]) -> Result<(), MlsError> {
        let data: Option<Vec<u8>> = tx
            .query_row("SELECT data FROM mlsrs_key_package WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(data) = data.map(Zeroizing::new) {
            let package = KeyPackageData::mls_decode(&mut data.as_slice())
                .map_err(|e| MlsError::Storage(e.to_string()))?;
            self.data().packages.insert(id.to_vec(), package);
        }
        Ok(())
    }

    /// Writes new key packages, which mls-rs has just created in an empty buffer.
    pub fn flush_new_packages(&self, tx: &Transaction, last_resort: bool) -> Result<(), MlsError> {
        for (id, package) in &self.data().packages {
            let bytes = package.mls_encode_to_vec().map(Zeroizing::new);
            let bytes = bytes.map_err(|e| MlsError::Storage(e.to_string()))?;
            tx.execute(
                "INSERT INTO mlsrs_key_package (id, data, last_resort) VALUES (?1, ?2, ?3)",
                (id, bytes.as_slice(), last_resort),
            )?;
        }
        Ok(())
    }

    /// Writes the chat with at most one previous round and removes used key packages.
    pub fn flush_chat(&self, tx: &Transaction, chat: &ChatId) -> Result<(), MlsError> {
        let data = self.data();
        let group = data.groups.get(chat.as_slice()).ok_or(MlsError::UnknownChat)?;
        tx.execute(
            "INSERT INTO mlsrs_group (chat, state) VALUES (?1, ?2)
             ON CONFLICT (chat) DO UPDATE SET state = excluded.state",
            (chat, group.state.as_slice()),
        )?;
        tx.execute("DELETE FROM mlsrs_epoch WHERE chat = ?1", [chat])?;
        if let Some((epoch, bytes)) = group.epochs.last_key_value() {
            tx.execute(
                "INSERT INTO mlsrs_epoch (chat, epoch, data) VALUES (?1, ?2, ?3)",
                (chat, *epoch as i64, bytes.as_slice()),
            )?;
        }
        for id in &data.used_packages {
            tx.execute(
                "DELETE FROM mlsrs_key_package WHERE id = ?1 AND last_resort = 0",
                [id],
            )?;
        }
        Ok(())
    }
}

impl GroupStateStorage for Buffer {
    type Error = Infallible;

    fn state(&self, group_id: &[u8]) -> Result<Option<Bytes>, Infallible> {
        Ok(self.data().groups.get(group_id).map(|g| g.state.clone()))
    }

    fn epoch(&self, group_id: &[u8], epoch_id: u64) -> Result<Option<Bytes>, Infallible> {
        Ok(self
            .data()
            .groups
            .get(group_id)
            .and_then(|g| g.epochs.get(&epoch_id).cloned()))
    }

    fn write(
        &mut self,
        state: GroupState,
        inserts: Vec<EpochRecord>,
        updates: Vec<EpochRecord>,
    ) -> Result<(), Infallible> {
        let mut data = self.data();
        let group = data.groups.entry(state.id).or_default();
        group.state = state.data;
        group
            .epochs
            .extend(inserts.into_iter().chain(updates).map(|e| (e.id, e.data)));
        Ok(())
    }

    fn max_epoch_id(&self, group_id: &[u8]) -> Result<Option<u64>, Infallible> {
        let data = self.data();
        Ok(data
            .groups
            .get(group_id)
            .and_then(|g| g.epochs.last_key_value())
            .map(|(id, _)| *id))
    }
}

impl KeyPackageStorage for Buffer {
    type Error = Infallible;

    fn delete(&mut self, id: &[u8]) -> Result<(), Infallible> {
        self.data().used_packages.push(id.to_vec());
        Ok(())
    }

    fn insert(&mut self, id: Vec<u8>, package: KeyPackageData) -> Result<(), Infallible> {
        self.data().packages.insert(id, package);
        Ok(())
    }

    fn get(&self, id: &[u8]) -> Result<Option<KeyPackageData>, Infallible> {
        Ok(self.data().packages.get(id).cloned())
    }
}
