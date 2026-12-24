//! How others reach this phone: the key for envelopes and the key that lets them deliver.

use clearito_mls_api::MlsEngine;
use rusqlite::{Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::content::Card;
use crate::engine::{ChatEngine, ChatError};

const DAY: i64 = 86_400;
const NEW_KEYS_AFTER: i64 = 30 * DAY;
/// The server accepts the previous delivery key for 7 days and keeps envelopes for as long.
const OLD_KEYS_READABLE: i64 = 14 * DAY;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS address (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        envelope_private BLOB NOT NULL, envelope_public BLOB NOT NULL, delivery_key BLOB NOT NULL,
        created INTEGER NOT NULL,
        published INTEGER NOT NULL DEFAULT 0,
        keep_previous INTEGER NOT NULL DEFAULT 1,
        card_version INTEGER NOT NULL DEFAULT 1,
        locked_until INTEGER NOT NULL DEFAULT 0
    ) STRICT;
    CREATE TABLE IF NOT EXISTS old_envelope_keys (private BLOB NOT NULL, until INTEGER NOT NULL) STRICT;";

pub(crate) struct Address {
    pub public: Vec<u8>,
    pub delivery_key: [u8; 32],
    created: i64,
    pub published: bool,
    /// Whether the server goes on accepting the delivery key it has now.
    pub keep_previous: bool,
    pub card_version: u32,
    pub locked_until: i64,
}

pub(crate) fn load(tx: &Connection) -> Result<Option<Address>, ChatError> {
    let sql = "SELECT envelope_public, delivery_key, created, published, keep_previous, card_version,
               locked_until FROM address";
    let row = tx.query_row(sql, [], |r| {
        Ok(Address {
            public: r.get(0)?,
            delivery_key: r.get(1)?,
            created: r.get(2)?,
            published: r.get(3)?,
            keep_previous: r.get(4)?,
            card_version: r.get(5)?,
            locked_until: r.get(6)?,
        })
    });
    Ok(row.optional()?)
}

pub(crate) fn hash(delivery_key: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(delivery_key).into()
}

/// Creates the first address, or replaces one that is too old. The second value says whether contacts
/// need a new card.
pub(crate) fn current(tx: &Transaction, mls: &dyn MlsEngine, now: i64) -> Result<(Address, bool), ChatError> {
    tx.execute("DELETE FROM old_envelope_keys WHERE until <= ?1", [now])?;
    let changed = match load(tx)? {
        None => {
            replace(tx, mls, true, now)?;
            false
        }
        Some(address) if now >= address.created + NEW_KEYS_AFTER => {
            replace(tx, mls, true, now)?;
            true
        }
        Some(address) => {
            // The clock was wrong when the keys were made. Without this they could last for years.
            if address.created > now {
                tx.execute("UPDATE address SET created = ?1", [now])?;
            }
            return Ok((address, false));
        }
    };
    let address = load(tx)?.ok_or(ChatError::NoAccount)?;
    Ok((address, changed))
}

/// New keys. Without `keep_previous` nobody can deliver with the old one any more.
pub(crate) fn replace(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    keep_previous: bool,
    now: i64,
) -> Result<(), ChatError> {
    let (private, public) = mls.envelope_keys()?;
    let mut delivery_key = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *delivery_key).expect("the operating system provides randomness");
    let mut version = 1;
    let mut keep = keep_previous;
    if let Some(old) = load(tx)? {
        version = old.card_version + 1;
        // A change that has not reached the server yet still has to take effect there.
        keep &= old.published || old.keep_previous;
        tx.execute(
            "INSERT INTO old_envelope_keys (private, until) SELECT envelope_private, ?1 FROM address",
            [now + OLD_KEYS_READABLE],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO address
         (id, envelope_private, envelope_public, delivery_key, created, keep_previous, card_version)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
        (&private[..], public, &delivery_key[..], now, keep, version),
    )?;
    Ok(())
}

/// All private keys that envelopes can be opened with, the current one first.
pub(crate) fn privates(tx: &Connection, now: i64) -> Result<Vec<Zeroizing<Vec<u8>>>, ChatError> {
    let sql = "SELECT envelope_private, 1 AS current, 0 AS until FROM address UNION ALL
               SELECT private, 0, until FROM old_envelope_keys WHERE until > ?1
               ORDER BY current DESC, until DESC";
    let mut query = tx.prepare(sql)?;
    let keys = query.query_map([now], |r| Ok(Zeroizing::new(r.get(0)?)))?;
    Ok(keys.collect::<Result<_, _>>()?)
}

/// The own card as it is now.
pub(crate) fn card(tx: &Transaction, mls: &dyn MlsEngine) -> Result<Card, ChatError> {
    let address = load(tx)?.ok_or(ChatError::NoAccount)?;
    let name: Option<String> = tx.query_row("SELECT name FROM account", [], |r| r.get(0))?;
    Ok(Card {
        name: name.unwrap_or_default(),
        delivery_key: address.delivery_key,
        envelope_key: mls.sign_envelope_key(tx, &address.public)?,
        version: address.card_version,
    })
}

impl ChatEngine {
    /// The server knows this address now.
    pub fn address_published(&mut self, delivery_hash: &[u8; 32], _now: i64) -> Result<(), ChatError> {
        let tx = crate::engine::write(&mut self.db)?;
        // It may have changed while the request was on its way.
        if load(&tx)?.is_some_and(|address| hash(&address.delivery_key) == *delivery_hash) {
            tx.execute(
                "UPDATE address SET published = 1, keep_previous = 1, locked_until = 0",
                [],
            )?;
        }
        Ok(tx.commit()?)
    }

    /// The server has no address of this phone, for example after it lost data.
    pub fn address_missing(&mut self) -> Result<(), ChatError> {
        self.db
            .execute("UPDATE address SET published = 0, locked_until = 0", [])?;
        Ok(())
    }
}
