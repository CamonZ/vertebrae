//! What agents of live chats are doing, as their events tell it. An agent can
//! work on after the turn that its chat's actor knows of: a command it left in
//! the background, or a turn it began by itself.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::events::LocalChatEvent;

/// An agent that was just heard may be about to go on.
const QUIET: Duration = Duration::from_secs(10);

/// While this exists, chats start no new work.
#[must_use]
pub struct ChatPause(
    #[expect(dead_code, reason = "held for its drop")]
    pub(crate)  tokio::sync::OwnedRwLockWriteGuard<()>,
);

#[derive(Default)]
pub(crate) struct ChatActivity {
    sessions: HashMap<String, Session>,
}

struct Session {
    turns: HashSet<String>,
    background: HashSet<String>,
    heard: Instant,
}

impl ChatActivity {
    pub(crate) fn observe(&mut self, event: &LocalChatEvent, now: Instant) {
        // Titles and annotations come from Vertebrae, not from the agent.
        if matches!(
            event,
            LocalChatEvent::Title(_) | LocalChatEvent::Annotation(_)
        ) {
            return;
        }
        let session = self
            .sessions
            .entry(event.session_id().to_owned())
            .or_insert_with(|| Session {
                turns: HashSet::new(),
                background: HashSet::new(),
                heard: now,
            });
        session.heard = now;
        session.observe(event);
    }

    /// Whether none of the `live` sessions works. Forgets the other ones.
    pub(crate) fn is_quiet(&mut self, live: &HashSet<&str>, now: Instant) -> bool {
        self.sessions.retain(|id, _| live.contains(id.as_str()));
        self.sessions.values().all(|session| {
            session.turns.is_empty()
                && session.background.is_empty()
                && now.duration_since(session.heard) >= QUIET
        })
    }
}

impl Session {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only these events tell what an agent works on"
    )]
    fn observe(&mut self, event: &LocalChatEvent) {
        match event {
            LocalChatEvent::TurnStarted(turn) => {
                self.turns.insert(turn.turn_id.clone());
            }
            LocalChatEvent::End(turn) => {
                self.turns.remove(&turn.turn_id);
            }
            LocalChatEvent::Error(error) => match &error.turn_id {
                Some(turn) => drop(self.turns.remove(turn)),
                None => self.turns.clear(),
            },
            LocalChatEvent::BackgroundWork(work) if work.status == "running" => {
                self.background.insert(work.work_id.clone());
            }
            LocalChatEvent::BackgroundWork(work) => {
                self.background.remove(&work.work_id);
            }
            LocalChatEvent::BackgroundRoster(roster) => {
                self.background = roster.work.iter().map(|it| it.work_id.clone()).collect();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    fn event(kind: &str, fields: Value) -> LocalChatEvent {
        let mut data = json!({
            "backend_session_id": "chat",
            "harness": "claude",
            "event_id": "event",
            "generation": 0,
            "kind": "command",
            "observed_at": "2027-01-01T00:00:00Z",
            "is_root": true,
            "duration_ms": 0, "cost_usd": 0.0, "num_turns": 1, "result": "", "is_error": false,
            "context_tokens": 0, "context_window": 0,
            "error": "",
        });
        for (name, value) in fields.as_object().unwrap() {
            data[name] = value.clone();
        }
        serde_json::from_value(json!({ "event_kind": kind, "data": data })).unwrap()
    }

    #[test]
    fn a_chat_is_quiet_once_its_turns_and_background_work_ended_a_while_ago() {
        let started = event("turn_started", json!({ "turn_id": "1" }));
        let ended = event("end", json!({ "turn_id": "1" }));
        let crashed = event("error", json!({}));
        let work = |status| {
            event(
                "background_work",
                json!({ "work_id": "w", "status": status }),
            )
        };
        let roster = |work: &[Value]| event("background_roster", json!({ "work": work }));
        let running = json!({ "work_id": "w", "kind": "command" });

        let start = Instant::now();
        let later = start + QUIET;
        let live = HashSet::from(["chat"]);
        for (events, quiet) in [
            (vec![&started], false),
            (vec![&started, &ended], true),
            (vec![&started, &crashed], true),
            (vec![&started, &work("running"), &ended], false),
            (vec![&work("running"), &work("completed")], true),
            (vec![&work("running"), &roster(&[])], true),
            (vec![&roster(&[running])], false),
        ] {
            let mut activity = ChatActivity::default();
            for event in events {
                activity.observe(event, start);
            }
            assert!(!activity.is_quiet(&live, start), "it was just heard");
            assert_eq!(activity.is_quiet(&live, later), quiet);
            assert!(activity.is_quiet(&HashSet::new(), start), "it is closed");
        }
    }
}
