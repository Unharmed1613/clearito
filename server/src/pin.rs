//! The optional PIN and the waiting period for those who do not know it.

use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use clearito_wire::AccountId;
use clearito_wire::api::{ErrorCode, SetPin, StartWait, Waiting};
use rusqlite::TransactionBehavior;

use crate::accounts::{Account, Session, own_account};
use crate::error::{ApiError, Body};
use crate::{App, days, random};

/// Attempts are counted separately. Otherwise a stranger could use them up, and the owner could no
/// longer stop the takeover.
#[derive(Clone, Copy)]
pub(crate) enum Side {
    /// Somebody with an SMS code, on whatever phone.
    Outside,
    /// The phone that is logged in.
    Device,
}

pub(crate) enum Wait {
    No,
    Until(i64),
    /// Since this time the account can be recovered without the PIN.
    Over(i64),
}

impl Wait {
    pub fn until(&self) -> Option<i64> {
        match self {
            Wait::No => None,
            Wait::Until(t) | Wait::Over(t) => Some(*t),
        }
    }
}

/// Why somebody may go on. Checking a PIN takes time, so this has to be compared with the account
/// again before anything changes.
pub(crate) enum Pass {
    NoPin,
    RightPin(String),
    Waited,
}

impl Pass {
    pub fn still_fits(&self, app: &App, row: &Account) -> bool {
        match self {
            Pass::NoPin => row.pin_hash.is_none(),
            Pass::RightPin(hash) => row.pin_hash.as_ref() == Some(hash),
            Pass::Waited => matches!(app.wait(row), Wait::Over(_)),
        }
    }

    pub fn has_waited(&self) -> bool {
        matches!(self, Pass::Waited)
    }
}

impl App {
    pub(crate) fn wait(&self, row: &Account) -> Wait {
        let Some(started) = row.wait_started else {
            return Wait::No;
        };
        let over = started + days(self.settings().wait_days);
        let lapses = over + days(self.settings().wait_valid_days);
        match self.now() {
            now if now < over => Wait::Until(over),
            now if now < lapses => Wait::Over(over),
            _ => Wait::No,
        }
    }

    /// `wait_counts`: a waiting period that is over replaces the PIN.
    pub(crate) async fn check_pin(
        &self,
        account: &AccountId,
        side: Side,
        pin: Option<&str>,
        wait_counts: bool,
    ) -> Result<Pass, ApiError> {
        let column = match side {
            Side::Outside => "failures_outside",
            Side::Device => "failures_device",
        };
        let (hash, pin, left) = {
            let db = self.accounts();
            let row = Account::load(&db, account)?.ok_or(ErrorCode::ModeMismatch)?;
            let wait = self.wait(&row);
            let failures = match side {
                Side::Outside => row.failures_outside,
                Side::Device => row.failures_device,
            };
            let Some(hash) = row.pin_hash else {
                return Ok(Pass::NoPin);
            };
            if wait_counts && matches!(wait, Wait::Over(_)) {
                return Ok(Pass::Waited);
            }
            let left = self.settings().pin_attempts.saturating_sub(failures);
            if left == 0 {
                return Err(ErrorCode::PinLocked.into());
            }
            let pin = pin.filter(|pin| !pin.is_empty());
            let pin = pin.ok_or(ErrorCode::PinRequired)?.to_owned();
            if !is_pin(&pin) {
                return Err(ErrorCode::PinFormat.into());
            }
            // Counted before the check, so that guessing in parallel does not help.
            db.execute(
                &format!("UPDATE accounts SET {column} = {column} + 1 WHERE account = ?1"),
                [account],
            )?;
            (hash, pin, left - 1)
        };
        let expected = hash.clone();
        let right = self
            .with_argon2(move |argon2| {
                argon2
                    .verify_password(pin.as_bytes(), expected.as_str())
                    .is_ok()
            })
            .await?;
        if !right {
            return Err(ApiError::with_left(ErrorCode::PinWrong, left));
        }
        self.accounts().execute(
            &format!("UPDATE accounts SET {column} = 0 WHERE account = ?1 AND pin_hash = ?2"),
            (account, &hash),
        )?;
        Ok(Pass::RightPin(hash))
    }

    /// Argon2id with the parameters OWASP recommends and the PIN key as a secret. Runs outside of
    /// the locks, because it is slow on purpose.
    async fn with_argon2<T: Send + 'static>(
        &self,
        work: impl FnOnce(Argon2) -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let app = self.clone();
        let _permit = self
            .0
            .pin_checks
            .acquire()
            .await
            .map_err(ApiError::internal)?;
        tokio::task::spawn_blocking(move || {
            let params = Params::new(19 * 1024, 2, 1, None)?;
            let key = &app.0.secrets.pin_key;
            Argon2::new_with_secret(key, Algorithm::Argon2id, Version::V0x13, params).map(work)
        })
        .await
        .map_err(|_| ApiError::internal("Argon2 panicked"))?
        .map_err(ApiError::internal)
    }
}

/// Starts the waiting period, or reports the one that is already running or still valid.
pub(crate) async fn start_wait(
    State(app): State<App>,
    Body(body): Body<StartWait>,
) -> Result<Json<Waiting>, ApiError> {
    let number = app.ticket(&body.ticket)?;
    let db = app.accounts();
    let row = Account::of_number(&db, &number)?.filter(|row| row.pin_hash.is_some());
    let row = row.ok_or(ErrorCode::NoPin)?;
    if let Some(wait_until) = app.wait(&row).until() {
        return Ok(Json(Waiting { wait_until }));
    }
    let now = app.now();
    db.execute(
        "UPDATE accounts SET wait_started = ?2 WHERE account = ?1",
        (row.account, now),
    )?;
    let wait_until = now + days(app.settings().wait_days);
    Ok(Json(Waiting { wait_until }))
}

fn is_pin(text: &str) -> bool {
    (6..=12).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// Sets, changes or removes the PIN. This does not stop a takeover: that needs an SMS code too, so
/// that whoever gets a number after somebody else is not locked out for ever.
pub(crate) async fn set(
    State(app): State<App>,
    session: Session,
    Body(body): Body<SetPin>,
) -> Result<StatusCode, ApiError> {
    if let Some(new) = &body.new
        && !is_pin(new)
    {
        return Err(ErrorCode::PinFormat.into());
    }
    let pass = app
        .check_pin(
            &session.account,
            Side::Device,
            body.current.as_deref(),
            body.new.is_none(),
        )
        .await?;
    let hash = match body.new {
        None => None,
        Some(new) => {
            let salt: [u8; 16] = random();
            let hash = app
                .with_argon2(move |argon2| {
                    let hash = argon2.hash_password_with_salt(new.as_bytes(), &salt);
                    hash.map(|h| h.to_string())
                })
                .await?;
            Some(hash.map_err(ApiError::internal)?)
        }
    };
    let mut db = app.accounts();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = own_account(&tx, &session)?;
    if !pass.still_fits(&app, &row) {
        return Err(ErrorCode::PinRequired.into());
    }
    tx.execute(
        "UPDATE accounts SET pin_hash = ?2, failures_outside = 0, failures_device = 0,
         wait_started = iif(?3, NULL, wait_started) WHERE account = ?1",
        (session.account, hash, pass.has_waited()),
    )?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}
