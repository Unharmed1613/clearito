//! What an account may do per day. The counters only exist in memory.

use std::collections::HashMap;

use clearito_wire::AccountId;
use clearito_wire::api::ErrorCode;

use crate::error::ApiError;
use crate::{App, DAY};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Limit {
    /// Envelopes sent with a login.
    Delivery,
    Take,
    Lookup,
    /// Phone numbers from an address book.
    Numbers,
}

/// When something was done and how often, oldest first.
#[derive(Default)]
pub(crate) struct Counters(HashMap<(AccountId, Limit), Vec<(i64, u32)>>);

impl Counters {
    pub fn forget_expired(&mut self, now: i64) {
        self.0.retain(|_, times| {
            times.retain(|(t, _)| t + DAY > now);
            !times.is_empty()
        });
    }
}

impl App {
    /// Counts `n` more, or nothing at all if that would be too many within 24 hours.
    pub(crate) fn count(&self, account: &AccountId, what: Limit, n: u32) -> Result<(), ApiError> {
        let (now, settings) = (self.now(), self.settings());
        let (limit, error) = match what {
            Limit::Delivery => (settings.requests_per_day, ErrorCode::TooManyRequests),
            Limit::Take => (settings.takes_per_day, ErrorCode::TooManyRequests),
            Limit::Lookup => (settings.lookups_per_day, ErrorCode::TooManyRequests),
            Limit::Numbers => (settings.numbers_per_day, ErrorCode::TooManyNumbers),
        };
        let mut memory = self.memory();
        let times = memory.counters.0.entry((*account, what)).or_default();
        times.retain(|(t, _)| t + DAY > now);
        let mut used: u32 = times.iter().map(|(_, n)| n).sum();
        // The time at which enough of the older ones have dropped out.
        let mut retry_at = now;
        for (time, count) in times.iter() {
            if used.saturating_add(n) <= limit {
                break;
            }
            used -= count;
            retry_at = time + DAY;
        }
        if retry_at > now || n > limit {
            let wait = if n > limit { DAY } else { retry_at - now };
            return Err(ApiError::retry_after(error, wait));
        }
        if n > 0 {
            times.push((now, n));
        }
        Ok(())
    }
}
