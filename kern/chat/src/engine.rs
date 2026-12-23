//! Runs chats on top of an MLS library.

use std::fmt;
use std::path::Path;

use clearito_mls_api::{ChatId, Header, MlsEngine, MlsError, Peer};
use clearito_wire::NameError;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

use crate::account;
use crate::db::{self, DbError};
use crate::packet::{self, Packet, PacketError};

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
    Joined {
        chat: ChatId,
    },
    Message {
        chat: ChatId,
        id: [u8; 16],
        text: String,
    },
    /// The message in this packet had already arrived.
    Duplicate,
    /// The other device is behind and needs this packet right away.
    SendNow {
        chat: ChatId,
        packet: Vec<u8>,
    },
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

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl ChatEngine {
    pub fn open(path: &Path, key: &[u8; 32], mls: Box<dyn MlsEngine>) -> Result<Self, ChatError> {
        let mut db = db::open(path, key)?;
        db.execute_batch(account::SCHEMA)?;
        db.execute_batch(SCHEMA)?;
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

    /// `record` and `key_package` of the other device, as the server handed them out.
    pub fn start(&mut self, record: &[u8], key_package: &[u8]) -> Result<ChatId, ChatError> {
        let chat = random_id();
        let tx = write(&mut self.db)?;
        account::registration(&tx)?;
        let (welcome, peer) = self.mls.start_chat(&tx, &chat, record, key_package)?;
        insert_chat(&tx, &chat, &peer, Some(welcome))?;
        tx.commit()?;
        Ok(chat)
    }

    /// Who the other side of the chat is.
    pub fn peer(&self, chat: &ChatId) -> Result<Peer, ChatError> {
        let sql = "SELECT peer_account, peer_device, peer_key FROM chats WHERE chat = ?1";
        let peer = self.db.query_row(sql, [chat], |r| {
            Ok(Peer {
                account: r.get(0)?,
                device: r.get(1)?,
                account_key: r.get(2)?,
            })
        });
        peer.optional()?.ok_or(ChatError::UnknownChat)
    }

    /// Stores the message and returns the encoded packet for the other device.
    pub fn send(&mut self, chat: &ChatId, text: &str) -> Result<Vec<u8>, ChatError> {
        let tx = write(&mut self.db)?;
        let mut state = State::load(&tx, chat)?.ok_or(ChatError::UnknownChat)?;
        if state.may_renew && state.peer_seen && state.pending_renewal.is_none() {
            state.pending_renewal = Some(self.mls.renew(&tx, chat)?);
            state.may_renew = false;
            state.save(&tx, chat)?;
        }
        let id = random_id();
        let message = self.mls.encrypt(&tx, chat, &[&id, text.as_bytes()].concat())?;
        let packet = state.packet(&tx, chat, Some(message))?;
        crash_point("after_mls");
        tx.execute(
            "INSERT INTO messages (chat, id, mine, text) VALUES (?1, ?2, 1, ?3)",
            (chat, id, text),
        )?;
        crash_point("after_message_insert");
        crash_point("before_commit");
        tx.commit()?;
        crash_point("after_commit");
        Ok(packet)
    }

    /// Processes a packet completely or, after an error, not at all.
    pub fn receive(&mut self, packet: &[u8]) -> Result<Vec<Event>, ChatError> {
        let Packet {
            chat,
            welcome,
            record,
            renewal,
            message,
            ..
        } = Packet::decode(packet)?;
        let tx = write(&mut self.db)?;
        let mls = &*self.mls;
        let mut events = Vec::new();

        let mut state = match (State::load(&tx, &chat)?, welcome.zip(record)) {
            (Some(state), _) => state,
            (None, Some((welcome, record))) => {
                account::registration(&tx)?;
                let (joined, peer) = mls.join_chat(&tx, &welcome, &record)?;
                if joined != chat {
                    return Err(MlsError::Invalid("welcome belongs to another chat".into()).into());
                }
                insert_chat(&tx, &chat, &peer, None)?;
                events.push(Event::Joined { chat });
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

        if let Some(message) = message {
            let new = tx.execute(
                "INSERT INTO seen (chat, hash) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                (chat, hash(&message)),
            )?;
            if new == 0 {
                events.push(Event::Duplicate);
            } else {
                let decrypted = mls.decrypt(&tx, &chat, &message)?;
                crash_point("after_mls");
                state.peer_seen = true;
                state.pending_welcome = None;
                events.push(store(&tx, &chat, &decrypted.plaintext)?);
                crash_point("after_message_insert");
                if state.pending_renewal.is_some() {
                    if decrypted.round == mls.round(&tx, &chat)? {
                        state.pending_renewal = None;
                        mls.forget_previous_round(&tx, &chat)?;
                    } else {
                        events.push(Event::SendNow {
                            chat,
                            packet: state.packet(&tx, &chat, None)?,
                        });
                    }
                }
            }
        }

        state.save(&tx, &chat)?;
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

/// The side that has a welcome to send started the chat and renews first.
fn insert_chat(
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

/// Stores a received message. The plaintext is the message id (16 bytes) and the text.
fn store(tx: &Connection, chat: &ChatId, plaintext: &[u8]) -> Result<Event, ChatError> {
    let malformed = || MlsError::Invalid("message content".into());
    let (id, text) = plaintext.split_first_chunk::<16>().ok_or_else(malformed)?;
    let text = std::str::from_utf8(text).map_err(|_| malformed())?;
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
