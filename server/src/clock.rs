use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The time all deadlines are measured with. Tests can move it forward.
#[derive(Clone, Default)]
pub struct Clock {
    ahead: Arc<AtomicI64>,
    stopped_at: Option<i64>,
}

impl Clock {
    pub fn system() -> Clock {
        Clock::default()
    }

    /// Only moves when a test says so.
    pub fn stopped(unix: i64) -> Clock {
        Clock {
            stopped_at: Some(unix),
            ..Clock::default()
        }
    }

    pub fn now(&self) -> i64 {
        self.stopped_at.unwrap_or_else(Clock::real) + self.ahead.load(Ordering::Relaxed)
    }

    pub fn advance(&self, seconds: i64) {
        self.ahead.fetch_add(seconds, Ordering::Relaxed);
    }

    /// The actual time, for phones that check their own clock.
    pub fn real() -> i64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
    }
}
