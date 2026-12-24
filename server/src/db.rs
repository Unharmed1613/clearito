//! The two files of the server, see docs/adr/0004-server-storage.md.

use std::fmt;
use std::path::Path;

use rusqlite::Connection;

#[derive(Debug)]
pub enum DbError {
    Sqlite(rusqlite::Error),
    /// Written by a newer version of the server.
    NewerSchema,
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::Sqlite(e) => write!(f, "database error: {e}"),
            DbError::NewerSchema => f.write_str("the database belongs to a newer server"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError::Sqlite(e)
    }
}

// WITHOUT ROWID, because row numbers would reveal the order of registration.
const ACCOUNTS: &str = "
    CREATE TABLE accounts (
        account BLOB PRIMARY KEY,
        number_hash BLOB NOT NULL UNIQUE,
        findable INTEGER NOT NULL DEFAULT 0,
        last_used_month INTEGER NOT NULL,
        pin_hash TEXT,
        failures_outside INTEGER NOT NULL DEFAULT 0,
        failures_device INTEGER NOT NULL DEFAULT 0,
        wait_started INTEGER
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE devices (
        device BLOB PRIMARY KEY,
        account BLOB NOT NULL REFERENCES accounts ON DELETE CASCADE,
        login_key BLOB NOT NULL,
        record BLOB NOT NULL
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX devices_account ON devices (account);
    CREATE TABLE deleted_accounts (
        account BLOB PRIMARY KEY, until INTEGER NOT NULL
    ) STRICT, WITHOUT ROWID;";

// Times are rounded up to the hour.
const QUEUE: &str = "
    CREATE TABLE packages (
        position INTEGER PRIMARY KEY,
        device BLOB NOT NULL,
        last_resort INTEGER NOT NULL,
        package BLOB NOT NULL,
        expires INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX packages_device ON packages (device);
    CREATE TABLE queue (
        position INTEGER PRIMARY KEY AUTOINCREMENT,
        device BLOB NOT NULL,
        id BLOB NOT NULL UNIQUE,
        packet BLOB NOT NULL,
        expires INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX queue_device ON queue (device);";

/// How many phone numbers an account has looked for in a month, but not which.
const ACCOUNTS_2: &str = "
    ALTER TABLE accounts ADD COLUMN matched_month INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE accounts ADD COLUMN matched_numbers INTEGER NOT NULL DEFAULT 0;";

const QUEUE_2: &str = "
    CREATE TABLE addresses (
        device BLOB PRIMARY KEY,
        envelope_key BLOB NOT NULL,
        delivery_hash BLOB NOT NULL,
        previous_hash BLOB,
        previous_until INTEGER
    ) STRICT, WITHOUT ROWID;";

pub(crate) fn open_accounts(dir: &Path) -> Result<Connection, DbError> {
    open(&dir.join("konten.sqlite"), &[ACCOUNTS, ACCOUNTS_2])
}

pub(crate) fn open_queue(dir: &Path) -> Result<Connection, DbError> {
    open(&dir.join("warteschlange.sqlite"), &[QUEUE, QUEUE_2])
}

/// Every step leads to the next version of the schema. New files take all of them.
fn open(file: &Path, steps: &[&str]) -> Result<Connection, DbError> {
    let db = Connection::open(file)?;
    db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    db.query_row("PRAGMA secure_delete = ON", [], |_| Ok(()))?;
    db.execute_batch("PRAGMA foreign_keys = ON;")?;
    let version: u32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let missing = steps.get(version as usize..).ok_or(DbError::NewerSchema)?;
    if !missing.is_empty() {
        db.execute_batch(&format!(
            "BEGIN IMMEDIATE; {} PRAGMA user_version = {}; COMMIT;",
            missing.concat(),
            steps.len()
        ))?;
    }
    Ok(db)
}

/// Moves everything out of the WAL file, which would otherwise keep deleted data.
pub(crate) fn empty_wal(db: &Connection) -> Result<(), DbError> {
    Ok(db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)
}
