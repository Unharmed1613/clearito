//! The keys others need to reach a device. The server only knows a checksum of the delivery key.

use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use clearito_wire::api::{Address, Blob, ErrorCode, SetAddress};
use clearito_wire::{AccountId, DeviceId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::accounts::{Session, is_deleted};
use crate::error::{ApiError, Body};
use crate::limits::Limit;
use crate::packages::{device_exists, id};
use crate::{App, days, full_hour};

const MAX_ENVELOPE_KEY: usize = 8 * 1024;

/// How somebody proves that they may put something into a queue.
pub(crate) enum Permission {
    /// Says nothing about who it is.
    DeliveryKey([u8; 32]),
    Login(Session),
}

impl FromRequestParts<App> for Permission {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, ApiError> {
        let key = parts.headers.get("Delivery-Key");
        match (key, parts.headers.contains_key(AUTHORIZATION)) {
            (Some(key), false) => {
                let key = key.to_str().map_err(|_| ErrorCode::BadRequest)?;
                let key = Blob::from_base64(key).and_then(|key| key.0.try_into().ok());
                Ok(Permission::DeliveryKey(key.ok_or(ErrorCode::BadRequest)?))
            }
            (None, true) => Session::from_request_parts(parts, app)
                .await
                .map(Permission::Login),
            _ => Err(ErrorCode::BadRequest.into()),
        }
    }
}

impl App {
    /// Finds the device of an account.
    pub(crate) fn find_device(
        &self,
        accounts: &Connection,
        account: &AccountId,
    ) -> Result<(DeviceId, Vec<u8>), ApiError> {
        let sql = "SELECT device, record FROM devices WHERE account = ?1";
        let device = accounts.query_row(sql, [account], |r| Ok((r.get(0)?, r.get(1)?)));
        match device.optional()? {
            Some(device) => Ok(device),
            None if is_deleted(accounts, account)? => Err(ErrorCode::Deleted.into()),
            None => Err(ErrorCode::Unreachable.into()),
        }
    }

    pub(crate) fn check_delivery_key(
        &self,
        queue: &Connection,
        device: &DeviceId,
        key: &[u8; 32],
    ) -> Result<(), ApiError> {
        type Hashes = ([u8; 32], Option<[u8; 32]>, Option<i64>);
        let sql =
            "SELECT delivery_hash, previous_hash, previous_until FROM addresses WHERE device = ?1";
        let found: Option<Hashes> = queue
            .query_row(sql, [device], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        let (current, previous, until) = found.ok_or(ErrorCode::Unreachable)?;
        let previous = previous.filter(|_| until.is_some_and(|until| until > self.now()));
        let hash: [u8; 32] = Sha256::digest(key).into();
        let mut valid = hash.ct_eq(&current);
        if let Some(previous) = previous {
            valid |= hash.ct_eq(&previous);
        }
        match bool::from(valid) {
            true => Ok(()),
            false => Err(ErrorCode::DeliveryKeyInvalid.into()),
        }
    }
}

pub(crate) fn envelope_key(
    queue: &Connection,
    device: &DeviceId,
) -> rusqlite::Result<Option<Vec<u8>>> {
    let sql = "SELECT envelope_key FROM addresses WHERE device = ?1";
    queue.query_row(sql, [device], |r| r.get(0)).optional()
}

/// Repeating a request changes nothing, because the answer may have got lost.
pub(crate) async fn set(
    State(app): State<App>,
    session: Session,
    Body(body): Body<SetAddress>,
) -> Result<StatusCode, ApiError> {
    if body.envelope_key.len() > MAX_ENVELOPE_KEY {
        return Err(ErrorCode::TooLarge.into());
    }
    let accounts = app.accounts();
    if !device_exists(&accounts, &session.device)? {
        return Err(ErrorCode::SessionInvalid.into());
    }
    let mut db = app.queue();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if body.keep_previous {
        let until = full_hour(app.now() + days(app.settings().previous_key_days));
        tx.execute(
            "UPDATE addresses SET previous_hash = delivery_hash, previous_until = ?3
             WHERE device = ?1 AND delivery_hash != ?2",
            (session.device, body.delivery_hash, until),
        )?;
    } else {
        tx.execute(
            "UPDATE addresses SET previous_hash = NULL, previous_until = NULL WHERE device = ?1",
            [session.device],
        )?;
    }
    tx.execute(
        "INSERT INTO addresses (device, envelope_key, delivery_hash) VALUES (?1, ?2, ?3)
         ON CONFLICT DO UPDATE SET envelope_key = ?2, delivery_hash = ?3",
        (session.device, &body.envelope_key, body.delivery_hash),
    )?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// For contacts whose delivery key is out of date.
pub(crate) async fn get(
    State(app): State<App>,
    session: Session,
    Path(account): Path<String>,
) -> Result<Json<Address>, ApiError> {
    let account = id(&account)?;
    let accounts = app.accounts();
    let queue = app.queue();
    app.count(&session.account, Limit::Lookup, 1)?;
    let (device, record) = app.find_device(&accounts, &account)?;
    let envelope_key = envelope_key(&queue, &device)?.ok_or(ErrorCode::Unreachable)?;
    Ok(Json(Address {
        device,
        record,
        envelope_key,
    }))
}
