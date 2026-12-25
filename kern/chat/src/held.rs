//! Requests that wait until the server has confirmed the sender's account key.
//!
//! A phone signs its own record, so a modified app can claim to be any account. Only the server and
//! an invitation know which key belongs to which account.

use clearito_mls_api::{AccountId, ChatId, DeviceId, MlsEngine, Peer};
use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::content::Card;
use crate::engine::{ChatError, delete_chat};

const HOUR: i64 = 3600;
const LEASE: i64 = 300;
const MAX_HELD: i64 = 100;
/// How often the server is asked for an account it cannot find.
const MAX_ATTEMPTS: i64 = 3;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS held_requests (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        chat BLOB NOT NULL UNIQUE REFERENCES chats (chat) ON DELETE CASCADE,
        account BLOB NOT NULL, account_key BLOB NOT NULL, device BLOB NOT NULL,
        name TEXT NOT NULL, delivery_key BLOB NOT NULL, envelope_key BLOB NOT NULL,
        card_version INTEGER NOT NULL, secret BLOB,
        received INTEGER NOT NULL, due INTEGER NOT NULL,
        locked_until INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0
    ) STRICT;";

pub(crate) struct Held {
    pub peer: Peer,
    pub chat: ChatId,
    pub card: Card,
    pub secret: Option<[u8; 16]>,
    pub received: i64,
}

pub(crate) fn hold(tx: &Transaction, mls: &dyn MlsEngine, held: &Held) -> Result<(), ChatError> {
    // Whatever is wrong with it should show now, not after the lookup.
    mls.verify_envelope_key(&held.card.envelope_key, &held.peer)?;
    // Only the latest one of each phone counts.
    let sql = "SELECT chat FROM held_requests WHERE account = ?1 AND account_key = ?2 AND chat != ?3";
    delete(
        tx,
        mls,
        sql,
        (held.peer.account, &held.peer.account_key, held.chat),
    )?;
    tx.execute(
        "INSERT INTO held_requests (chat, account, account_key, device, name, delivery_key,
         envelope_key, card_version, secret, received, due)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10) ON CONFLICT (chat) DO NOTHING",
        (
            held.chat,
            held.peer.account,
            &held.peer.account_key,
            held.peer.device,
            &held.card.name,
            held.card.delivery_key,
            &held.card.envelope_key,
            held.card.version,
            held.secret,
            held.received,
        ),
    )?;
    let sql = "SELECT chat FROM held_requests ORDER BY id DESC LIMIT -1 OFFSET ?1";
    delete(tx, mls, sql, [MAX_HELD])
}

/// The next account to look up.
pub(crate) fn next_lookup(tx: &Connection, now: i64) -> Result<Option<AccountId>, ChatError> {
    let sql =
        "SELECT account FROM held_requests WHERE due <= ?1 AND locked_until <= ?1 ORDER BY due, id LIMIT 1";
    let account: Option<AccountId> = tx.query_row(sql, [now], |r| r.get(0)).optional()?;
    if let Some(account) = account {
        let sql = "UPDATE held_requests SET locked_until = ?2 WHERE account = ?1";
        tx.execute(sql, (account, now + LEASE))?;
    }
    Ok(account)
}

/// Hands out the request that was sent with the right key. The others are forged and are deleted.
pub(crate) fn release(tx: &Transaction, mls: &dyn MlsEngine, peer: &Peer) -> Result<Option<Held>, ChatError> {
    let sql = "SELECT chat, device, name, delivery_key, envelope_key, card_version, secret, received
               FROM held_requests WHERE account = ?1 AND account_key = ?2";
    let held = tx.query_row(sql, (peer.account, &peer.account_key), |r| {
        let device: DeviceId = r.get(1)?;
        Ok(Held {
            peer: Peer {
                device,
                ..peer.clone()
            },
            chat: r.get(0)?,
            card: Card {
                name: r.get(2)?,
                delivery_key: r.get(3)?,
                envelope_key: r.get(4)?,
                version: r.get(5)?,
            },
            secret: r.get(6)?,
            received: r.get(7)?,
        })
    });
    let held = held.optional()?;
    if let Some(held) = &held {
        tx.execute("DELETE FROM held_requests WHERE chat = ?1", [held.chat])?;
    }
    drop_all(tx, mls, &peer.account)?;
    Ok(held)
}

/// Deletes the requests together with their chats.
pub(crate) fn drop_all(tx: &Transaction, mls: &dyn MlsEngine, account: &AccountId) -> Result<(), ChatError> {
    delete(
        tx,
        mls,
        "SELECT chat FROM held_requests WHERE account = ?1",
        [account],
    )
}

pub(crate) fn is_held(tx: &Connection, chat: &ChatId) -> Result<bool, ChatError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM held_requests WHERE chat = ?1)";
    Ok(tx.query_row(sql, [chat], |r| r.get(0))?)
}

pub(crate) fn postpone(tx: &Connection, account: &AccountId, due: i64) -> Result<(), ChatError> {
    let sql = "UPDATE held_requests SET due = ?2, locked_until = 0 WHERE account = ?1";
    tx.execute(sql, (account, due))?;
    Ok(())
}

/// The server cannot find the account. Forged requests must not use up the daily lookups.
pub(crate) fn not_found(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    account: &AccountId,
    now: i64,
) -> Result<(), ChatError> {
    let sql = "UPDATE held_requests SET attempts = attempts + 1, due = ?2 + ?3 * (1 << (2 * attempts)),
               locked_until = 0 WHERE account = ?1";
    tx.execute(sql, (account, now, HOUR))?;
    let sql = "SELECT chat FROM held_requests WHERE account = ?1 AND attempts >= ?2";
    delete(tx, mls, sql, (account, MAX_ATTEMPTS))
}

fn delete(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    chats: &str,
    params: impl rusqlite::Params,
) -> Result<(), ChatError> {
    let chats = tx
        .prepare(chats)?
        .query_map(params, |r| r.get(0))?
        .collect::<Result<Vec<ChatId>, _>>()?;
    chats.iter().try_for_each(|chat| delete_chat(tx, mls, chat))
}
