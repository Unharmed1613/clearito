//! Runs chats on top of an MLS library.

use std::fmt;
use std::path::Path;

use clearito_mls_api::{ChatId, DeviceId, Header, MlsEngine, MlsError, Peer};
use clearito_wire::NameError;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

use crate::contacts::{self, ContactState, Row};
use crate::content::{Content, MessageId};
use crate::db::{self, DbError};
use crate::packet::{self, Packet, PacketError};
use crate::tasks::{self, Kind};
use crate::{account, address, envelope, held, invitations};

#[derive(Debug)]
pub enum ChatError {
    Db(DbError),
    Mls(MlsError),
    Packet(PacketError),
    UnknownChat,
    /// The database was created with another library or cipher suite.
    OtherLibrary(String),
    /// There is no account on this device yet.
    NoAccount,
    /// The keys of a finished account are never replaced.
    AccountExists,
    Name(NameError),
    /// The name could pass for clearito itself.
    ReservedName,
    OwnAccount,
    UnknownContact,
    /// Has to be unblocked first.
    Blocked,
    /// Only contacts who have accepted can be written to.
    NotAccepted,
    TooManyLinks,
}

impl ChatError {
    /// The database did not work, so the same call can succeed later. A packet that caused such an
    /// error must be kept.
    pub fn is_temporary(&self) -> bool {
        matches!(
            self,
            ChatError::Db(DbError::Sqlite(_)) | ChatError::Mls(MlsError::Storage(_))
        )
    }
}

impl fmt::Display for ChatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChatError::Db(e) => e.fmt(f),
            ChatError::Mls(e) => e.fmt(f),
            ChatError::Packet(e) => e.fmt(f),
            ChatError::UnknownChat => f.write_str("unknown chat"),
            ChatError::OtherLibrary(name) => write!(f, "database belongs to {name}"),
            ChatError::NoAccount => f.write_str("no account yet"),
            ChatError::AccountExists => f.write_str("there is an account already"),
            ChatError::Name(e) => e.fmt(f),
            ChatError::ReservedName => f.write_str("name is reserved"),
            ChatError::OwnAccount => f.write_str("this is the own account"),
            ChatError::UnknownContact => f.write_str("unknown contact"),
            ChatError::Blocked => f.write_str("contact is blocked"),
            ChatError::NotAccepted => f.write_str("not an accepted contact"),
            ChatError::TooManyLinks => f.write_str("too many open links"),
        }
    }
}

impl std::error::Error for ChatError {}

impl From<MlsError> for ChatError {
    fn from(e: MlsError) -> Self {
        ChatError::Mls(e)
    }
}

impl From<DbError> for ChatError {
    fn from(e: DbError) -> Self {
        ChatError::Db(e)
    }
}

impl From<rusqlite::Error> for ChatError {
    fn from(e: rusqlite::Error) -> Self {
        ChatError::Db(e.into())
    }
}

impl From<PacketError> for ChatError {
    fn from(e: PacketError) -> Self {
        ChatError::Packet(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: [u8; 16],
    pub mine: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A contact is new or looks different now.
    ContactsChanged,
    Message {
        chat: ChatId,
        id: [u8; 16],
        text: String,
    },
    /// The message in this packet had already arrived.
    Duplicate,
    /// From somebody who may not send this. Nothing of it was stored.
    Ignored,
}

/// A message on its way to the other phone.
pub struct Outgoing {
    pub device: DeviceId,
    pub delivery_key: [u8; 32],
    pub envelope: Vec<u8>,
}

/// The rules for renewing keys, per chat:
///
/// 1. Only one side may renew at a time (`may_renew`), first the one that started the chat. It renews
///    with its next message, once the other side has answered.
/// 2. The renewal is attached to every packet (`pending_renewal`) until something from the new round
///    arrives. Until then the previous round stays readable.
/// 3. Whoever applies a renewal may renew next.
///
/// So at most one renewal is ever unconfirmed, no matter what gets lost. The welcome is attached in
/// the same way (`pending_welcome`) until the other side has answered.
pub struct ChatEngine {
    pub(crate) db: Connection,
    pub(crate) mls: Box<dyn MlsEngine>,
}

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS chats (
        chat BLOB PRIMARY KEY,
        peer_account BLOB NOT NULL, peer_device BLOB NOT NULL, peer_key BLOB NOT NULL,
        may_renew INTEGER NOT NULL,
        peer_seen INTEGER NOT NULL DEFAULT 0,
        pending_welcome BLOB,
        pending_renewal BLOB,
        last_applied BLOB
    ) STRICT;
    CREATE TABLE IF NOT EXISTS messages (
        position INTEGER PRIMARY KEY AUTOINCREMENT,
        chat BLOB NOT NULL REFERENCES chats (chat) ON DELETE CASCADE,
        id BLOB NOT NULL, mine INTEGER NOT NULL, text TEXT NOT NULL,
        UNIQUE (chat, id)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS seen (
        chat BLOB NOT NULL REFERENCES chats (chat) ON DELETE CASCADE,
        hash BLOB NOT NULL, PRIMARY KEY (chat, hash)
    ) STRICT, WITHOUT ROWID;";

/// One row of `chats`.
struct State {
    may_renew: bool,
    peer_seen: bool,
    pending_welcome: Option<Vec<u8>>,
    pending_renewal: Option<Vec<u8>>,
    last_applied: Option<[u8; 32]>,
}

impl State {
    fn load(tx: &Connection, chat: &ChatId) -> Result<Option<State>, ChatError> {
        let sql = "SELECT may_renew, peer_seen, pending_welcome, pending_renewal, last_applied
                   FROM chats WHERE chat = ?1";
        let row = tx.query_row(sql, [chat], |r| {
            Ok(State {
                may_renew: r.get(0)?,
                peer_seen: r.get(1)?,
                pending_welcome: r.get(2)?,
                pending_renewal: r.get(3)?,
                last_applied: r.get(4)?,
            })
        });
        Ok(row.optional()?)
    }

    fn save(&self, tx: &Connection, chat: &ChatId) -> Result<(), ChatError> {
        tx.execute(
            "UPDATE chats SET may_renew = ?2, peer_seen = ?3, pending_welcome = ?4, pending_renewal = ?5,
             last_applied = ?6 WHERE chat = ?1",
            (
                chat,
                self.may_renew,
                self.peer_seen,
                &self.pending_welcome,
                &self.pending_renewal,
                self.last_applied,
            ),
        )?;
        Ok(())
    }

    fn packet(&self, tx: &Connection, chat: &ChatId, message: Option<Vec<u8>>) -> Result<Vec<u8>, ChatError> {
        let (welcome, renewal) = (self.pending_welcome.clone(), self.pending_renewal.clone());
        let record = match welcome {
            Some(_) => Some(account::registration(tx)?.record),
            None => None,
        };
        let packet = Packet {
            version: packet::VERSION,
            chat: *chat,
            welcome,
            record,
            renewal,
            message,
        };
        Ok(packet.encode())
    }
}

/// Kills the process here if a crash test asks for it.
#[cfg(feature = "crash-points")]
fn crash_point(name: &str) {
    if std::env::var("CLEARITO_CRASH_AT").is_ok_and(|at| at == name) {
        std::process::abort();
    }
}

#[cfg(not(feature = "crash-points"))]
fn crash_point(_: &str) {}

pub(crate) fn random_id() -> [u8; 16] {
    let mut id = [0; 16];
    getrandom::fill(&mut id).expect("the operating system provides randomness");
    id
}

pub(crate) fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl ChatEngine {
    pub fn open(path: &Path, key: &[u8; 32], mls: Box<dyn MlsEngine>) -> Result<Self, ChatError> {
        let mut db = db::open(path, key)?;
        db.execute_batch(account::SCHEMA)?;
        db.execute_batch(SCHEMA)?;
        for schema in [
            contacts::SCHEMA,
            tasks::SCHEMA,
            address::SCHEMA,
            invitations::SCHEMA,
            held::SCHEMA,
        ] {
            db.execute_batch(schema)?;
        }
        account::check_library(&db, mls.name())?;
        mls.migrate(&mut db)?;
        Ok(Self { db, mls })
    }

    pub fn key_packages(&mut self, count: usize, last_resort: bool) -> Result<Vec<Vec<u8>>, ChatError> {
        let tx = write(&mut self.db)?;
        account::registration(&tx)?;
        let packages = self.mls.key_packages(&tx, count, last_resort)?;
        tx.commit()?;
        Ok(packages)
    }

    /// Who the other side of the chat is.
    pub fn peer(&self, chat: &ChatId) -> Result<Peer, ChatError> {
        peer(&self.db, chat)
    }

    /// Stores the message and returns it in an envelope for the other phone.
    pub fn send(&mut self, chat: &ChatId, text: &str) -> Result<Outgoing, ChatError> {
        let tx = write(&mut self.db)?;
        let mls = &*self.mls;
        let mut state = State::load(&tx, chat)?.ok_or(ChatError::UnknownChat)?;
        let row = Row::load(&tx, &peer(&tx, chat)?.account)?.ok_or(ChatError::NotAccepted)?;
        let usable = row.state == ContactState::Accepted && row.chat == Some(*chat);
        let (Some(device), Some(delivery_key), true) = (row.device, row.delivery_key, usable) else {
            return Err(ChatError::NotAccepted);
        };
        if state.may_renew && state.peer_seen && state.pending_renewal.is_none() {
            state.pending_renewal = Some(mls.renew(&tx, chat)?);
            state.may_renew = false;
            state.save(&tx, chat)?;
        }
        let id = random_id();
        let content = Content::Text(text.into()).encode(&id);
        let envelope = seal(&tx, mls, &row, chat, Some(&content))?;
        crash_point("after_mls");
        tx.execute(
            "INSERT INTO messages (chat, id, mine, text) VALUES (?1, ?2, 1, ?3)",
            (chat, id, text),
        )?;
        crash_point("after_message_insert");
        crash_point("before_commit");
        tx.commit()?;
        crash_point("after_commit");
        Ok(Outgoing {
            device,
            delivery_key,
            envelope,
        })
    }

    /// Processes an envelope completely or, after an error, not at all.
    pub fn receive(&mut self, envelope: &[u8], now: i64) -> Result<Vec<Event>, ChatError> {
        let tx = write(&mut self.db)?;
        let mls = &*self.mls;
        let own = account::registration(&tx)?;
        let keys = address::privates(&tx, now)?;
        let packet = envelope::unwrap(mls, &own.device, &keys, envelope)?;
        let Packet {
            chat,
            welcome,
            record,
            renewal,
            message,
            ..
        } = Packet::decode(&packet)?;

        let known = State::load(&tx, &chat)?;
        let joined = known.is_none();
        let sender = match (&known, &record) {
            (Some(_), _) => peer(&tx, &chat)?,
            (None, Some(record)) => mls.verify_record(record)?,
            (None, None) => return Err(ChatError::UnknownChat),
        };
        let row = Row::load(&tx, &sender.account)?;
        let blocked = row.is_some_and(|row| row.state == ContactState::Blocked);
        if blocked || sender.account == own.account {
            return Ok(vec![Event::Ignored]);
        }
        let mut state = match (known, welcome.zip(record)) {
            (Some(state), _) => state,
            (None, Some((welcome, record))) => {
                let (joined, peer) = mls.join_chat(&tx, &welcome, &record)?;
                if joined != chat {
                    return Err(MlsError::Invalid("welcome belongs to another chat".into()).into());
                }
                insert_chat(&tx, &chat, &peer, None)?;
                State::load(&tx, &chat)?.ok_or(ChatError::UnknownChat)?
            }
            (None, None) => return Err(ChatError::UnknownChat),
        };

        if let Some(renewal) = renewal {
            let checksum = hash(&renewal);
            let round = Header::parse(&renewal).ok_or(MlsError::Undecryptable)?.round;
            if state.last_applied != Some(checksum) && round >= mls.round(&tx, &chat)? {
                mls.apply_renewal(&tx, &chat, &renewal)?;
                state.last_applied = Some(checksum);
                state.may_renew = true;
                // It builds on the own renewal, so the other side has applied that one.
                state.pending_renewal = None;
            }
        }

        let mut content = None;
        let mut duplicate = false;
        if let Some(message) = message {
            let new = tx.execute(
                "INSERT INTO seen (chat, hash) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                (chat, hash(&message)),
            )?;
            duplicate = new == 0;
            if !duplicate {
                let decrypted = mls.decrypt(&tx, &chat, &message)?;
                crash_point("after_mls");
                state.peer_seen = true;
                state.pending_welcome = None;
                if state.pending_renewal.is_some() {
                    if decrypted.round == mls.round(&tx, &chat)? {
                        state.pending_renewal = None;
                        mls.forget_previous_round(&tx, &chat)?;
                    } else {
                        // They are behind and need the renewal right away.
                        tasks::enqueue(&tx, &sender.account, Kind::Renewal, None, now)?;
                    }
                }
                content = Some(Content::decode(&decrypted.plaintext)?);
            }
        }
        state.save(&tx, &chat)?;

        // Last, because it may delete this chat or others.
        let events = match content {
            Some(content) => contacts::handle(&tx, mls, &sender, &chat, content, now)?,
            None if duplicate => Some(vec![Event::Duplicate]),
            None if joined => None,
            None => Some(vec![]),
        };
        crash_point("after_message_insert");
        let events = match events {
            Some(events) => events,
            // Not even the chat remains.
            None if joined => return Ok(vec![Event::Ignored]),
            None => vec![Event::Ignored],
        };
        crash_point("before_commit");
        tx.commit()?;
        crash_point("after_commit");
        Ok(events)
    }

    pub fn history(&self, chat: &ChatId) -> Result<Vec<StoredMessage>, ChatError> {
        let mut query = self
            .db
            .prepare("SELECT id, mine, text FROM messages WHERE chat = ?1 ORDER BY position")?;
        let rows = query.query_map([chat], |r| {
            Ok(StoredMessage {
                id: r.get(0)?,
                mine: r.get(1)?,
                text: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn round(&self, chat: &ChatId) -> Result<u64, ChatError> {
        let tx = self.db.unchecked_transaction()?;
        match self.mls.round(&tx, chat) {
            Err(MlsError::UnknownChat) => Err(ChatError::UnknownChat),
            other => Ok(other?),
        }
    }
}

/// Takes the write lock at once, so that nothing read in the transaction can be outdated.
pub(crate) fn write(db: &mut Connection) -> Result<Transaction<'_>, ChatError> {
    Ok(db.transaction_with_behavior(TransactionBehavior::Immediate)?)
}

fn peer(tx: &Connection, chat: &ChatId) -> Result<Peer, ChatError> {
    let sql = "SELECT peer_account, peer_device, peer_key FROM chats WHERE chat = ?1";
    let peer = tx.query_row(sql, [chat], |r| {
        Ok(Peer {
            account: r.get(0)?,
            device: r.get(1)?,
            account_key: r.get(2)?,
        })
    });
    peer.optional()?.ok_or(ChatError::UnknownChat)
}

/// Puts a message, and everything the other side may still need, into an envelope.
pub(crate) fn seal(
    tx: &Transaction,
    mls: &dyn MlsEngine,
    row: &Row,
    chat: &ChatId,
    content: Option<&[u8]>,
) -> Result<Vec<u8>, ChatError> {
    let (Some(device), Some(key)) = (&row.device, &row.envelope_key) else {
        return Err(ChatError::UnknownContact);
    };
    let state = State::load(tx, chat)?.ok_or(ChatError::UnknownChat)?;
    let message = content
        .map(|content| mls.encrypt(tx, chat, content))
        .transpose()?;
    envelope::wrap(mls, device, key, &state.packet(tx, chat, message)?)
}

/// The side that has a welcome to send started the chat and renews first.
pub(crate) fn insert_chat(
    tx: &Connection,
    chat: &ChatId,
    peer: &Peer,
    welcome: Option<Vec<u8>>,
) -> Result<(), ChatError> {
    tx.execute(
        "INSERT INTO chats (chat, peer_account, peer_device, peer_key, may_renew, pending_welcome)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (
            chat,
            peer.account,
            peer.device,
            &peer.account_key,
            welcome.is_some(),
            welcome,
        ),
    )?;
    Ok(())
}

pub(crate) fn delete_chat(tx: &Transaction, mls: &dyn MlsEngine, chat: &ChatId) -> Result<(), ChatError> {
    mls.delete_chat(tx, chat)?;
    tx.execute("DELETE FROM chats WHERE chat = ?1", [chat])?;
    Ok(())
}

/// Stores a received message.
pub(crate) fn store(tx: &Connection, chat: &ChatId, id: &MessageId, text: &str) -> Result<Event, ChatError> {
    let new = tx.execute(
        "INSERT INTO messages (chat, id, mine, text) VALUES (?1, ?2, 0, ?3) ON CONFLICT DO NOTHING",
        (chat, id, text),
    )?;
    if new == 0 {
        return Ok(Event::Duplicate);
    }
    Ok(Event::Message {
        chat: *chat,
        id: *id,
        text: text.to_owned(),
    })
}
