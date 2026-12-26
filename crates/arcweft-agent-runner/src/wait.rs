//! Deterministic wait scheduling shared by Agent controllers and native hosts.

use arcweft_agent_protocol::{predicate::Predicate, protocol::WaitRequest};

/// Terminal state after the last permitted observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitStatus {
    Satisfied,
    TimedOut,
}

/// The last observation is available even when a predicate was not stable in time.
#[derive(Clone, Debug, PartialEq)]
pub struct WaitOutcome<T> {
    pub last: T,
    pub status: WaitStatus,
    pub polls: u64,
    pub stable_seen_before: u32,
    pub stable_seen: u32,
}

/// Advance by at most the requested interval and sample the predicate once per poll.
/// One frame consumes one logical millisecond. Sample the exact deadline on a
/// short last interval. A match at that point can still satisfy the request.
pub fn poll_until<T, E>(
    request: &WaitRequest,
    mut observe: impl FnMut(u32, &Predicate) -> Result<(T, bool), E>,
) -> Result<WaitOutcome<T>, E> {
    let mut remaining = request.timeout_millis.get();
    let mut polls = 0;
    let mut stable_seen = 0;
    loop {
        let frames = request
            .poll_frames
            .get()
            .min(u32::try_from(remaining).unwrap_or(u32::MAX));
        let (last, matched) = observe(frames, &request.predicate)?;
        remaining -= u64::from(frames);
        polls += 1;
        let stable_seen_before = stable_seen;
        // A nonempty request ends as soon as its u32 target is reached.
        stable_seen = if matched { stable_seen + 1 } else { 0 };
        let status = if stable_seen == request.stable_frames.get() {
            WaitStatus::Satisfied
        } else if remaining == 0 {
            WaitStatus::TimedOut
        } else {
            continue;
        };
        return Ok(WaitOutcome {
            last,
            status,
            polls,
            stable_seen_before,
            stable_seen,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::effective_wait_request;

    #[test]
    fn a_capped_wait_samples_the_deadline_and_resets_a_broken_streak() {
        let request = WaitRequest::try_new(Predicate::DiagnosticsHasError, 20, 2, 3).unwrap();
        assert!(effective_wait_request(request.clone(), Some(0)).is_none());
        for (cap, expected, status) in [
            (1, &[1][..], WaitStatus::TimedOut),
            (9, &[3, 3, 3][..], WaitStatus::TimedOut),
            (10, &[3, 3, 3, 1][..], WaitStatus::Satisfied),
            (20, &[3, 3, 3, 3][..], WaitStatus::Satisfied),
        ] {
            let bounded = effective_wait_request(request.clone(), Some(cap)).unwrap();
            let mut steps = Vec::new();
            let result = poll_until(&bounded, |frames, _| {
                steps.push(frames);
                Ok::<_, std::convert::Infallible>((steps.len(), steps.len() != 2))
            })
            .unwrap();
            assert_eq!(steps, expected);
            assert_eq!(result.status, status);
            assert_eq!(result.last, steps.len());
            assert_eq!(result.polls, u64::try_from(steps.len()).unwrap());
            assert_eq!(
                result.stable_seen,
                if status == WaitStatus::Satisfied {
                    2
                } else {
                    1
                }
            );
        }
    }

    #[test]
    fn a_large_timeout_never_truncates_the_interval_or_retries_a_failed_step() {
        let request =
            WaitRequest::try_new(Predicate::DiagnosticsHasError, u64::MAX, 2, u32::MAX).unwrap();
        let mut steps = Vec::new();
        let result = poll_until(&request, |frames, _| {
            steps.push(frames);
            if steps.len() == 1 {
                Ok(((), true))
            } else {
                Err(steps.len())
            }
        });
        assert_eq!(result, Err(2));
        assert_eq!(steps, [u32::MAX; 2]);
    }
}
