//! SMS codes and everything else that only exists in memory.

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use clearito_wire::api::{CheckCode, Checked, ErrorCode, RequestCode};
use clearito_wire::german_mobile;
use subtle::ConstantTimeEq;

use crate::accounts::Session;
use crate::error::{ApiError, Body};
use crate::limits::Counters;
use crate::secrets::NumberHash;
use crate::{App, DAY, HOUR, hash, minutes, new_token, random};

pub(crate) struct Code {
    pub code: String,
    expires: i64,
    attempts_left: u32,
}

struct Ticket {
    number: NumberHash,
    expires: i64,
}

/// Tickets and sessions are stored under the hash of their token.
#[derive(Default)]
pub(crate) struct Memory {
    pub codes: HashMap<NumberHash, Code>,
    /// When codes were sent to a number, oldest first.
    sent: HashMap<NumberHash, Vec<i64>>,
    tickets: HashMap<[u8; 32], Ticket>,
    /// Random numbers for logging in and when they expire.
    pub nonces: HashMap<[u8; 32], i64>,
    pub sessions: HashMap<[u8; 32], (Session, i64)>,
    pub counters: Counters,
}

impl Memory {
    pub fn forget_expired(&mut self, now: i64) {
        self.codes.retain(|_, c| c.expires > now);
        self.sent.retain(|_, times| {
            times.retain(|t| t + DAY > now);
            !times.is_empty()
        });
        self.tickets.retain(|_, t| t.expires > now);
        self.nonces.retain(|_, expires| *expires > now);
        self.sessions.retain(|_, (_, expires)| *expires > now);
        self.counters.forget_expired(now);
    }
}

impl App {
    pub(crate) fn number(&self, input: &str) -> Result<(String, NumberHash), ApiError> {
        let number = german_mobile(input).ok_or(ErrorCode::NumberNotSupported)?;
        let hash = self.0.secrets.number_hash(&number);
        Ok((number, hash))
    }

    /// The number a ticket stands for. It stays valid until it expires, so that a request can be
    /// repeated when the answer got lost.
    pub(crate) fn ticket(&self, ticket: &str) -> Result<NumberHash, ApiError> {
        let now = self.now();
        let memory = self.memory();
        let found = memory
            .tickets
            .get(&hash(ticket))
            .filter(|t| t.expires > now);
        Ok(found.ok_or(ErrorCode::TicketInvalid)?.number)
    }

    /// After an account has changed, tickets from before must not change it again.
    pub(crate) fn drop_tickets(&self, numbers: &[NumberHash], except: Option<&str>) {
        let except = except.map(hash);
        self.memory()
            .tickets
            .retain(|token, t| !numbers.contains(&t.number) || Some(*token) == except);
    }

    /// Creates a code unless the number already got too many.
    fn new_code(&self, number: NumberHash) -> Result<String, ApiError> {
        let (now, settings) = (self.now(), self.settings());
        let mut memory = self.memory();
        let sent = memory.sent.entry(number).or_default();
        sent.retain(|t| t + DAY > now);
        let blocked_until = |limit: u32, period: i64| match limit {
            0 => now + period,
            // The time at which the oldest one that counts drops out.
            _ => sent
                .len()
                .checked_sub(limit as usize)
                .map_or(now, |i| sent[i] + period),
        };
        let until = blocked_until(settings.codes_per_hour, HOUR)
            .max(blocked_until(settings.codes_per_day, DAY));
        if until > now {
            return Err(ApiError::retry_after(ErrorCode::TooManyCodes, until - now));
        }
        sent.push(now);
        let code = random_code();
        let entry = Code {
            code: code.clone(),
            expires: now + minutes(settings.code_minutes),
            attempts_left: settings.code_attempts,
        };
        memory.codes.insert(number, entry);
        Ok(code)
    }
}

/// The warning in German comes first, because only German numbers are supported.
pub(crate) fn sms_text(code: &str) -> String {
    format!("clearito: {code}. Gib den Code niemandem weiter. Never share this code.")
}

/// Six digits, all equally likely.
fn random_code() -> String {
    const CODES: u32 = 1_000_000;
    loop {
        let n = u32::from_be_bytes(random());
        if n < u32::MAX - u32::MAX % CODES {
            return format!("{:06}", n % CODES);
        }
    }
}

/// Always gives the same answer, whether the number has an account or not.
pub(crate) async fn request(
    State(app): State<App>,
    Body(body): Body<RequestCode>,
) -> Result<StatusCode, ApiError> {
    let (number, hash) = app.number(&body.number)?;
    let code = app.new_code(hash)?;
    let sms = app.0.sms.clone();
    tokio::task::spawn_blocking(move || sms.send(&number, &sms_text(&code)))
        .await
        .map_err(|_| ApiError::internal("sending an SMS panicked"))?
        .map_err(|_| ApiError::internal("the SMS service failed"))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn check(
    State(app): State<App>,
    Body(body): Body<CheckCode>,
) -> Result<Json<Checked>, ApiError> {
    let (_, number) = app.number(&body.number)?;
    let now = app.now();
    {
        let mut memory = app.memory();
        let entry = memory.codes.get_mut(&number).filter(|c| c.expires > now);
        let entry = entry.ok_or(ErrorCode::CodeExpired)?;
        if !bool::from(entry.code.as_bytes().ct_eq(body.code.as_bytes())) {
            entry.attempts_left = entry.attempts_left.saturating_sub(1);
            let left = entry.attempts_left;
            if left == 0 {
                memory.codes.remove(&number);
            }
            return Err(ApiError::with_left(ErrorCode::CodeWrong, left));
        }
        memory.codes.remove(&number);
    }
    let existing = app.existing(&number)?;
    let (ticket, token) = new_token();
    let expires = now + minutes(app.settings().ticket_minutes);
    app.memory()
        .tickets
        .insert(token, Ticket { number, expires });
    Ok(Json(Checked { ticket, existing }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sms_fits_one_message() {
        let text = super::sms_text("123456");
        assert!(
            text.contains("123456") && text.contains("niemandem"),
            "{text}"
        );
        assert!(text.len() <= 160, "{}", text.len());
        // All of these belong to the GSM alphabet, anything else would shorten the message to 70.
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" :.".contains(&b)),
            "{text}"
        );
    }

    #[test]
    fn codes_have_six_digits_and_differ() {
        let codes: std::collections::HashSet<_> = (0..100).map(|_| super::random_code()).collect();
        assert!(codes.len() > 90);
        assert!(
            codes
                .iter()
                .all(|c| c.len() == 6 && c.parse::<u32>().is_ok())
        );
    }
}
