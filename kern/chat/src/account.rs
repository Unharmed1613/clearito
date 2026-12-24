//! The own account: its state, its keys and its name.

use clearito_wire::{AccountId, DeviceId, clean_name, is_reserved, login_message};
use ed25519_dalek::{Signer, SigningKey};
use rusqlite::{Connection, OptionalExtension};
use zeroize::Zeroizing;

use crate::contacts;
use crate::engine::{ChatEngine, ChatError, random_id, write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountState {
    None,
    /// Keys exist, but the server has not confirmed them.
    Pending,
    Active,
    /// Another phone uses the account now.
    Replaced,
    Deleted,
    /// The server does not know the account, for example after it lost data.
    Unknown,
}

impl AccountState {
    /// `None` means there is no row.
    const STORED: [(AccountState, &str); 5] = [
        (AccountState::Pending, "pending"),
        (AccountState::Active, "active"),
        (AccountState::Replaced, "replaced"),
        (AccountState::Deleted, "deleted"),
        (AccountState::Unknown, "unknown"),
    ];
}

/// What the server gets to know when an account is created or recovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub account: AccountId,
    pub device: DeviceId,
    /// Public Ed25519 key.
    pub login_key: [u8; 32],
    pub record: Vec<u8>,
}

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS account (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        library TEXT NOT NULL,
        state TEXT NOT NULL,
        account BLOB NOT NULL,
        device BLOB NOT NULL,
        login_secret BLOB NOT NULL,
        record BLOB NOT NULL,
        name TEXT,
        findable_answered INTEGER NOT NULL DEFAULT 0,
        last_resort_uploaded INTEGER
    ) STRICT;";

pub(crate) fn check_library(db: &Connection, name: &str) -> Result<(), ChatError> {
    let known: Option<String> = db
        .query_row("SELECT library FROM account", [], |r| r.get(0))
        .optional()?;
    match known {
        Some(library) if library != name => Err(ChatError::OtherLibrary(library)),
        _ => Ok(()),
    }
}

pub(crate) fn registration(tx: &Connection) -> Result<Registration, ChatError> {
    let sql = "SELECT account, device, record FROM account";
    let row = tx
        .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let (account, device, record) = row.ok_or(ChatError::NoAccount)?;
    let login_key = login_secret(tx)?.verifying_key().to_bytes();
    Ok(Registration {
        account,
        device,
        login_key,
        record,
    })
}

fn login_secret(tx: &Connection) -> Result<SigningKey, ChatError> {
    let secret: Option<[u8; 32]> = tx
        .query_row("SELECT login_secret FROM account", [], |r| r.get(0))
        .optional()?;
    let secret = Zeroizing::new(secret.ok_or(ChatError::NoAccount)?);
    Ok(SigningKey::from_bytes(&secret))
}

pub(crate) fn state(tx: &Connection) -> Result<AccountState, ChatError> {
    let stored: Option<String> = tx
        .query_row("SELECT state FROM account", [], |r| r.get(0))
        .optional()?;
    let Some(stored) = stored else {
        return Ok(AccountState::None);
    };
    let known = AccountState::STORED.iter().find(|(_, name)| *name == stored);
    // Written by a newer version of the app: asking the server again is always right.
    Ok(known.map_or(AccountState::Active, |(state, _)| *state))
}

impl ChatEngine {
    pub fn account_state(&self) -> Result<AccountState, ChatError> {
        state(&self.db)
    }

    /// Creates new keys, for a new account or for `existing` after a recovery. Replaces keys from an
    /// attempt that was never completed, but never those of a finished account.
    pub fn prepare_account(&mut self, existing: Option<AccountId>) -> Result<Registration, ChatError> {
        let tx = write(&mut self.db)?;
        match state(&tx)? {
            AccountState::None => {}
            AccountState::Pending => {
                self.mls.delete_identity(&tx)?;
                tx.execute("DELETE FROM account", [])?;
            }
            _ => return Err(ChatError::AccountExists),
        }
        let (account, device) = (existing.unwrap_or_else(random_id), random_id());
        let mut secret = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *secret).expect("the operating system provides randomness");
        let record = self.mls.create_identity(&tx, &account, &device)?;
        tx.execute(
            "INSERT INTO account (id, library, state, account, device, login_secret, record)
             VALUES (1, ?1, 'pending', ?2, ?3, ?4, ?5)",
            (self.mls.name(), account, device, &secret[..], record),
        )?;
        let registration = registration(&tx)?;
        tx.commit()?;
        Ok(registration)
    }

    /// The current keys, unchanged.
    pub fn registration(&self) -> Result<Registration, ChatError> {
        registration(&self.db)
    }

    /// Remembers what the server said. A finished account never becomes unfinished again.
    pub fn set_account_state(&mut self, new: AccountState) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        if state(&tx)? == AccountState::None {
            return Err(ChatError::NoAccount);
        }
        let stored = AccountState::STORED.iter().find(|(state, _)| *state == new);
        let Some((_, name)) = stored.filter(|_| new != AccountState::Pending) else {
            return Err(ChatError::AccountExists);
        };
        // Whenever the account becomes active, the server has no packages of this device.
        tx.execute(
            "UPDATE account SET state = ?1, last_resort_uploaded = iif(state = ?1, last_resort_uploaded, NULL)",
            [name],
        )?;
        Ok(tx.commit()?)
    }

    /// Proves to the server that this device belongs to the account.
    pub fn sign_login(&self, nonce: &[u8; 32]) -> Result<[u8; 64], ChatError> {
        let own = self.registration()?;
        let message = login_message(&own.account, &own.device, nonce);
        Ok(login_secret(&self.db)?.sign(&message).to_bytes())
    }

    /// Returns the name as it was stored, without invisible characters. Every contact gets a new one.
    pub fn set_name(&mut self, name: &str) -> Result<String, ChatError> {
        let name = clean_name(name).map_err(ChatError::Name)?;
        if is_reserved(&name) {
            return Err(ChatError::ReservedName);
        }
        let tx = write(&mut self.db)?;
        registration(&tx)?;
        let sql = "UPDATE account SET name = ?1 WHERE name IS NOT ?1";
        if tx.execute(sql, [&name])? > 0 {
            tx.execute("UPDATE address SET card_version = card_version + 1", [])?;
            contacts::send_cards(&tx, 0)?;
        }
        tx.commit()?;
        Ok(name)
    }

    pub fn name(&self) -> Result<Option<String>, ChatError> {
        let name = self.db.query_row("SELECT name FROM account", [], |r| r.get(0));
        Ok(name.optional()?.flatten())
    }

    /// Whether the last-resort package on the server should be replaced.
    pub fn last_resort_due(&self, now: i64) -> Result<bool, ChatError> {
        const WEEK: i64 = 7 * 86_400;
        let sql = "SELECT last_resort_uploaded FROM account";
        let uploaded: Option<Option<i64>> = self.db.query_row(sql, [], |r| r.get(0)).optional()?;
        let uploaded = uploaded.ok_or(ChatError::NoAccount)?;
        Ok(uploaded.is_none_or(|t| now < t || now >= t + WEEK))
    }

    pub fn last_resort_uploaded(&mut self, now: i64) -> Result<(), ChatError> {
        self.db
            .execute("UPDATE account SET last_resort_uploaded = ?1", [now])?;
        Ok(())
    }

    /// Whether the user has decided if others may find the account by its number.
    pub fn findable_answered(&self) -> Result<bool, ChatError> {
        let sql = "SELECT findable_answered FROM account";
        let answered = self.db.query_row(sql, [], |r| r.get(0)).optional()?;
        Ok(answered.unwrap_or(false))
    }

    pub fn set_findable_answered(&mut self) -> Result<(), ChatError> {
        self.db.execute("UPDATE account SET findable_answered = 1", [])?;
        Ok(())
    }
}
