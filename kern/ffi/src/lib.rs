//! Kotlin bindings for the core.

use std::path::Path;

uniffi::setup_scaffolding!();

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum KernError {
    Failed(String),
}

impl std::fmt::Display for KernError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let KernError::Failed(text) = self;
        f.write_str(text)
    }
}

impl std::error::Error for KernError {}

/// Opens an encrypted probe database in `dir` and returns the SQLCipher version.
#[uniffi::export]
pub fn cipher_version(dir: String) -> Result<String, KernError> {
    let fail = |e: &dyn std::fmt::Display| KernError::Failed(e.to_string());
    let db = clearito_chat::db::open(&Path::new(&dir).join("probe.db"), &[7; 32]).map_err(|e| fail(&e))?;
    db.query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .map_err(|e| fail(&e))
}
