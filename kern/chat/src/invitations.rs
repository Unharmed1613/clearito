//! QR codes and links that let somebody become a checked contact.

use clearito_mls_api::DeviceRecord;
use clearito_wire::Invitation;
use rusqlite::{Connection, OptionalExtension};

use crate::account;
use crate::contacts::{ContactState, Row, accept_request, restart_request};
use crate::engine::{ChatEngine, ChatError, hash, random_id, write};
use crate::tasks::{self, Kind};

const HOUR: i64 = 3600;
/// The app shows a code for 10 minutes. The phone that scans it may be offline for a while.
const CODE_VALID: i64 = HOUR;
pub const LINK_VALID: i64 = 7 * 24 * HOUR;
const MAX_LINKS: i64 = 20;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS invitations (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL, secret BLOB NOT NULL UNIQUE, expires INTEGER NOT NULL
    ) STRICT;";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvitationKind {
    /// A QR code, shown to somebody nearby.
    Code,
    /// Sent to somebody.
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLink {
    pub id: i64,
    pub expires: i64,
}

/// What opening an invitation led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    OwnAccount,
    AlreadyVerified,
    /// A contact is checked now.
    Verified,
    /// The rest needs the server.
    Requested,
}

pub(crate) fn is_open(tx: &Connection, secret: Option<&[u8; 16]>, now: i64) -> Result<bool, ChatError> {
    let sql = "SELECT 1 FROM invitations WHERE secret = ?1 AND expires > ?2";
    Ok(tx.query_row(sql, (secret, now), |_| Ok(())).optional()?.is_some())
}

/// Uses the secret up. Returns whether it was valid.
pub(crate) fn redeem(tx: &Connection, secret: &[u8; 16], now: i64) -> Result<bool, ChatError> {
    let sql = "DELETE FROM invitations WHERE secret = ?1 AND expires > ?2";
    Ok(tx.execute(sql, (secret, now))? > 0)
}

fn purge(tx: &Connection, now: i64) -> Result<(), ChatError> {
    tx.execute("DELETE FROM invitations WHERE expires <= ?1", [now])?;
    Ok(())
}

impl ChatEngine {
    pub fn invite(&mut self, kind: InvitationKind, now: i64) -> Result<Invitation, ChatError> {
        let tx = write(&mut self.db)?;
        let own = account::registration(&tx)?;
        purge(&tx, now)?;
        let (name, valid) = match kind {
            InvitationKind::Code => ("code", CODE_VALID),
            InvitationKind::Link => ("link", LINK_VALID),
        };
        let sql = "SELECT count(*) FROM invitations WHERE kind = 'link'";
        let links: i64 = tx.query_row(sql, [], |r| r.get(0))?;
        if kind == InvitationKind::Link && links >= MAX_LINKS {
            return Err(ChatError::TooManyLinks);
        }
        let secret = random_id();
        tx.execute(
            "INSERT INTO invitations (kind, secret, expires) VALUES (?1, ?2, ?3)",
            (name, secret, now + valid),
        )?;
        tx.commit()?;
        Ok(Invitation {
            account: own.account,
            fingerprint: hash(&DeviceRecord::decode(&own.record)?.account_key),
            secret,
        })
    }

    /// Whether nobody has used the invitation yet.
    pub fn invitation_is_open(&self, secret: &[u8; 16], now: i64) -> Result<bool, ChatError> {
        is_open(&self.db, Some(secret), now)
    }

    pub fn open_links(&self, now: i64) -> Result<Vec<OpenLink>, ChatError> {
        purge(&self.db, now)?;
        let sql = "SELECT id, expires FROM invitations WHERE kind = 'link' ORDER BY id";
        let mut query = self.db.prepare(sql)?;
        let links = query.query_map([], |r| {
            Ok(OpenLink {
                id: r.get(0)?,
                expires: r.get(1)?,
            })
        })?;
        Ok(links.collect::<Result<_, _>>()?)
    }

    pub fn withdraw(&mut self, id: i64) -> Result<(), ChatError> {
        self.db.execute("DELETE FROM invitations WHERE id = ?1", [id])?;
        Ok(())
    }

    /// What happens after scanning a code or opening a link.
    pub fn open_invitation(&mut self, invitation: &Invitation, now: i64) -> Result<Opened, ChatError> {
        let tx = write(&mut self.db)?;
        let mls = &*self.mls;
        if account::registration(&tx)?.account == invitation.account {
            return Ok(Opened::OwnAccount);
        }
        let row = Row::load(&tx, &invitation.account)?;
        let mut row = row.unwrap_or_else(|| Row::new(invitation.account, ContactState::Declined, now));
        let known = row.account_key.as_ref().map(|key| hash(key));
        let matches = known == Some(invitation.fingerprint);
        let verified_before = row.verified && matches;
        // What to check the key against, and what proves the invitation.
        let remember = |row: &mut Row| {
            row.fingerprint = Some(invitation.fingerprint);
            row.secret = Some(invitation.secret);
            row.key_mismatch = false;
        };
        let opened = match row.state {
            ContactState::Blocked => return Err(ChatError::Blocked),
            ContactState::Accepted | ContactState::Incoming if matches => {
                (row.verified, row.new_phone, row.key_mismatch) = (true, false, false);
                if row.state == ContactState::Incoming {
                    accept_request(&tx, &mut row, now)?;
                }
                if row.delivery_key.is_some() {
                    tasks::enqueue(&tx, &row.account, Kind::Verify, Some(&invitation.secret), now)?;
                } else {
                    // The request to a new phone is still open. A new one carries the secret.
                    remember(&mut row);
                    restart_request(&tx, &mut row, now)?;
                }
                match verified_before {
                    true => Opened::AlreadyVerified,
                    false => Opened::Verified,
                }
            }
            ContactState::Accepted => {
                remember(&mut row);
                row.check_address(now);
                Opened::Requested
            }
            ContactState::Requested => {
                remember(&mut row);
                restart_request(&tx, &mut row, now)?;
                Opened::Requested
            }
            ContactState::Incoming | ContactState::Declined => {
                // An open request with another key does not come from the person with this code.
                row.delete_chats(&tx, mls)?;
                let own_name = row.own_name.take();
                row = Row::new(invitation.account, ContactState::Requested, now);
                row.own_name = own_name;
                remember(&mut row);
                restart_request(&tx, &mut row, now)?;
                Opened::Requested
            }
        };
        row.save(&tx)?;
        tx.commit()?;
        Ok(opened)
    }
}
