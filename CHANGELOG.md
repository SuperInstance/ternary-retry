# Changelog

## 0.2.0

### Fixed
- `backoff_us` returned 0 or overflowed for large attempt numbers or delays.
- A failed probe left the breaker HalfOpen and allowing requests. It now reopens.
- HalfOpen allowed any number of requests. It allows one probe per recovery timeout.
- One permanent failure stopped `should_retry` for good. Only the latest recorded outcome counts now.
- `total_opens` counted failures while already open.
- Large times or timeouts in `allow` no longer overflow.
- `RetryPolicy` no longer keeps a growing list of attempts.

### Added
- `RetryPolicy::should_retry_after` for policies shared between operations.

### Changed
- The licence in `Cargo.toml` is MIT, matching the README and LICENSE file. 0.1.0 declared Apache-2.0.
