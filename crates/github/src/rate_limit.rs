//! The primary rate-limit window GitHub reports with every response, and the
//! gate that sends nothing while a limit is reached.

use crate::{GitHubError, GitHubToken};
use reqwest::header::HeaderMap;
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// GitHub asks for at least a minute when it names no time.
const UNNAMED_WAIT_SECS: u64 = 60;
/// The primary window's length: no wait is taken to be longer.
const LONGEST_WAIT_SECS: u64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitStatus {
    pub remaining: u32,
    /// Seconds until the window resets (0 when already past).
    pub reset_in_secs: u64,
}

impl RateLimitStatus {
    pub(crate) fn from_headers(headers: &HeaderMap) -> Option<Self> {
        let number = |name: &str| headers.get(name)?.to_str().ok()?.trim().parse::<u64>().ok();
        let remaining = u32::try_from(number("x-ratelimit-remaining")?).ok()?;
        let reset = number("x-ratelimit-reset")?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some(Self {
            remaining,
            reset_in_secs: reset.saturating_sub(now),
        })
    }

    /// The tighter of two windows (fewer requests left).
    pub fn tightest(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(if b.remaining < a.remaining { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

/// GitHub counts each of these on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Api {
    GraphQl,
    Rest,
}

#[derive(Debug)]
struct Wait {
    token: GitHubToken,
    api: Api,
    /// Wall-clock time: it goes on while the machine sleeps.
    until: SystemTime,
}

/// The waits GitHub asked for, by token and API.
#[derive(Debug, Default)]
pub(crate) struct RateGate(Mutex<Vec<Wait>>);

impl RateGate {
    pub(crate) fn check(&self, token: &GitHubToken, api: Api) -> Result<(), GitHubError> {
        let left = self
            .waits()
            .iter()
            .find(|wait| wait.api == api && wait.token == *token)
            .and_then(|wait| wait.until.duration_since(SystemTime::now()).ok());

        match left {
            Some(left) => Err(GitHubError::RateLimited {
                retry_after_secs: Some(left.as_secs() + 1),
                message: "GitHub rate limit reached".into(),
            }),
            None => Ok(()),
        }
    }

    /// Refuse what is asked from now until `retry_after_secs` have passed.
    pub(crate) fn close(&self, token: &GitHubToken, api: Api, retry_after_secs: Option<u64>) {
        let now = SystemTime::now();
        let secs = retry_after_secs
            .unwrap_or(UNNAMED_WAIT_SECS)
            .min(LONGEST_WAIT_SECS);
        let until = now + Duration::from_secs(secs);
        let mut waits = self.waits();
        waits.retain(|wait| wait.until > now);
        // Answers to requests sent together arrive in any order.
        match waits
            .iter_mut()
            .find(|wait| wait.api == api && wait.token == *token)
        {
            Some(wait) => wait.until = wait.until.max(until),
            None => waits.push(Wait {
                token: token.clone(),
                api,
                until,
            }),
        }
    }

    fn waits(&self) -> MutexGuard<'_, Vec<Wait>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;

    fn window(tc: &hegel::TestCase) -> Option<RateLimitStatus> {
        tc.draw(gs::booleans()).then(|| RateLimitStatus {
            // A narrow range makes ties between windows common.
            remaining: if tc.draw(gs::booleans()) {
                tc.draw(gs::integers::<u32>().max_value(3))
            } else {
                tc.draw(gs::integers::<u32>())
            },
            reset_in_secs: tc.draw(gs::integers::<u64>()),
        })
    }

    /// Folding windows in any grouping gives the same answer: `None` is the
    /// identity, the result is one of the inputs, it has the fewest requests
    /// left, and it is `None` only when every input is.
    #[hegel::test]
    fn tightest_is_an_associative_minimum_with_none_as_identity(tc: hegel::TestCase) {
        let (a, b, c) = (window(&tc), window(&tc), window(&tc));
        tc.note(&format!("a={a:?} b={b:?} c={c:?}"));

        assert_eq!(RateLimitStatus::tightest(a, None), a);
        assert_eq!(RateLimitStatus::tightest(None, a), a);
        assert_eq!(
            RateLimitStatus::tightest(a, RateLimitStatus::tightest(b, c)),
            RateLimitStatus::tightest(RateLimitStatus::tightest(a, b), c)
        );

        let inputs = [a, b, c];
        let folded = inputs.into_iter().fold(None, RateLimitStatus::tightest);
        let fewest = inputs.iter().flatten().map(|w| w.remaining).min();
        assert_eq!(folded.map(|w| w.remaining), fewest);
        if let Some(folded) = folded {
            assert!(inputs.contains(&Some(folded)));
        }
    }
}
