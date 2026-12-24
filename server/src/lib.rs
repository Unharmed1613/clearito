//! The clearito server: accounts, key packages and a queue per device. It never sees a message, a
//! name or, once an SMS code is sent, a phone number.

mod accounts;
mod address;
mod cleanup;
mod clock;
mod codes;
mod db;
mod error;
mod invite_page;
mod limits;
mod matching;
mod packages;
mod pin;
mod secrets;
#[cfg(feature = "test-endpoints")]
mod testing;

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn;
use axum::routing::{delete, get, post, put};
use clearito_wire::api::ErrorCode;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use codes::Memory;
use error::ApiError;

pub use clock::Clock;
pub use db::DbError;
pub use secrets::Secrets;

const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;
const MINUTE: i64 = 60;
const MAX_BODY: usize = 64 * 1024;
const MAX_PACKAGES_BODY: usize = 1024 * 1024;
const MAX_NUMBERS_BODY: usize = 256 * 1024;

#[derive(Debug)]
pub enum StartError {
    Db(DbError),
    Secrets(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Db(e) => e.fmt(f),
            StartError::Secrets(e) => write!(f, "secrets file: {e}"),
        }
    }
}

impl std::error::Error for StartError {}

impl From<DbError> for StartError {
    fn from(e: DbError) -> Self {
        StartError::Db(e)
    }
}

#[derive(Debug)]
pub struct SmsError;

pub trait SmsSender: Send + Sync {
    /// Must not write the number or the text anywhere.
    fn send(&self, number: &str, text: &str) -> Result<(), SmsError>;
}

/// All limits and periods. The legal ones may still change.
#[derive(Debug, Clone)]
pub struct Settings {
    pub code_minutes: u32,
    pub code_attempts: u32,
    pub codes_per_hour: u32,
    pub codes_per_day: u32,
    pub ticket_minutes: u32,
    pub session_minutes: u32,
    pub pin_attempts: u32,
    /// How long somebody without the PIN has to wait.
    pub wait_days: u32,
    /// How long the account can be recovered without the PIN after that.
    pub wait_valid_days: u32,
    pub queue_days: u32,
    /// Envelopes an account may send with a login.
    pub requests_per_day: u32,
    pub takes_per_day: u32,
    pub lookups_per_day: u32,
    /// Phone numbers an account may look for.
    pub numbers_per_day: u32,
    pub numbers_per_month: u32,
    /// How long a delivery key still works after a regular change.
    pub previous_key_days: u32,
    /// How long the ids of deleted accounts are kept, so that a backup does not bring them back.
    pub deleted_id_days: u32,
    /// The same for a legal reason, if there is one.
    pub keep_deleted_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            code_minutes: 10,
            code_attempts: 5,
            codes_per_hour: 3,
            codes_per_day: 5,
            ticket_minutes: 30,
            session_minutes: 60,
            pin_attempts: 5,
            wait_days: 7,
            wait_valid_days: 7,
            queue_days: 7,
            requests_per_day: 30,
            takes_per_day: 60,
            lookups_per_day: 60,
            numbers_per_day: 3000,
            numbers_per_month: 10_000,
            previous_key_days: 7,
            deleted_id_days: 14,
            keep_deleted_days: 0,
        }
    }
}

#[derive(Clone)]
pub struct App(Arc<Inner>);

/// Whoever needs several locks takes them in the order of the fields.
struct Inner {
    accounts: Mutex<Connection>,
    queue: Mutex<Connection>,
    memory: Mutex<Memory>,
    secrets: Secrets,
    settings: Settings,
    clock: Clock,
    sms: Arc<dyn SmsSender>,
    /// Every PIN check takes 19 MB of memory.
    pin_checks: Semaphore,
}

pub fn open(
    dir: &Path,
    secrets: Secrets,
    settings: Settings,
    clock: Clock,
    sms: Arc<dyn SmsSender>,
) -> Result<App, StartError> {
    let app = App(Arc::new(Inner {
        accounts: Mutex::new(db::open_accounts(dir)?),
        queue: Mutex::new(db::open_queue(dir)?),
        memory: Mutex::default(),
        secrets,
        settings,
        clock,
        sms,
        pin_checks: Semaphore::new(4),
    }));
    app.clean_up()?;
    Ok(app)
}

/// A transaction that is dropped in a panic rolls back, so the data behind the lock is always fine.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl App {
    fn accounts(&self) -> MutexGuard<'_, Connection> {
        lock(&self.0.accounts)
    }

    fn queue(&self) -> MutexGuard<'_, Connection> {
        lock(&self.0.queue)
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        lock(&self.0.memory)
    }

    fn settings(&self) -> &Settings {
        &self.0.settings
    }

    fn now(&self) -> i64 {
        self.0.clock.now()
    }

    pub fn router(&self) -> Router {
        let v1 = Router::new()
            .route("/codes", post(codes::request))
            .route("/codes/check", post(codes::check))
            .route("/accounts", post(accounts::register))
            .route("/wait", post(pin::start_wait))
            .route("/challenge", post(accounts::challenge))
            .route("/session", post(accounts::log_in))
            .route("/account", get(accounts::status).delete(accounts::delete))
            .route("/account/opened", post(accounts::opened))
            .route("/account/findable", put(accounts::set_findable))
            .route("/account/pin", put(pin::set))
            .route("/account/number", put(accounts::set_number))
            .route("/packages", put(packages::store))
            .route("/packages/{account}/take", post(packages::take))
            .route("/address", put(address::set))
            .route("/address/{account}", get(address::get))
            .route("/contacts/match", post(matching::find))
            .route("/queue", get(packages::waiting))
            // Path parameters need the same name: a device to post to, a packet to delete.
            .route("/queue/{id}", post(packages::deliver))
            .route("/queue/{id}", delete(packages::remove));
        #[cfg(feature = "test-endpoints")]
        let v1 = v1.merge(testing::routes());
        let not_found = || async { ApiError::from(ErrorCode::NotFound) };
        Router::new()
            .nest("/v1", v1)
            .route("/i", get(invite_page::show))
            .fallback(not_found)
            .method_not_allowed_fallback(not_found)
            .layer(from_fn(error::read_first))
            .layer(DefaultBodyLimit::max(2 * MAX_PACKAGES_BODY))
            .with_state(self.clone())
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system provides randomness");
    bytes
}

/// A ticket or session token. Only its hash is kept.
fn new_token() -> (String, [u8; 32]) {
    let token: String = random::<32>().iter().map(|b| format!("{b:02x}")).collect();
    let hash = hash(&token);
    (token, hash)
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token).into()
}

/// Rounds up to the hour, so that the exact time of an event is not stored.
fn full_hour(unix: i64) -> i64 {
    (unix + HOUR - 1).div_euclid(HOUR) * HOUR
}

fn days(n: u32) -> i64 {
    i64::from(n) * DAY
}

fn minutes(n: u32) -> i64 {
    i64::from(n) * MINUTE
}
