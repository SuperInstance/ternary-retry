//! # ternary-retry
//!
//! Retry policy for GPU kernel execution with ternary outcome.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success = 1,
    Retryable = 0,
    PermanentFail = -1,
}

#[derive(Debug, Clone)]
pub struct Attempt {
    pub outcome: Outcome,
    pub latency_us: u64,
}

pub struct RetryPolicy {
    max_retries: u32,
    base_delay_us: u64,
    max_delay_us: u64,
    /// The most recent outcome recorded.
    last: Option<Outcome>,
    successes: u64,
    retries: u64,
    permanent_fails: u64,
}

impl RetryPolicy {
    pub fn new(max_retries: u32, base_delay_us: u64, max_delay_us: u64) -> Self {
        Self {
            max_retries,
            base_delay_us,
            max_delay_us,
            last: None,
            successes: 0,
            retries: 0,
            permanent_fails: 0,
        }
    }

    pub fn record(&mut self, outcome: Outcome, latency_us: u64) {
        match outcome {
            Outcome::Success => self.successes += 1,
            Outcome::Retryable => self.retries += 1,
            Outcome::PermanentFail => self.permanent_fails += 1,
        }
        let _ = latency_us; // not stored: nothing reads it, and a log would grow without end
        self.last = Some(outcome);
    }

    /// Should we retry given the current attempt count?
    ///
    /// False if the most recently recorded outcome was a permanent failure. That
    /// is right when one operation at a time uses the policy. If several share
    /// it, use [`should_retry_after`](Self::should_retry_after).
    pub fn should_retry(&self, attempt: u32) -> bool {
        attempt < self.max_retries && self.last != Some(Outcome::PermanentFail)
    }

    /// Should an operation whose own last outcome was `outcome` be retried?
    pub fn should_retry_after(&self, outcome: Outcome, attempt: u32) -> bool {
        outcome == Outcome::Retryable && attempt < self.max_retries
    }

    /// Exponential backoff with jitter, never more than `max_delay_us`.
    pub fn backoff_us(&self, attempt: u32) -> u64 {
        // Worked in u128: any shift of 64 or more is already past every u64 cap.
        let exp = (self.base_delay_us as u128) << attempt.min(64);
        let jitter = (exp / 10).max(1);
        let delay = exp.saturating_add(jitter * ((attempt as u128 * 7 + 13) % 10) / 10);
        delay.min(self.max_delay_us as u128) as u64
    }

    pub fn success_rate(&self) -> f64 {
        let total = self.successes + self.retries + self.permanent_fails;
        if total == 0 {
            return 1.0;
        }
        self.successes as f64 / total as f64
    }

    pub fn attempt_count(&self) -> usize {
        (self.successes + self.retries + self.permanent_fails) as usize
    }
    pub fn successes(&self) -> u64 {
        self.successes
    }
    pub fn retries(&self) -> u64 {
        self.retries
    }
    pub fn permanent_fails(&self) -> u64 {
        self.permanent_fails
    }
}

pub struct CircuitBreaker {
    failure_threshold: u32,
    recovery_timeout_us: u64,
    consecutive_failures: u32,
    state: CircuitState,
    opened_at: Option<u64>,
    total_opens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed = 1,
    HalfOpen = 0,
    Open = -1,
}

impl CircuitBreaker {
    pub fn new(failure_threshold: u32, recovery_timeout_us: u64) -> Self {
        Self {
            failure_threshold,
            recovery_timeout_us,
            consecutive_failures: 0,
            state: CircuitState::Closed,
            opened_at: None,
            total_opens: 0,
        }
    }

    pub fn record_outcome(&mut self, outcome: Outcome, now_us: u64) {
        match outcome {
            Outcome::Success => {
                self.consecutive_failures = 0;
                self.state = CircuitState::Closed;
            }
            Outcome::Retryable => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                // A failed probe reopens whatever the count.
                if self.state != CircuitState::Closed
                    || self.consecutive_failures >= self.failure_threshold
                {
                    self.open(now_us);
                }
            }
            Outcome::PermanentFail => self.open(now_us),
        }
    }

    fn open(&mut self, now_us: u64) {
        if self.state != CircuitState::Open {
            self.total_opens += 1;
        }
        self.state = CircuitState::Open;
        self.opened_at = Some(now_us);
    }

    /// Whether a request may proceed. After the recovery timeout one probe is
    /// allowed; if its outcome is not recorded, another is allowed one timeout later.
    pub fn allow(&mut self, now_us: u64) -> bool {
        if self.state == CircuitState::Closed {
            return true;
        }
        let since = self.opened_at.unwrap_or(0);
        if now_us.saturating_sub(since) < self.recovery_timeout_us {
            return false;
        }
        self.state = CircuitState::HalfOpen;
        self.opened_at = Some(now_us);
        true
    }

    pub fn state(&self) -> CircuitState {
        self.state
    }
    pub fn total_opens(&self) -> u64 {
        self.total_opens
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_record_success() {
        let mut rp = RetryPolicy::new(3, 1000, 10000);
        rp.record(Outcome::Success, 50);
        assert_eq!(rp.successes(), 1);
        assert_eq!(rp.success_rate(), 1.0);
    }

    #[test]
    fn test_should_retry() {
        let rp = RetryPolicy::new(3, 1000, 10000);
        assert!(rp.should_retry(0));
        assert!(rp.should_retry(2));
        assert!(!rp.should_retry(3));
    }

    #[test]
    fn test_backoff_grows() {
        let rp = RetryPolicy::new(5, 1000, 100000);
        assert!(rp.backoff_us(2) > rp.backoff_us(1));
    }

    #[test]
    fn test_permanent_fail_stops() {
        let mut rp = RetryPolicy::new(3, 1000, 10000);
        rp.record(Outcome::PermanentFail, 50);
        assert!(!rp.should_retry(0));
    }

    #[test]
    fn test_circuit_closed() {
        let mut cb = CircuitBreaker::new(3, 5000);
        cb.record_outcome(Outcome::Success, 0);
        assert_eq!(cb.state(), CircuitState::Closed);
        assert!(cb.allow(100));
    }

    #[test]
    fn test_circuit_opens() {
        let mut cb = CircuitBreaker::new(3, 5000);
        cb.record_outcome(Outcome::Retryable, 0);
        cb.record_outcome(Outcome::Retryable, 0);
        cb.record_outcome(Outcome::Retryable, 0);
        assert_eq!(cb.state(), CircuitState::Open);
        assert!(!cb.allow(100));
    }

    #[test]
    fn test_circuit_half_open() {
        let mut cb = CircuitBreaker::new(2, 1000);
        cb.record_outcome(Outcome::Retryable, 0);
        cb.record_outcome(Outcome::Retryable, 0);
        assert!(cb.allow(1001)); // past recovery timeout
        assert_eq!(cb.state(), CircuitState::HalfOpen);
    }

    #[test]
    fn test_circuit_recovery() {
        let mut cb = CircuitBreaker::new(2, 1000);
        cb.record_outcome(Outcome::Retryable, 0);
        cb.record_outcome(Outcome::Retryable, 0);
        cb.allow(1001); // half-open
        cb.record_outcome(Outcome::Success, 1100); // success closes
        assert_eq!(cb.state(), CircuitState::Closed);
    }
}
