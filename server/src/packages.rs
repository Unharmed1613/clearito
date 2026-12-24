//! Key packages and the queue of each device. Nobody who takes or delivers something is stored.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use clearito_wire::api::{ErrorCode, PackagesLeft, Queued, StorePackages, Taken, from_hex};
use clearito_wire::{DeviceId, ENVELOPE_SIZES};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::accounts::Session;
use crate::address::{Permission, envelope_key};
use crate::error::{ApiError, Body, Raw};
use crate::limits::Limit;
use crate::{App, DAY, MAX_PACKAGES_BODY, days, full_hour, random};

const MAX_PACKAGE: usize = 16 * 1024;
const MAX_PACKAGES: usize = 100;
/// OpenMLS refuses packages after 84 days.
const PACKAGE_DAYS: i64 = 80;
/// Matches the number of lost messages that the app can skip.
const MAX_QUEUE: i64 = 5000;
/// The app asks again until nothing is left.
const MAX_FETCH: i64 = 100;

pub(crate) fn id(text: &str) -> Result<[u8; 16], ApiError> {
    from_hex(text).ok_or(ErrorCode::BadRequest.into())
}

pub(crate) fn device_exists(accounts: &Connection, device: &DeviceId) -> rusqlite::Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM devices WHERE device = ?1)";
    accounts.query_row(sql, [device], |r| r.get(0))
}

impl App {
    pub(crate) fn packages_left(
        &self,
        queue: &Connection,
        device: &DeviceId,
    ) -> rusqlite::Result<u32> {
        queue.query_row(
            "SELECT count(*) FROM packages WHERE device = ?1 AND NOT last_resort AND expires > ?2",
            (device, self.now()),
            |r| r.get(0),
        )
    }

    pub(crate) fn delete_queues(&self, devices: &[DeviceId]) -> rusqlite::Result<()> {
        let mut db = self.queue();
        let tx = db.transaction()?;
        for device in devices {
            tx.execute("DELETE FROM packages WHERE device = ?1", [device])?;
            tx.execute("DELETE FROM queue WHERE device = ?1", [device])?;
            tx.execute("DELETE FROM addresses WHERE device = ?1", [device])?;
        }
        tx.commit()
    }
}

pub(crate) async fn store(
    State(app): State<App>,
    session: Session,
    Body(body): Body<StorePackages, MAX_PACKAGES_BODY>,
) -> Result<Json<PackagesLeft>, ApiError> {
    if body
        .packages
        .iter()
        .chain(&body.last_resort)
        .any(|p| p.0.len() > MAX_PACKAGE)
    {
        return Err(ErrorCode::TooLarge.into());
    }
    let accounts = app.accounts();
    if !device_exists(&accounts, &session.device)? {
        return Err(ErrorCode::SessionInvalid.into());
    }
    let mut db = app.queue();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let left = app.packages_left(&tx, &session.device)?;
    if left as usize + body.packages.len() > MAX_PACKAGES {
        return Err(ErrorCode::TooMany.into());
    }
    let expires = full_hour(app.now() + PACKAGE_DAYS * DAY);
    if body.last_resort.is_some() {
        tx.execute(
            "DELETE FROM packages WHERE device = ?1 AND last_resort",
            [session.device],
        )?;
    }
    let single_use = body.packages.iter().map(|p| (p, false));
    for (package, last_resort) in single_use.chain(body.last_resort.iter().map(|p| (p, true))) {
        tx.execute(
            "INSERT INTO packages (device, last_resort, package, expires) VALUES (?1, ?2, ?3, ?4)",
            (session.device, last_resort, &package.0, expires),
        )?;
    }
    let left = app.packages_left(&tx, &session.device)?;
    tx.commit()?;
    Ok(Json(PackagesLeft { left }))
}

/// Hands out a key package, so that the caller can start a chat. Single-use ones come first.
pub(crate) async fn take(
    State(app): State<App>,
    session: Session,
    Path(account): Path<String>,
) -> Result<Json<Taken>, ApiError> {
    let account = id(&account)?;
    let accounts = app.accounts();
    let mut db = app.queue();
    app.count(&session.account, Limit::Take, 1)?;
    let (device, record) = app.find_device(&accounts, &account)?;
    let envelope_key = envelope_key(&db, &device)?.ok_or(ErrorCode::Unreachable)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: Option<(i64, bool, Vec<u8>)> = tx
        .query_row(
            "SELECT position, last_resort, package FROM packages WHERE device = ?1 AND expires > ?2
             ORDER BY last_resort, position LIMIT 1",
            (device, app.now()),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (position, last_resort, package) = found.ok_or(ErrorCode::Unreachable)?;
    if !last_resort {
        tx.execute("DELETE FROM packages WHERE position = ?1", [position])?;
    }
    tx.commit()?;
    Ok(Json(Taken {
        device,
        record,
        package,
        envelope_key,
    }))
}

/// With a delivery key the server does not learn who sends. A login is only needed for a request or
/// when the key is out of date, and is not stored.
pub(crate) async fn deliver(
    State(app): State<App>,
    permission: Permission,
    Path(device): Path<String>,
    Raw(envelope): Raw,
) -> Result<StatusCode, ApiError> {
    let device = id(&device)?;
    if !ENVELOPE_SIZES.contains(&envelope.len()) {
        return Err(ErrorCode::BadRequest.into());
    }
    let accounts = app.accounts();
    if !device_exists(&accounts, &device)? {
        return Err(ErrorCode::Unreachable.into());
    }
    let db = app.queue();
    if let Permission::DeliveryKey(key) = &permission {
        app.check_delivery_key(&db, &device, key)?;
    }
    let sql = "SELECT count(*) FROM queue WHERE device = ?1";
    if db.query_row(sql, [device], |r| r.get::<_, i64>(0))? >= MAX_QUEUE {
        return Err(ErrorCode::TooMany.into());
    }
    if let Permission::Login(session) = &permission {
        app.count(&session.account, Limit::Delivery, 1)?;
    }
    let expires = full_hour(app.now() + days(app.settings().queue_days));
    db.execute(
        "INSERT INTO queue (device, id, packet, expires) VALUES (?1, ?2, ?3, ?4)",
        (device, random::<16>(), &envelope[..], expires),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

/// The oldest packets for the own device. They stay until the device deletes them.
pub(crate) async fn waiting(
    State(app): State<App>,
    session: Session,
) -> Result<Json<Vec<Queued>>, ApiError> {
    let db = app.queue();
    let mut query = db.prepare_cached(
        "SELECT id, packet FROM queue WHERE device = ?1 AND expires > ?2 ORDER BY position LIMIT ?3",
    )?;
    let rows = query.query_map((session.device, app.now(), MAX_FETCH), |r| {
        Ok(Queued {
            id: r.get(0)?,
            packet: r.get(1)?,
        })
    })?;
    Ok(Json(rows.collect::<Result<_, _>>()?))
}

/// Deleting something twice is fine, because the answer may have got lost.
pub(crate) async fn remove(
    State(app): State<App>,
    session: Session,
    Path(packet): Path<String>,
) -> Result<StatusCode, ApiError> {
    app.queue().execute(
        "DELETE FROM queue WHERE id = ?1 AND device = ?2",
        (id(&packet)?, session.device),
    )?;
    Ok(StatusCode::NO_CONTENT)
}
