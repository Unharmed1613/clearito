//! Creating, recovering, moving and deleting accounts, and logging in.

use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use clearito_wire::api::{
    AccountStatus, Challenge, ErrorCode, Existing, LogIn, LoggedIn, Mode, PinState, Register,
    SetFindable, SetNumber,
};
use clearito_wire::{AccountId, DeviceId, login_message, month_of};
use ed25519_dalek::{Signature, VerifyingKey};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior};

use crate::address::envelope_key;
use crate::error::{ApiError, Body};
use crate::pin::{Side, Wait};
use crate::secrets::NumberHash;
use crate::{App, Clock, MINUTE, days, full_hour, hash, minutes, new_token, random};

const NONCE_MINUTES: i64 = 2;
const MAX_RECORD: usize = 16 * 1024;

/// One row of `accounts`.
pub(crate) struct Account {
    pub account: AccountId,
    pub number: NumberHash,
    findable: bool,
    pub pin_hash: Option<String>,
    pub failures_outside: u32,
    pub failures_device: u32,
    pub wait_started: Option<i64>,
}

const COLUMNS: &str = "SELECT account, number_hash, findable, pin_hash, failures_outside, failures_device, wait_started FROM accounts";

impl Account {
    fn read(r: &Row) -> rusqlite::Result<Account> {
        Ok(Account {
            account: r.get(0)?,
            number: r.get(1)?,
            findable: r.get(2)?,
            pin_hash: r.get(3)?,
            failures_outside: r.get(4)?,
            failures_device: r.get(5)?,
            wait_started: r.get(6)?,
        })
    }

    pub fn load(db: &Connection, account: &AccountId) -> rusqlite::Result<Option<Account>> {
        db.query_row(
            &format!("{COLUMNS} WHERE account = ?1"),
            [account],
            Account::read,
        )
        .optional()
    }

    pub fn of_number(db: &Connection, number: &NumberHash) -> rusqlite::Result<Option<Account>> {
        db.query_row(
            &format!("{COLUMNS} WHERE number_hash = ?1"),
            [number],
            Account::read,
        )
        .optional()
    }
}

/// Who sent a request, proven by the token.
#[derive(Clone, Copy)]
pub(crate) struct Session {
    pub account: AccountId,
    pub device: DeviceId,
}

impl FromRequestParts<App> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        let token = token
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or_default();
        let now = app.now();
        let memory = app.memory();
        let found = memory
            .sessions
            .get(&hash(token))
            .filter(|(_, expires)| *expires > now);
        Ok(found.ok_or(ErrorCode::SessionInvalid)?.0)
    }
}

pub(crate) fn is_deleted(db: &Connection, account: &AccountId) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM deleted_accounts WHERE account = ?1)",
        [account],
        |r| r.get(0),
    )
}

/// The own account, as long as the session's device still belongs to it. The token was checked when the
/// request arrived, but another phone may have taken over since then.
pub(crate) fn own_account(db: &Connection, session: &Session) -> Result<Account, ApiError> {
    let known = devices(db, &session.account)?.contains(&session.device);
    let row = Account::load(db, &session.account)?.filter(|_| known);
    Ok(row.ok_or(ErrorCode::SessionInvalid)?)
}

fn devices(db: &Connection, account: &AccountId) -> rusqlite::Result<Vec<DeviceId>> {
    let mut query = db.prepare_cached("SELECT device FROM devices WHERE account = ?1")?;
    query.query_map([account], |r| r.get(0))?.collect()
}

impl App {
    /// What somebody who has confirmed the number may know about its account.
    pub(crate) fn existing(&self, number: &NumberHash) -> Result<Option<Existing>, ApiError> {
        let Some(row) = Account::of_number(&self.accounts(), number)? else {
            return Ok(None);
        };
        let wait = self.wait(&row);
        let pin = match row.pin_hash {
            None => PinState::None,
            Some(_) if row.failures_outside >= self.settings().pin_attempts => PinState::Locked,
            Some(_) => PinState::Required,
        };
        Ok(Some(Existing {
            account: row.account,
            pin,
            wait_until: wait.until(),
            wait_over: matches!(wait, Wait::Over(_)),
        }))
    }

    /// Deletes the account inside the caller's transaction and returns its devices for `purge`.
    pub(crate) fn delete_row(
        &self,
        tx: &Connection,
        account: &AccountId,
    ) -> rusqlite::Result<Vec<DeviceId>> {
        let devices = devices(tx, account)?;
        tx.execute("DELETE FROM accounts WHERE account = ?1", [account])?;
        let settings = self.settings();
        let keep = days(settings.deleted_id_days.max(settings.keep_deleted_days));
        let until = full_hour(self.now() + keep);
        tx.execute(
            "INSERT INTO deleted_accounts (account, until) VALUES (?1, ?2)",
            (account, until),
        )?;
        Ok(devices)
    }

    /// Removes what the other file and the memory still know about devices that are gone. Called with
    /// the accounts locked, so that nobody can log in or deliver in between.
    pub(crate) fn purge(&self, _accounts: &Connection, devices: &[DeviceId]) {
        // If this fails, the next clean-up finds the leftovers. The account itself is already gone.
        if let Err(e) = self.delete_queues(devices) {
            ApiError::internal(e);
        }
        self.memory()
            .sessions
            .retain(|_, (session, _)| !devices.contains(&session.device));
    }

    fn remove_account(&self, session: &Session) -> Result<(), ApiError> {
        let mut db = self.accounts();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = own_account(&tx, session)?;
        let devices = self.delete_row(&tx, &session.account)?;
        tx.commit()?;
        self.purge(&db, &devices);
        self.drop_tickets(&[row.number], None);
        Ok(())
    }
}

/// The device is already registered with exactly these keys: the answer to the first try got lost.
fn already_done(db: &Connection, number: &NumberHash, body: &Register) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM devices d JOIN accounts a USING (account)
         WHERE d.device = ?1 AND d.account = ?2 AND d.login_key = ?3 AND d.record = ?4 AND a.number_hash = ?5)",
        (body.device, body.account, body.login_key, &body.record, number),
        |r| r.get(0),
    )
}

/// Checks that the mode fits what the number already has. Returns the account it has.
fn matching(
    db: &Connection,
    number: &NumberHash,
    body: &Register,
) -> Result<Option<Account>, ApiError> {
    let old = Account::of_number(db, number)?;
    let fits = match (body.mode, &old) {
        (Mode::Recover, Some(old)) => old.account == body.account,
        (Mode::New, None) | (Mode::Replace, Some(_)) => {
            Account::load(db, &body.account)?.is_none() && !is_deleted(db, &body.account)?
        }
        _ => false,
    };
    match fits {
        true => Ok(old),
        false => Err(ErrorCode::ModeMismatch.into()),
    }
}

pub(crate) async fn register(
    State(app): State<App>,
    Body(body): Body<Register>,
) -> Result<StatusCode, ApiError> {
    if body.record.len() > MAX_RECORD {
        return Err(ErrorCode::TooLarge.into());
    }
    if VerifyingKey::from_bytes(&body.login_key).map_or(true, |key| key.is_weak()) {
        return Err(ErrorCode::BadRequest.into());
    }
    let number = app.ticket(&body.ticket)?;
    let old = {
        let db = app.accounts();
        if already_done(&db, &number, &body)? {
            return Ok(StatusCode::NO_CONTENT);
        }
        matching(&db, &number, &body)?
    };
    let pass = match &old {
        Some(old) => Some(
            app.check_pin(&old.account, Side::Outside, body.pin.as_deref(), true)
                .await?,
        ),
        None => None,
    };

    let mut db = app.accounts();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Everything may have changed while the PIN was checked, even by a repetition of this request.
    if already_done(&tx, &number, &body)? {
        return Ok(StatusCode::NO_CONTENT);
    }
    let old = matching(&tx, &number, &body)?;
    if let Some(old) = &old
        && !pass.as_ref().is_some_and(|pass| pass.still_fits(&app, old))
    {
        return Err(ErrorCode::PinRequired.into());
    }
    let month = month_of(app.now());
    let gone = match (body.mode, &old) {
        (Mode::Recover, Some(old)) => {
            let gone = devices(&tx, &old.account)?;
            tx.execute("DELETE FROM devices WHERE account = ?1", [old.account])?;
            tx.execute(
                "UPDATE accounts SET last_used_month = ?2, failures_outside = 0, failures_device = 0,
                 wait_started = NULL, pin_hash = iif(?3, NULL, pin_hash) WHERE account = ?1",
                (old.account, month, pass.is_some_and(|pass| pass.has_waited())),
            )?;
            gone
        }
        _ => {
            let gone = match &old {
                Some(old) => app.delete_row(&tx, &old.account)?,
                None => Vec::new(),
            };
            tx.execute(
                "INSERT INTO accounts (account, number_hash, last_used_month) VALUES (?1, ?2, ?3)",
                (body.account, number, month),
            )?;
            gone
        }
    };
    let new = tx.execute(
        "INSERT INTO devices (device, account, login_key, record) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
        (body.device, body.account, body.login_key, &body.record),
    )?;
    if new == 0 {
        // The device id belongs to another account.
        return Err(ErrorCode::BadRequest.into());
    }
    tx.commit()?;
    app.purge(&db, &gone);
    app.drop_tickets(&[number], Some(&body.ticket));
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn challenge(State(app): State<App>) -> Json<Challenge> {
    let (nonce, now) = (random(), app.now());
    let mut memory = app.memory();
    if memory.nonces.len() >= 10_000 {
        memory.nonces.retain(|_, expires| *expires > now);
    }
    memory.nonces.insert(nonce, now + NONCE_MINUTES * MINUTE);
    Json(Challenge { nonce })
}

pub(crate) async fn log_in(
    State(app): State<App>,
    Body(body): Body<LogIn>,
) -> Result<Json<LoggedIn>, ApiError> {
    let now = app.now();
    let known_nonce = app.memory().nonces.remove(&body.nonce);
    if known_nonce.is_none_or(|expires| expires <= now) {
        return Err(ErrorCode::SignatureWrong.into());
    }
    let db = app.accounts();
    let key: Option<[u8; 32]> = db
        .query_row(
            "SELECT login_key FROM devices WHERE device = ?1 AND account = ?2",
            (body.device, body.account),
            |r| r.get(0),
        )
        .optional()?;
    let Some(key) = key else {
        return Err(if is_deleted(&db, &body.account)? {
            ErrorCode::Deleted.into()
        } else if Account::load(&db, &body.account)?.is_some() {
            ErrorCode::Replaced.into()
        } else {
            ErrorCode::Unknown.into()
        });
    };
    let message = login_message(&body.account, &body.device, &body.nonce);
    VerifyingKey::from_bytes(&key)
        .and_then(|key| key.verify_strict(&message, &Signature::from_bytes(&body.signature)))
        .map_err(|_| ErrorCode::SignatureWrong)?;
    let (token, hash) = new_token();
    let session = Session {
        account: body.account,
        device: body.device,
    };
    let expires = now + minutes(app.settings().session_minutes);
    // Still with the accounts locked, so the device cannot be replaced in between.
    app.memory().sessions.insert(hash, (session, expires));
    Ok(Json(LoggedIn {
        token,
        time: Clock::real(),
    }))
}

pub(crate) async fn status(
    State(app): State<App>,
    session: Session,
) -> Result<Json<AccountStatus>, ApiError> {
    let db = app.accounts();
    let row = own_account(&db, &session)?;
    let wait = app.wait(&row);
    let queue = app.queue();
    Ok(Json(AccountStatus {
        findable: row.findable,
        pin: row.pin_hash.is_some(),
        pin_locked: row.pin_hash.is_some() && row.failures_device >= app.settings().pin_attempts,
        wait_until: wait.until(),
        wait_over: matches!(wait, Wait::Over(_)),
        packages_left: app.packages_left(&queue, &session.device)?,
        address_known: envelope_key(&queue, &session.device)?.is_some(),
    }))
}

/// The app was opened. Only this counts as use, not that it logs in by itself.
pub(crate) async fn opened(
    State(app): State<App>,
    session: Session,
) -> Result<StatusCode, ApiError> {
    let db = app.accounts();
    own_account(&db, &session)?;
    db.execute(
        "UPDATE accounts SET last_used_month = ?2 WHERE account = ?1",
        (session.account, month_of(app.now())),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn set_findable(
    State(app): State<App>,
    session: Session,
    Body(body): Body<SetFindable>,
) -> Result<StatusCode, ApiError> {
    let db = app.accounts();
    own_account(&db, &session)?;
    db.execute(
        "UPDATE accounts SET findable = ?2 WHERE account = ?1",
        (session.account, body.findable),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

/// Moves the account to the number of the ticket. With the own number, this only stops a takeover.
pub(crate) async fn set_number(
    State(app): State<App>,
    session: Session,
    Body(body): Body<SetNumber>,
) -> Result<StatusCode, ApiError> {
    let number = app.ticket(&body.ticket)?;
    let other_account = |db: &Connection| -> Result<Option<Account>, ApiError> {
        Ok(Account::of_number(db, &number)?.filter(|other| other.account != session.account))
    };
    let other = other_account(&app.accounts())?;
    if other.is_some() && !body.delete_existing {
        return Err(ErrorCode::NumberInUse.into());
    }
    let own_pass = app
        .check_pin(&session.account, Side::Device, body.pin.as_deref(), false)
        .await?;
    let other_pass = match &other {
        Some(other) => Some(
            app.check_pin(
                &other.account,
                Side::Outside,
                body.existing_pin.as_deref(),
                true,
            )
            .await
            .map_err(ApiError::about_existing)?,
        ),
        None => None,
    };

    let mut db = app.accounts();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let own = own_account(&tx, &session)?;
    if !own_pass.still_fits(&app, &own) {
        return Err(ErrorCode::PinRequired.into());
    }
    let gone = match (other_account(&tx)?, other) {
        (None, _) => Vec::new(),
        (Some(now), Some(before)) if now.account == before.account => {
            if !other_pass.is_some_and(|pass| pass.still_fits(&app, &now)) {
                return Err(ErrorCode::ExistingPinRequired.into());
            }
            app.delete_row(&tx, &now.account)?
        }
        // Somebody else took the number in the meantime.
        (Some(_), _) => return Err(ErrorCode::NumberInUse.into()),
    };
    tx.execute(
        "UPDATE accounts SET number_hash = ?2, failures_outside = 0, failures_device = 0, wait_started = NULL
         WHERE account = ?1",
        (session.account, number),
    )?;
    tx.commit()?;
    app.purge(&db, &gone);
    app.drop_tickets(&[own.number, number], None);
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn delete(
    State(app): State<App>,
    session: Session,
) -> Result<StatusCode, ApiError> {
    app.remove_account(&session)?;
    Ok(StatusCode::NO_CONTENT)
}
