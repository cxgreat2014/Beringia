// SPDX-License-Identifier: GPL-2.0-only
//! The startCapture retry state machine capture-probe uses (replaces tools/macos/capture-start.{c,h}).
//!
//! A cold ScreenCaptureKit start can time out once, so a Timeout is retried; an Ok or an Error stops at once.
//! The caller owns each attempt's stream and cleans up a timed-out one itself.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureStartResult {
    Ok = 0,
    Timeout = 1,
    Error = 2,
}

/// Run `attempt` up to `attempts` times (`attempts < 1` means 1), stopping at the first result that is not `Timeout`.
/// Calls `report` after every attempt (1-based) with its result.
pub fn capture_start_with_retries<A, R>(mut attempt: A, mut report: R, attempts: i32) -> CaptureStartResult
where
    A: FnMut() -> CaptureStartResult,
    R: FnMut(i32, CaptureStartResult),
{
    let n = attempts.max(1);
    let mut result = CaptureStartResult::Error;
    for i in 1..=n {
        result = attempt();
        report(i, result);
        if result != CaptureStartResult::Timeout {
            return result;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_seq(
        seq: &[CaptureStartResult],
        attempts: i32,
    ) -> (CaptureStartResult, usize, Vec<(i32, CaptureStartResult)>) {
        let mut idx = 0usize;
        let mut reports = Vec::new();
        let rc = capture_start_with_retries(
            || {
                let r = seq.get(idx).copied().unwrap_or(CaptureStartResult::Error);
                idx += 1;
                r
            },
            |attempt, res| reports.push((attempt, res)),
            attempts,
        );
        (rc, idx, reports)
    }

    #[test]
    fn retries_timeouts_only() {
        // Case 1: timeout then ok -> retries and succeeds on attempt 2.
        let (rc, calls, rep) = run_seq(&[CaptureStartResult::Timeout, CaptureStartResult::Ok], 2);
        assert_eq!(rc, CaptureStartResult::Ok);
        assert_eq!(calls, 2);
        assert_eq!(rep, vec![(1, CaptureStartResult::Timeout), (2, CaptureStartResult::Ok)]);

        // Case 2: two timeouts -> exhausts attempts and returns Timeout.
        let (rc, calls, rep) = run_seq(&[CaptureStartResult::Timeout, CaptureStartResult::Timeout], 2);
        assert_eq!(rc, CaptureStartResult::Timeout);
        assert_eq!(calls, 2);
        assert_eq!(rep.len(), 2);

        // Case 3: immediate error -> stops at once without retrying.
        let (rc, calls, rep) = run_seq(&[CaptureStartResult::Error, CaptureStartResult::Ok], 3);
        assert_eq!(rc, CaptureStartResult::Error);
        assert_eq!(calls, 1);
        assert_eq!(rep, vec![(1, CaptureStartResult::Error)]);

        // Case 4: attempts < 1 still attempts once.
        let (rc, calls, rep) = run_seq(&[CaptureStartResult::Ok], 0);
        assert_eq!(rc, CaptureStartResult::Ok);
        assert_eq!(calls, 1);
        assert_eq!(rep, vec![(1, CaptureStartResult::Ok)]);
    }
}
