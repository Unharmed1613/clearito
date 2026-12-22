//! The one encrypted database that holds both the chat history and the MLS state.

use std::fmt::{self, Write};
use std::path::Path;

use rusqlite::{Connection, ErrorCode};
use zeroize::Zeroizing;

#[derive(Debug)]
pub enum DbError {
    WrongKey,
    Sqlite(rusqlite::Error),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::WrongKey => f.write_str("wrong database key"),
            DbError::Sqlite(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError::Sqlite(e)
    }
}

/// Opens or creates the database at `path`, encrypted with the raw 256-bit `key`.
pub fn open(path: &Path, key: &[u8; 32]) -> Result<Connection, DbError> {
    let db = Connection::open(path)?;
    let mut hex = Zeroizing::new(String::with_capacity(64));
    for byte in key {
        write!(hex, "{byte:02x}").expect("writing to a string cannot fail");
    }
    let pragma = Zeroizing::new(format!("PRAGMA key = \"x'{}'\";", hex.as_str()));
    db.execute_batch(&pragma)?;
    // SQLCipher only notices a wrong key when it reads the first page.
    db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|e| {
            if e.sqlite_error_code() == Some(ErrorCode::NotADatabase) {
                DbError::WrongKey
            } else {
                e.into()
            }
        })?;
    db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    db.query_row("PRAGMA secure_delete = ON", [], |_| Ok(()))?;
    db.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(path: &Path, key: &[u8; 32]) {
        let db = open(path, key).unwrap();
        db.execute_batch("CREATE TABLE t (x TEXT); INSERT INTO t VALUES ('secret text');")
            .unwrap();
    }

    #[test]
    fn file_is_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        create(&path, &[1; 32]);
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() >= 4096);
        assert_ne!(&bytes[..16], b"SQLite format 3\0");
        assert!(!bytes.windows(11).any(|w| w == b"secret text"));
    }

    #[test]
    fn wrong_key_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        create(&path, &[1; 32]);
        assert!(matches!(open(&path, &[2; 32]), Err(DbError::WrongKey)));
        let db = open(&path, &[1; 32]).unwrap();
        let x: String = db.query_row("SELECT x FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(x, "secret text");
    }

    #[test]
    fn cipher_is_active() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir.path().join("a.db"), &[1; 32]).unwrap();
        let v: String = db.query_row("PRAGMA cipher_version", [], |r| r.get(0)).unwrap();
        assert!(!v.is_empty());
        let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
        for pragma in ["secure_delete", "foreign_keys"] {
            let on: i64 = db
                .query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(on, 1, "{pragma}");
        }
    }
}
