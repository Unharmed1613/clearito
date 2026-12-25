//! Everything that has to go to the server. Tasks are stored, so they survive a restart, and packets
//! are only encrypted when a task is handed out.

use clearito_mls_api::{AccountId, ChatId, DeviceId, MlsEngine, MlsError};
use rusqlite::{Connection, OptionalExtension, Row as SqlRow, Transaction};

use crate::AccountState;
use crate::account;
use crate::address;
use crate::contacts::{self, Route, Row};
use crate::content::{Content, MessageId};
use crate::engine::{ChatEngine, ChatError, insert_chat, random_id, seal, write};
use crate::held;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// How long the app may take to report back.
const LEASE: i64 = 5 * MINUTE;
/// After this time an unconfirmed message is sent again.
const REPEAT: i64 = 3 * DAY;
const MAX_ATTEMPTS: u32 = 10;
/// How long to wait when the server cannot reach the other phone.
const RETRY: i64 = HOUR;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS tasks (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        account BLOB NOT NULL, kind TEXT NOT NULL, message_id BLOB NOT NULL, body BLOB,
        due INTEGER NOT NULL,
        locked_until INTEGER NOT NULL DEFAULT 0,
        attempts INTEGER NOT NULL DEFAULT 0,
        waits INTEGER NOT NULL DEFAULT 0
    ) STRICT;";

/// Something for the server. The app reports the result with the method named in each case.
pub enum Task {
    /// `address_published`
    PublishAddress {
        envelope_key: Vec<u8>,
        delivery_hash: [u8; 32],
        keep_previous: bool,
    },
    /// `package_taken` or `lookup_failed`
    TakePackage { account: AccountId },
    /// `address_fetched` or `lookup_failed`
    FetchAddress { account: AccountId },
    /// `delivered` or `delivery_failed`
    Deliver {
        id: i64,
        device: DeviceId,
        /// Without one the sender has to log in.
        delivery_key: Option<[u8; 32]>,
        envelope: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    DeliveryKeyInvalid,
    /// The server does not know the device, or its queue is full.
    Unreachable,
    /// The account does not exist any more.
    Deleted,
    TooMany {
        retry_after: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The body is the chat, once the package has been taken.
    Request,
    Accept,
    Card,
    CardWanted,
    /// The body is the secret.
    Verify,
    /// The body is the id of the message.
    Confirm,
    /// Repeats the renewal without a message.
    Renewal,
}

impl Kind {
    const STORED: [(Kind, &str); 7] = [
        (Kind::Request, "request"),
        (Kind::Accept, "accept"),
        (Kind::Card, "card"),
        (Kind::CardWanted, "card_wanted"),
        (Kind::Verify, "verify"),
        (Kind::Confirm, "confirm"),
        (Kind::Renewal, "renewal"),
    ];

    fn name(self) -> &'static str {
        let found = Kind::STORED.iter().find(|(kind, _)| *kind == self);
        found.expect("every kind has a name").1
    }

    /// Whether the other side answers with `Confirm`.
    fn is_confirmed(self) -> bool {
        matches!(self, Kind::Accept | Kind::Card | Kind::Verify)
    }
}

pub(crate) struct Stored {
    id: i64,
    account: AccountId,
    /// `None` was written by a newer version of the app.
    kind: Option<Kind>,
    message_id: MessageId,
    body: Option<[u8; 16]>,
    due: i64,
    locked_until: i64,
    attempts: u32,
    /// Delivered, but not confirmed.
    waits: bool,
}

const COLUMNS: &str = "id, account, kind, message_id, body, due, locked_until, attempts, waits";

fn read(r: &SqlRow) -> rusqlite::Result<Stored> {
    let kind: String = r.get(2)?;
    Ok(Stored {
        id: r.get(0)?,
        account: r.get(1)?,
        kind: Kind::STORED
            .iter()
            .find(|(_, name)| *name == kind)
            .map(|(k, _)| *k),
        message_id: r.get(3)?,
        body: r.get(4)?,
        due: r.get(5)?,
        locked_until: r.get(6)?,
        attempts: r.get(7)?,
        waits: r.get(8)?,
    })
}

fn load(tx: &Connection, id: i64) -> Result<Option<Stored>, ChatError> {
    let sql = format!("SELECT {COLUMNS} FROM tasks WHERE id = ?1");
    Ok(tx.query_row(&sql, [id], read).optional()?)
}

/// Replaces a task that says the same.
pub(crate) fn enqueue(
    tx: &Connection,
    account: &AccountId,
    kind: Kind,
    body: Option<&[u8; 16]>,
    now: i64,
) -> Result<(), ChatError> {
    tx.execute(
        "DELETE FROM tasks WHERE account = ?1 AND kind = ?2 AND (kind NOT IN ('verify', 'confirm') OR body = ?3)",
        (account, kind.name(), body),
    )?;
    tx.execute(
        "INSERT INTO tasks (account, kind, message_id, body, due) VALUES (?1, ?2, ?3, ?4, ?5)",
        (account, kind.name(), random_id(), body, now),
    )?;
    Ok(())
}

pub(crate) fn drop_kind(tx: &Connection, account: &AccountId, kind: Kind) -> Result<(), ChatError> {
    let sql = "DELETE FROM tasks WHERE account = ?1 AND kind = ?2";
    tx.execute(sql, (account, kind.name()))?;
    Ok(())
}

pub(crate) fn drop_all(tx: &Connection, account: &AccountId) -> Result<(), ChatError> {
    tx.execute("DELETE FROM tasks WHERE account = ?1", [account])?;
    Ok(())
}

/// The message has arrived and is not sent again.
pub(crate) fn confirmed(tx: &Connection, account: &AccountId, id: &MessageId) -> Result<(), ChatError> {
    let sql = "DELETE FROM tasks WHERE account = ?1 AND message_id = ?2";
    tx.execute(sql, (account, id))?;
    Ok(())
}

fn postpone(tx: &Connection, id: i64, due: i64) -> Result<(), ChatError> {
    let sql = "UPDATE tasks SET due = ?2, locked_until = 0 WHERE id = ?1";
    tx.execute(sql, (id, due))?;
    Ok(())
}

pub(crate) fn request_of(tx: &Connection, account: &AccountId) -> Result<Option<Stored>, ChatError> {
    let sql = format!("SELECT {COLUMNS} FROM tasks WHERE account = ?1 AND kind = 'request'");
    Ok(tx.query_row(&sql, [account], read).optional()?)
}

/// The account does not exist any more.
fn gone(tx: &Connection, row: &mut Row) -> Result<(), ChatError> {
    row.gone = true;
    row.route = Route::Ok;
    drop_all(tx, &row.account)?;
    row.save(tx)
}

/// Finds the next thing to do and marks it as handed out.
///
/// `failing` is the task that an error belongs to.
fn choose(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    now: i64,
    failing: &mut Option<i64>,
) -> Result<Option<Task>, ChatError> {
    if account::state(tx)? != AccountState::Active {
        return Ok(None);
    }
    contacts::purge(tx, now)?;
    let (address, changed) = address::current(tx, mls, now)?;
    if changed {
        contacts::send_cards(tx, now)?;
    }
    if !address.published {
        if address.locked_until > now {
            return Ok(None);
        }
        tx.execute("UPDATE address SET locked_until = ?1", [now + LEASE])?;
        return Ok(Some(Task::PublishAddress {
            envelope_key: mls.sign_envelope_key(tx, &address.public)?,
            delivery_hash: address::hash(&address.delivery_key),
            keep_previous: address.keep_previous,
        }));
    }
    if let Some(mut row) = Row::next_lookup(tx, now)? {
        row.locked_until = now + LEASE;
        row.save(tx)?;
        return Ok(Some(Task::FetchAddress { account: row.account }));
    }
    if let Some(account) = held::next_lookup(tx, now)? {
        return Ok(Some(Task::FetchAddress { account }));
    }
    let sql = format!("SELECT {COLUMNS} FROM tasks ORDER BY kind != 'card_wanted', id");
    let tasks: Vec<Stored> = tx.prepare(&sql)?.query_map([], read)?.collect::<Result<_, _>>()?;
    // The tasks of one contact are done strictly one after the other.
    let mut busy: Vec<AccountId> = Vec::new();
    for task in tasks {
        if busy.contains(&task.account) || (task.waits && task.due > now && task.locked_until <= now) {
            continue;
        }
        let Some(kind) = task.kind else {
            continue;
        };
        let Some(mut row) = Row::load(tx, &task.account)? else {
            drop_all(tx, &task.account)?;
            continue;
        };
        let possible = match kind {
            Kind::CardWanted => matches!(row.route, Route::Ok | Route::CardWanted),
            Kind::Request => row.route == Route::Ok,
            _ => row.route == Route::Ok && row.delivery_key.is_some(),
        };
        if !possible || task.due > now || task.locked_until > now {
            busy.push(task.account);
            continue;
        }
        *failing = Some(task.id);
        if kind == Kind::Request && task.body.is_none() {
            lock(tx, task.id, now)?;
            return Ok(Some(Task::TakePackage {
                account: task.account,
            }));
        }
        let Some(content) = content(tx, mls, &task, kind, &row)? else {
            tx.execute("DELETE FROM tasks WHERE id = ?1", [task.id])?;
            continue;
        };
        let chat = if kind == Kind::Request {
            task.body
        } else {
            row.chat
        };
        let chat = chat.ok_or(ChatError::UnknownChat)?;
        if let Message::Content(
            Content::Request { card, .. }
            | Content::Accept(card)
            | Content::Card(card)
            | Content::CardWanted(card),
        ) = &content
        {
            row.sent_version = card.version;
            row.save(tx)?;
        }
        let message = match content {
            Message::Content(content) => Some(content.encode(&task.message_id)),
            Message::None => None,
        };
        let envelope = seal(tx, mls, &row, &chat, message.as_deref())?;
        lock(tx, task.id, now)?;
        return Ok(Some(Task::Deliver {
            id: task.id,
            device: row.device.ok_or(ChatError::UnknownContact)?,
            delivery_key: match kind {
                Kind::Request | Kind::CardWanted => None,
                _ => row.delivery_key,
            },
            envelope,
        }));
    }
    Ok(None)
}

enum Message {
    Content(Content),
    /// Only what is attached to every packet anyway.
    None,
}

/// What to send now. `None` means that the task is no longer needed.
fn content(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    task: &Stored,
    kind: Kind,
    row: &Row,
) -> Result<Option<Message>, ChatError> {
    let card = || address::card(tx, mls);
    let content = match (kind, task.body) {
        (Kind::Request, _) => Content::Request {
            card: card()?,
            secret: row.secret,
        },
        (Kind::Accept, _) => Content::Accept(card()?),
        (Kind::Card, _) => Content::Card(card()?),
        (Kind::CardWanted, _) => Content::CardWanted(card()?),
        (Kind::Verify, Some(secret)) => Content::Verify(secret),
        (Kind::Confirm, Some(id)) => Content::Confirm(id),
        (Kind::Verify | Kind::Confirm, None) => return Ok(None),
        (Kind::Renewal, _) => {
            let sql = "SELECT pending_renewal IS NOT NULL FROM chats WHERE chat = ?1";
            let open: Option<bool> = tx.query_row(sql, [row.chat], |r| r.get(0)).optional()?;
            return Ok((open == Some(true)).then_some(Message::None));
        }
    };
    Ok(Some(Message::Content(content)))
}

fn lock(tx: &Connection, id: i64, now: i64) -> Result<(), ChatError> {
    let sql = "UPDATE tasks SET locked_until = ?2 WHERE id = ?1";
    tx.execute(sql, (id, now + LEASE))?;
    Ok(())
}

impl ChatEngine {
    /// What to do next, if anything. The same task is not handed out again for 5 minutes, unless the
    /// app reports a result or calls `release_tasks`.
    pub fn next_task(&mut self, now: i64) -> Result<Option<Task>, ChatError> {
        let tx = write(&mut self.db)?;
        let mut failing = None;
        match choose(&tx, &*self.mls, now, &mut failing) {
            Ok(task) => {
                tx.commit()?;
                Ok(task)
            }
            Err(e) => {
                tx.rollback()?;
                // One task that cannot be done must not stop all others.
                if let Some(id) = failing.filter(|_| !e.is_temporary()) {
                    postpone(&self.db, id, now + DAY)?;
                }
                Err(e)
            }
        }
    }

    /// Forgets which tasks were handed out. For the start of a run, when no other run is active.
    pub fn release_tasks(&mut self) -> Result<(), ChatError> {
        Ok(self.db.execute_batch(
            "BEGIN IMMEDIATE;
             UPDATE tasks SET locked_until = 0; UPDATE contacts SET locked_until = 0;
             UPDATE address SET locked_until = 0; UPDATE held_requests SET locked_until = 0;
             COMMIT;",
        )?)
    }

    /// The server handed out what is needed to start a chat.
    pub fn package_taken(
        &mut self,
        account: &AccountId,
        record: &[u8],
        envelope_key: &[u8],
        package: &[u8],
        now: i64,
    ) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        let done = take(&tx, &*self.mls, account, record, envelope_key, package, now);
        match done {
            Ok(()) => Ok(tx.commit()?),
            Err(e) => {
                tx.rollback()?;
                self.try_later(account, &e, now)?;
                Err(e)
            }
        }
    }

    /// The current keys of a contact, after something could not be delivered.
    pub fn address_fetched(
        &mut self,
        account: &AccountId,
        record: &[u8],
        envelope_key: &[u8],
        now: i64,
    ) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        match contacts::address_fetched(&tx, &*self.mls, account, record, envelope_key, now) {
            Ok(()) => Ok(tx.commit()?),
            Err(e) => {
                tx.rollback()?;
                self.try_later(account, &e, now)?;
                Err(e)
            }
        }
    }

    /// The server's answer was useless. Another one may be better.
    fn try_later(&mut self, account: &AccountId, why: &ChatError, now: i64) -> Result<(), ChatError> {
        match why.is_temporary() {
            true => Ok(()),
            false => self.lookup_failed(account, Failure::Unreachable, now),
        }
    }

    /// `TakePackage` or `FetchAddress` did not work.
    pub fn lookup_failed(&mut self, account: &AccountId, why: Failure, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        match why {
            Failure::Deleted => held::drop_all(&tx, &*self.mls, account)?,
            Failure::TooMany { retry_after } => held::postpone(&tx, account, now + retry_after)?,
            Failure::Unreachable | Failure::DeliveryKeyInvalid => {
                held::not_found(&tx, &*self.mls, account, now)?
            }
        }
        let Some(mut row) = Row::load(&tx, account)? else {
            return Ok(tx.commit()?);
        };
        let due = match why {
            Failure::Deleted => {
                gone(&tx, &mut row)?;
                return Ok(tx.commit()?);
            }
            Failure::TooMany { retry_after } => now + retry_after,
            Failure::Unreachable | Failure::DeliveryKeyInvalid => now + RETRY,
        };
        if row.route.needs_lookup() {
            (row.route_due, row.locked_until) = (due, 0);
            row.save(&tx)?;
        } else if let Some(task) = request_of(&tx, account)?.filter(|t| t.body.is_none()) {
            postpone(&tx, task.id, due)?;
        }
        Ok(tx.commit()?)
    }

    pub fn delivered(&mut self, id: i64, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        // It may have been dropped in the meantime.
        if let Some(task) = load(&tx, id)? {
            let kind = task.kind.filter(|kind| kind.is_confirmed());
            if kind.is_some() && task.attempts + 1 < MAX_ATTEMPTS {
                tx.execute(
                    "UPDATE tasks SET attempts = attempts + 1, waits = 1, due = ?2, locked_until = 0
                     WHERE id = ?1",
                    (id, now + REPEAT),
                )?;
            } else {
                tx.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
            }
            if task.kind == Some(Kind::Request) {
                let sql = "UPDATE contacts SET requested_at = ?2 WHERE account = ?1";
                tx.execute(sql, (task.account, now))?;
            }
        }
        Ok(tx.commit()?)
    }

    pub fn delivery_failed(&mut self, id: i64, why: Failure, now: i64) -> Result<(), ChatError> {
        let tx = write(&mut self.db)?;
        let Some(task) = load(&tx, id)? else {
            return Ok(());
        };
        let Some(mut row) = Row::load(&tx, &task.account)? else {
            return Ok(());
        };
        match why {
            // Sent with a login, so the server had no reason to look at a key.
            Failure::DeliveryKeyInvalid if matches!(task.kind, Some(Kind::Request | Kind::CardWanted)) => {
                postpone(&tx, id, now + RETRY)?
            }
            Failure::DeliveryKeyInvalid => {
                postpone(&tx, id, now)?;
                row.lookup(Route::KeyInvalid, now);
            }
            Failure::Unreachable if task.kind == Some(Kind::Request) => {
                // The phone was replaced after its package was handed out.
                tx.execute(
                    "UPDATE tasks SET body = NULL, due = ?2, locked_until = 0 WHERE id = ?1",
                    (id, now + RETRY),
                )?;
            }
            Failure::Unreachable => {
                postpone(&tx, id, now + RETRY)?;
                row.lookup(Route::Unreachable, now);
            }
            Failure::Deleted => gone(&tx, &mut row)?,
            Failure::TooMany { retry_after } => postpone(&tx, id, now + retry_after)?,
        }
        row.save(&tx)?;
        Ok(tx.commit()?)
    }
}

/// Starts the chat that carries a request.
fn take(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    account: &AccountId,
    record: &[u8],
    envelope_key: &[u8],
    package: &[u8],
    now: i64,
) -> Result<(), ChatError> {
    let task = request_of(tx, account)?.filter(|task| task.body.is_none());
    let (Some(task), Some(mut row)) = (task, Row::load(tx, account)?) else {
        // Not needed any more, for example because they asked at the same time.
        return Ok(());
    };
    let peer = mls.verify_record(record)?;
    if peer.account != *account {
        return Err(MlsError::Invalid("record belongs to another account".into()).into());
    }
    if !row.fits_invitation(&peer.account_key) {
        row.key_mismatch = true;
        drop_kind(tx, account, Kind::Request)?;
        return row.save(tx);
    }
    let public = mls.verify_envelope_key(envelope_key, &peer)?;
    let chat: ChatId = random_id();
    let (welcome, _) = mls.start_chat(tx, &chat, record, package)?;
    insert_chat(tx, &chat, &peer, Some(welcome))?;
    let verified = row.fingerprint.is_some() || (row.verified && row.has_key(&peer.account_key));
    row.set_peer(&peer);
    row.verified = verified;
    row.envelope_key = Some(public);
    (row.chat, row.request_chat, row.confirmed) = (Some(chat), Some(chat), false);
    row.key_mismatch = false;
    row.save(tx)?;
    row.delete_spare_chats(tx, mls)?;
    tx.execute(
        "UPDATE tasks SET body = ?2, due = ?3, locked_until = 0 WHERE id = ?1",
        (task.id, chat, now),
    )?;
    Ok(())
}
