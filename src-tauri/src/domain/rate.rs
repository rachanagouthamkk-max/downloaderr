//! Speed, ETA, retry back-off and storage projections.

use std::time::Duration;

/// Exponentially weighted moving average of transfer speed, sampled from the
/// real number of bytes written to disk.
#[derive(Clone, Debug)]
pub struct SpeedMeter {
    last_bytes: u64,
    bytes_per_sec: f64,
    primed: bool,
}

impl SpeedMeter {
    /// Smoothing factor per sample (samples arrive every ~250 ms).
    const ALPHA: f64 = 0.25;

    pub fn new(start_bytes: u64) -> Self {
        SpeedMeter {
            last_bytes: start_bytes,
            bytes_per_sec: 0.0,
            primed: false,
        }
    }

    /// Records the byte counter after `elapsed`. Returns the smoothed speed.
    pub fn sample(&mut self, bytes_now: u64, elapsed: Duration) -> f64 {
        let secs = elapsed.as_secs_f64();
        if secs <= 0.0 {
            return self.bytes_per_sec;
        }
        // The counter can move backwards when a download restarts.
        let delta = bytes_now.saturating_sub(self.last_bytes) as f64;
        self.last_bytes = bytes_now;
        let instant = delta / secs;
        if self.primed {
            self.bytes_per_sec = Self::ALPHA * instant + (1.0 - Self::ALPHA) * self.bytes_per_sec;
        } else {
            self.bytes_per_sec = instant;
            self.primed = true;
        }
        if self.bytes_per_sec < 1.0 {
            self.bytes_per_sec = 0.0;
        }
        self.bytes_per_sec
    }

    pub fn reset(&mut self, bytes_now: u64) {
        self.last_bytes = bytes_now;
        self.bytes_per_sec = 0.0;
        self.primed = false;
    }

    pub fn speed(&self) -> f64 {
        self.bytes_per_sec
    }
}

/// Seconds until `remaining` bytes are done at `bytes_per_sec`, if knowable.
pub fn eta_seconds(remaining: u64, bytes_per_sec: f64) -> Option<u64> {
    if remaining == 0 {
        return Some(0);
    }
    if bytes_per_sec < 1.0 {
        return None;
    }
    let s = remaining as f64 / bytes_per_sec;
    if s.is_finite() && s < 60.0 * 60.0 * 24.0 * 365.0 {
        Some(s.ceil() as u64)
    } else {
        None
    }
}

/// Exponential back-off: 2, 4, 8 ... seconds, capped at five minutes, with
/// `jitter` in [0, 1) spreading retries so many files don't retry together.
pub fn backoff(attempt: u32, jitter: f64) -> Duration {
    let base = 2f64.powi(attempt.clamp(1, 16) as i32).min(300.0);
    let j = jitter.clamp(0.0, 0.999);
    Duration::from_millis(((base * (0.75 + 0.5 * j)) * 1000.0) as u64)
}

/// Overall progress as a percentage from bytes (never averaged per file).
pub fn percent(downloaded: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(std_only), derive(serde::Serialize))]
#[cfg_attr(not(std_only), serde(rename_all = "camelCase"))]
pub struct StorageProjection {
    pub available: u64,
    /// Remaining bytes of other unfinished tasks on the same drive.
    pub queued: u64,
    pub selected: u64,
    pub reserve: u64,
    /// Free space left after everything finishes (negative = shortfall).
    pub remaining_after: i64,
    pub enough: bool,
}

pub fn project_storage(available: u64, queued: u64, selected: u64, reserve: u64) -> StorageProjection {
    let needed = queued as i128 + selected as i128;
    let remaining_after = (available as i128 - needed).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    let enough = available as i128 - needed >= reserve as i128;
    StorageProjection {
        available,
        queued,
        selected,
        reserve,
        remaining_after,
        enough,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_meter_smooths() {
        let mut m = SpeedMeter::new(0);
        let s1 = m.sample(1_000_000, Duration::from_secs(1));
        assert!((s1 - 1_000_000.0).abs() < 1.0);
        let s2 = m.sample(1_000_000, Duration::from_secs(1));
        assert!(s2 < s1 && s2 > 0.0);
        m.reset(0);
        assert_eq!(m.speed(), 0.0);
    }

    #[test]
    fn speed_meter_handles_restart() {
        let mut m = SpeedMeter::new(5_000);
        let s = m.sample(100, Duration::from_millis(250));
        assert_eq!(s, 0.0);
    }

    #[test]
    fn eta_cases() {
        assert_eq!(eta_seconds(0, 0.0), Some(0));
        assert_eq!(eta_seconds(100, 0.0), None);
        assert_eq!(eta_seconds(1000, 100.0), Some(10));
        assert_eq!(eta_seconds(1001, 100.0), Some(11));
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert!(backoff(1, 0.5) < backoff(2, 0.5));
        assert!(backoff(3, 0.5) < backoff(4, 0.5));
        assert!(backoff(30, 0.999) <= Duration::from_secs(450));
        assert!(backoff(30, 0.0) >= Duration::from_secs(225));
    }

    #[test]
    fn percent_uses_bytes() {
        assert_eq!(percent(0, 0), 0.0);
        assert_eq!(percent(32, 50), 64.0);
        assert_eq!(percent(80, 50), 100.0);
    }

    #[test]
    fn storage_projection_example_from_spec() {
        let gb = 1_000_000_000u64;
        let p = project_storage(250 * gb, 0, 85 * gb, 2 * gb);
        assert_eq!(p.remaining_after, 165 * gb as i64);
        assert!(p.enough);
        let p = project_storage(100 * gb, 60 * gb, 45 * gb, 0);
        assert_eq!(p.remaining_after, -5 * gb as i64);
        assert!(!p.enough);
        let p = project_storage(100 * gb, 0, 99 * gb, 2 * gb);
        assert!(!p.enough, "reserve respected");
    }
}
