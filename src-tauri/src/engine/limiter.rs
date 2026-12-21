//! Global download speed limit shared by all transfers (token bucket).

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct SpeedLimiter {
    state: Mutex<State>,
}

struct State {
    /// Bytes per second; 0 means unlimited.
    rate: u64,
    tokens: f64,
    last: Instant,
}

impl SpeedLimiter {
    pub fn new(rate: u64) -> Self {
        SpeedLimiter {
            state: Mutex::new(State {
                rate,
                tokens: rate as f64,
                last: Instant::now(),
            }),
        }
    }

    pub fn set_rate(&self, rate: u64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.rate = rate;
        s.tokens = s.tokens.min(rate as f64);
        s.last = Instant::now();
    }

    /// Waits until `bytes` may be written under the current limit.
    pub async fn acquire(&self, bytes: u64) {
        let wait = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.rate == 0 {
                return;
            }
            let now = Instant::now();
            let elapsed = now.duration_since(s.last).as_secs_f64();
            s.last = now;
            let rate = s.rate as f64;
            // Allow at most one second of burst.
            s.tokens = (s.tokens + elapsed * rate).min(rate);
            s.tokens -= bytes as f64;
            if s.tokens >= 0.0 {
                None
            } else {
                Some(Duration::from_secs_f64((-s.tokens / rate).min(5.0)))
            }
        };
        if let Some(w) = wait {
            tokio::time::sleep(w).await;
        }
    }
}
