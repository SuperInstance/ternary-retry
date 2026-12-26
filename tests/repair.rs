//! Regression tests, and comparisons with a plain model on random inputs.
use ternary_retry::*;

fn rnd(seed: &mut u64, n: u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed % n
}
const OUTCOMES: [Outcome; 3] = [Outcome::Success, Outcome::Retryable, Outcome::PermanentFail];

#[test]
fn backoff_matches_wide_arithmetic() {
    let mut seed = 0x1234_5678_9abc_def1u64;
    for _ in 0..20_000 {
        let base = u64::MAX >> rnd(&mut seed, 64);
        let max = u64::MAX >> rnd(&mut seed, 64);
        let n = rnd(&mut seed, 80) as u32;
        // The documented formula. From 2^64 up, any non-zero base is past every cap.
        let want = if n >= 64 {
            if base == 0 {
                0
            } else {
                max as u128
            }
        } else {
            let exp = (base as u128) << n;
            let k = (n as u128 * 7 + 13) % 10;
            // exp * k / 100 for large exp, split so that nothing overflows.
            let jitter = if exp < 10 {
                k / 10
            } else {
                (exp / 10) * k / 10
            };
            exp.saturating_add(jitter).min(max as u128)
        };
        let got = RetryPolicy::new(1, base, max).backoff_us(n);
        assert_eq!(got as u128, want, "base {base} max {max} n {n}");
    }
    assert_eq!(RetryPolicy::new(1, 1000, 5000).backoff_us(u32::MAX), 5000);
}

#[test]
fn breaker_matches_a_plain_model() {
    let mut seed = 0x0bad_5eed_0bad_5eedu64;
    for case in 0..2000 {
        let (threshold, timeout) = (1 + rnd(&mut seed, 3) as u32, rnd(&mut seed, 20));
        let mut cb = CircuitBreaker::new(threshold, timeout);
        // state, time of opening or of the last probe, failures in a row, trips
        let (mut state, mut since, mut fails, mut opens) = (CircuitState::Closed, 0, 0, 0);
        let mut now = 0;
        for step in 0..40 {
            now += rnd(&mut seed, 12);
            if rnd(&mut seed, 2) == 0 {
                let want = match state {
                    CircuitState::Closed => true,
                    _ if now - since >= timeout => {
                        state = CircuitState::HalfOpen;
                        since = now;
                        true
                    }
                    _ => false,
                };
                assert_eq!(cb.allow(now), want, "case {case} step {step}");
            } else {
                let o = OUTCOMES[rnd(&mut seed, 3) as usize];
                cb.record_outcome(o, now);
                if o == Outcome::Success {
                    (state, fails) = (CircuitState::Closed, 0);
                } else {
                    fails += (o == Outcome::Retryable) as u32;
                    let trips = o == Outcome::PermanentFail
                        || state != CircuitState::Closed
                        || fails >= threshold;
                    if trips {
                        opens += (state != CircuitState::Open) as u64;
                        (state, since) = (CircuitState::Open, now);
                    }
                }
            }
            assert_eq!(cb.state(), state, "case {case} step {step}");
            assert_eq!(cb.total_opens(), opens, "case {case} step {step}");
        }
    }
}

#[test]
fn a_failed_probe_reopens() {
    let mut cb = CircuitBreaker::new(3, 100);
    cb.record_outcome(Outcome::PermanentFail, 0);
    assert!(cb.allow(200));
    assert!(!cb.allow(201), "one probe at a time");
    cb.record_outcome(Outcome::Retryable, 210);
    assert_eq!(cb.state(), CircuitState::Open);
}

#[test]
fn a_permanent_failure_ends_only_its_own_operation() {
    let mut p = RetryPolicy::new(3, 10, 100);
    p.record(Outcome::PermanentFail, 1);
    assert!(!p.should_retry(0));
    p.record(Outcome::Retryable, 1); // the next operation
    assert!(p.should_retry(1));
}
