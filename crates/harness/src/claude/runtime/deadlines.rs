//! Deadlines a persistent Claude session enforces on its provider process.
//!
//! Claude emits its canonical `system/init` record only after it reads a
//! stream-json turn, and a cold start can be slow under concurrent load. The
//! session therefore gives startup its own budget. Settings, steering, and
//! interrupt handshakes get the shorter acknowledgement budget once the
//! process has initialized; before that, a handshake waits on the same cold
//! start as the turn, so it gets the startup budget.

use std::{pin::Pin, time::Duration};

use tokio::time::{Instant, Sleep};

/// Horizon for a budget too large to represent: it never fires in practice.
/// Tokio uses the same horizon for timers that would otherwise overflow.
const UNBOUNDED_HORIZON: Duration = Duration::from_secs(86_400 * 365 * 30);

/// The instant `budget` after `now`. A zero budget expires immediately; a
/// budget beyond [`UNBOUNDED_HORIZON`] is capped there instead of overflowing.
pub(super) fn deadline_after(now: Instant, budget: Duration) -> Instant {
    now + budget.min(UNBOUNDED_HORIZON)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SessionTimeouts {
    /// Grace for a process to exit before it is signalled, and for a process
    /// that stopped reading before initializing to finish reporting why.
    pub(super) cleanup: Duration,
    /// Time Claude has to emit `system/init` after a turn is written.
    pub(super) initialization: Duration,
    /// Time an initialized Claude has to finish a handshake.
    pub(super) acknowledgement: Duration,
}

/// A handshake the session waits on Claude to complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Handshake {
    /// Claude acknowledges every requested settings change.
    Settings,
    /// Claude echoes steering input after the turn it was sent into ends.
    Steering,
    /// Claude acknowledges an interrupt and finishes the interrupted turn.
    Interrupt,
}

const HANDSHAKES: [Handshake; 3] = [
    Handshake::Settings,
    Handshake::Steering,
    Handshake::Interrupt,
];

/// The deadline that elapsed. Earlier variants win ties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Expired {
    /// Claude never declared the conversation after a turn was written.
    Startup,
    /// A process that stopped reading before initializing never exited.
    Exit,
    Handshake(Handshake),
}

/// Whether the process has started its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Startup {
    /// No turn has been written yet, so there is nothing to wait for.
    AwaitingFirstTurn,
    /// A turn was written; Claude must declare the conversation by `deadline`.
    AwaitingInit { deadline: Instant },
    /// The process stopped reading before initializing. Its output is drained
    /// for the reason until `deadline`.
    Exiting { deadline: Instant },
    /// Claude declared the conversation. This state is terminal.
    Initialized,
}

/// Every deadline a persistent session has armed, as pure state over an
/// explicit clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeadlineState {
    timeouts: SessionTimeouts,
    startup: Startup,
    handshakes: [Option<Instant>; HANDSHAKES.len()],
}

impl DeadlineState {
    pub(super) fn new(timeouts: SessionTimeouts) -> Self {
        Self {
            timeouts,
            startup: Startup::AwaitingFirstTurn,
            handshakes: [None; HANDSHAKES.len()],
        }
    }

    #[cfg(test)]
    pub(super) fn startup(&self) -> Startup {
        self.startup
    }

    pub(super) fn is_initialized(&self) -> bool {
        self.startup == Startup::Initialized
    }

    /// A turn is about to be written. Before initialization each turn restarts
    /// the startup budget, since each one asks Claude again to start.
    pub(super) fn turn_written(&mut self, now: Instant) {
        if let Startup::AwaitingFirstTurn | Startup::AwaitingInit { .. } = self.startup {
            self.startup = Startup::AwaitingInit {
                deadline: deadline_after(now, self.timeouts.initialization),
            };
        }
    }

    /// The process stopped reading input before it initialized. Only the
    /// first report starts the drain budget.
    pub(super) fn stdin_closed(&mut self, now: Instant) {
        if let Startup::AwaitingFirstTurn | Startup::AwaitingInit { .. } = self.startup {
            self.startup = Startup::Exiting {
                deadline: deadline_after(now, self.timeouts.cleanup),
            };
        }
    }

    pub(super) fn initialized(&mut self) {
        self.startup = Startup::Initialized;
    }

    /// Starts waiting on `handshake`, replacing any earlier deadline for it.
    pub(super) fn arm(&mut self, handshake: Handshake, now: Instant) {
        let budget = if self.is_initialized() {
            self.timeouts.acknowledgement
        } else {
            self.timeouts.initialization
        };
        self.handshakes[handshake as usize] = Some(deadline_after(now, budget));
    }

    /// Claude completed `handshake`, or its owner is gone.
    pub(super) fn disarm(&mut self, handshake: Handshake) {
        self.handshakes[handshake as usize] = None;
    }

    /// The earliest armed deadline and what expires at it.
    pub(super) fn next(&self) -> Option<(Instant, Expired)> {
        let startup = match self.startup {
            Startup::AwaitingInit { deadline } => Some((deadline, Expired::Startup)),
            Startup::Exiting { deadline } => Some((deadline, Expired::Exit)),
            Startup::AwaitingFirstTurn | Startup::Initialized => None,
        };
        let handshakes = HANDSHAKES.into_iter().filter_map(|handshake| {
            self.handshakes[handshake as usize]
                .map(|deadline| (deadline, Expired::Handshake(handshake)))
        });
        startup.into_iter().chain(handshakes).min()
    }
}

/// [`DeadlineState`] driven by the Tokio clock, with one timer for the
/// earliest armed deadline.
pub(super) struct SessionDeadlines {
    state: DeadlineState,
    /// Created when a deadline is first armed; nothing is pending before.
    timer: Option<Pin<Box<Sleep>>>,
}

impl SessionDeadlines {
    pub(super) fn new(timeouts: SessionTimeouts) -> Self {
        Self {
            state: DeadlineState::new(timeouts),
            timer: None,
        }
    }

    pub(super) fn timeouts(&self) -> SessionTimeouts {
        self.state.timeouts
    }

    pub(super) fn is_initialized(&self) -> bool {
        self.state.is_initialized()
    }

    pub(super) fn turn_written(&mut self) {
        self.state.turn_written(Instant::now());
    }

    pub(super) fn stdin_closed(&mut self) {
        self.state.stdin_closed(Instant::now());
    }

    pub(super) fn initialized(&mut self) {
        self.state.initialized();
    }

    pub(super) fn arm(&mut self, handshake: Handshake) {
        self.state.arm(handshake, Instant::now());
    }

    pub(super) fn disarm(&mut self, handshake: Handshake) {
        self.state.disarm(handshake);
    }

    /// Resolves when the earliest armed deadline elapses; pending forever
    /// while nothing is armed, so it needs no `select!` guard.
    pub(super) async fn expired(&mut self) -> Expired {
        let Some((deadline, expired)) = self.state.next() else {
            return std::future::pending().await;
        };
        let timer = self
            .timer
            .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(deadline)));
        if timer.deadline() != deadline {
            timer.as_mut().reset(deadline);
        }
        timer.as_mut().await;
        expired
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hegel::{TestCase, generators as gs};

    use super::*;

    #[derive(Debug, Clone, Copy)]
    enum Event {
        Advance(u64),
        TurnWritten,
        StdinClosed,
        Initialized,
        Arm(Handshake),
        Disarm(Handshake),
    }

    /// Reference model in integer milliseconds since the test's origin,
    /// computed from the whole history rather than incrementally, and without
    /// `Instant` arithmetic or `deadline_after`.
    struct Model {
        cleanup: u128,
        initialization: u128,
        acknowledgement: u128,
    }

    const HORIZON_MS: u128 = UNBOUNDED_HORIZON.as_millis();

    impl Model {
        fn after(at: u128, budget: u128) -> u128 {
            at + budget.min(HORIZON_MS)
        }

        /// Every armed deadline, by what expires at it.
        fn deadlines(&self, history: &[(u128, Event)]) -> BTreeMap<Expired, u128> {
            let initialized_at = history
                .iter()
                .position(|(_, event)| matches!(event, Event::Initialized));
            let before_init = &history[..initialized_at.unwrap_or(history.len())];
            let mut deadlines = BTreeMap::new();
            if initialized_at.is_none() {
                let exit = before_init
                    .iter()
                    .position(|(_, event)| matches!(event, Event::StdinClosed));
                // Turns written after the process stopped reading are ignored.
                let writes = &before_init[..exit.unwrap_or(before_init.len())];
                if let Some((at, _)) = exit.map(|index| before_init[index]) {
                    deadlines.insert(Expired::Exit, Self::after(at, self.cleanup));
                } else if let Some((at, _)) = writes
                    .iter()
                    .rev()
                    .find(|(_, event)| matches!(event, Event::TurnWritten))
                {
                    deadlines.insert(Expired::Startup, Self::after(*at, self.initialization));
                }
            }
            for handshake in HANDSHAKES {
                let last = history.iter().enumerate().rev().find(|(_, (_, event))| {
                    matches!(event, Event::Arm(h) | Event::Disarm(h) if *h == handshake)
                });
                if let Some((index, (at, Event::Arm(_)))) = last {
                    let initialized = initialized_at.is_some_and(|init| init < index);
                    let budget = if initialized {
                        self.acknowledgement
                    } else {
                        self.initialization
                    };
                    deadlines.insert(Expired::Handshake(handshake), Self::after(*at, budget));
                }
            }
            deadlines
        }
    }

    fn draw_budget(tc: &TestCase) -> Duration {
        match tc.draw(gs::integers::<u8>().max_value(9)) {
            0 => Duration::ZERO,
            1 => Duration::MAX,
            _ => Duration::from_millis(tc.draw(gs::integers::<u64>().max_value(90_000))),
        }
    }

    fn draw_handshake(tc: &TestCase) -> Handshake {
        HANDSHAKES[tc.draw(gs::integers::<usize>().max_value(HANDSHAKES.len() - 1))]
    }

    fn draw_event(tc: &TestCase) -> Event {
        match tc.draw(gs::integers::<u8>().max_value(11)) {
            0..=2 => Event::Advance(tc.draw(gs::integers::<u64>().max_value(120_000))),
            3 | 4 => Event::TurnWritten,
            5 => Event::StdinClosed,
            6 => Event::Initialized,
            7..=9 => Event::Arm(draw_handshake(tc)),
            _ => Event::Disarm(draw_handshake(tc)),
        }
    }

    /// For any sequence of clock advances and session events, the armed
    /// deadlines match the history model after every step: the earliest one
    /// is next, a deadline has expired exactly when the clock reaches it, and
    /// handshakes get the startup budget until initialization.
    #[hegel::test(test_cases = 400)]
    fn deadlines_match_the_history_model(tc: TestCase) {
        let timeouts = SessionTimeouts {
            cleanup: draw_budget(&tc),
            initialization: draw_budget(&tc),
            acknowledgement: draw_budget(&tc),
        };
        let model = Model {
            cleanup: timeouts.cleanup.as_millis(),
            initialization: timeouts.initialization.as_millis(),
            acknowledgement: timeouts.acknowledgement.as_millis(),
        };
        let origin = Instant::now();
        let at = |ms: u128| origin + Duration::from_millis(u64::try_from(ms).unwrap());
        let mut now_ms = 0_u128;
        let mut state = DeadlineState::new(timeouts);
        let mut history = Vec::new();
        for _ in 0..tc.draw(gs::integers::<usize>().max_value(32)) {
            let event = draw_event(&tc);
            let previous = state.startup();
            let now = at(now_ms);
            match event {
                Event::Advance(by) => now_ms += u128::from(by),
                Event::TurnWritten => state.turn_written(now),
                Event::StdinClosed => state.stdin_closed(now),
                Event::Initialized => state.initialized(),
                Event::Arm(handshake) => state.arm(handshake, now),
                Event::Disarm(handshake) => state.disarm(handshake),
            }
            history.push((now_ms, event));
            tc.note(&format!("{event:?} at {now_ms} ms"));

            let expected = model.deadlines(&history);
            let next = expected
                .iter()
                .map(|(expired, deadline)| (*deadline, *expired))
                .min();
            assert_eq!(
                state.next(),
                next.map(|(deadline, expired)| (at(deadline), expired))
            );
            let due = next.is_some_and(|(deadline, _)| now_ms >= deadline);
            assert_eq!(
                state
                    .next()
                    .is_some_and(|(deadline, _)| at(now_ms) >= deadline),
                due,
                "a deadline has expired exactly when the clock reaches it"
            );
            if previous == Startup::Initialized {
                assert_eq!(state.startup(), Startup::Initialized);
            }
        }
    }

    #[test]
    fn budgets_at_the_edges_of_the_clock() {
        let now = Instant::now();
        assert_eq!(deadline_after(now, Duration::ZERO), now);
        assert_eq!(deadline_after(now, Duration::MAX), now + UNBOUNDED_HORIZON);
        assert_eq!(
            deadline_after(now, UNBOUNDED_HORIZON + Duration::from_nanos(1)),
            now + UNBOUNDED_HORIZON
        );
    }

    fn timeouts() -> SessionTimeouts {
        SessionTimeouts {
            cleanup: Duration::from_secs(3),
            initialization: Duration::from_secs(60),
            acknowledgement: Duration::from_secs(10),
        }
    }

    /// The single timer follows the earliest armed deadline as deadlines are
    /// armed and disarmed, and fires exactly at it.
    #[tokio::test(start_paused = true)]
    async fn the_timer_fires_at_the_earliest_armed_deadline() {
        let mut deadlines = SessionDeadlines::new(timeouts());
        let start = Instant::now();
        assert!(poll_once(deadlines.expired()).await.is_none());
        tokio::time::advance(Duration::from_secs(3_600)).await;
        assert!(
            poll_once(deadlines.expired()).await.is_none(),
            "nothing is armed before the first turn"
        );

        let armed_at = Instant::now();
        deadlines.turn_written();
        deadlines.arm(Handshake::Settings);
        tokio::time::advance(Duration::from_secs(59)).await;
        assert!(poll_once(deadlines.expired()).await.is_none());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(poll_once(deadlines.expired()).await, Some(Expired::Startup));
        assert_eq!(Instant::now() - armed_at, Duration::from_secs(60));

        deadlines.initialized();
        deadlines.disarm(Handshake::Settings);
        assert!(poll_once(deadlines.expired()).await.is_none());
        let interrupted_at = Instant::now();
        deadlines.arm(Handshake::Interrupt);
        deadlines.arm(Handshake::Steering);
        deadlines.disarm(Handshake::Steering);
        tokio::time::advance(Duration::from_millis(9_999)).await;
        assert!(poll_once(deadlines.expired()).await.is_none());
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(
            poll_once(deadlines.expired()).await,
            Some(Expired::Handshake(Handshake::Interrupt))
        );
        assert_eq!(Instant::now() - interrupted_at, Duration::from_secs(10));
        assert!(Instant::now() > start);
    }

    async fn poll_once<F: Future>(future: F) -> Option<F::Output> {
        let mut future = std::pin::pin!(future);
        std::future::poll_fn(|cx| match future.as_mut().poll(cx) {
            std::task::Poll::Ready(output) => std::task::Poll::Ready(Some(output)),
            std::task::Poll::Pending => std::task::Poll::Ready(None),
        })
        .await
    }
}
