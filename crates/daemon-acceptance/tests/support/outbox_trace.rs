//! Records how a peer delivered its outbox, as a trace of the model in
//! `verification/catalog-outbox/CatalogOutbox.tla`.
//!
//! A scenario compares its recording with the one committed next to the model.
//! `verification/catalog-outbox/check.py` checks that one against the model.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

/// A synchronized entity under its name in the model.
pub struct Entity {
    pub name: &'static str,
    pub id: String,
}

#[derive(Default)]
pub struct OutboxTrace {
    lines: Vec<Value>,
}

impl OutboxTrace {
    pub fn start() -> Self {
        Self {
            lines: vec![json!({"state": {"up": true}})],
        }
    }

    pub fn link(&mut self, up: bool) {
        let action = if up { "Restore" } else { "Cut" };
        self.lines
            .push(json!({"action": action, "state": {"up": up}}));
    }

    pub fn step(&mut self, action: &str, entity: &str) {
        self.lines
            .push(json!({"action": action, "params": [entity], "state": {}}));
    }

    /// Records the first write of each entity, in order. Later recoveries offer
    /// a refused entity again, and how many ran by now depends on timing.
    pub fn sends(&mut self, entities: &[Entity], written: impl IntoIterator<Item = String>) {
        let mut seen = BTreeSet::new();
        for id in written {
            if let Some(entity) = entities.iter().find(|entity| entity.id == id)
                && seen.insert(entity.name)
            {
                self.step("Send", entity.name);
            }
        }
    }

    /// Records the state of each entity: what Sacrum stores, and what the peer
    /// reports as undelivered.
    pub fn observe(
        &mut self,
        entities: &[Entity],
        row: impl Fn(&Entity) -> (u64, bool),
        undelivered: impl Fn(&Entity) -> (bool, bool),
    ) {
        let (mut server, mut disk) = (Map::new(), Map::new());
        for entity in entities {
            let (revision, dead) = row(entity);
            let stored = json!({"rev": revision, "dead": dead, "...": 0});
            server.insert(entity.name.to_owned(), stored);
            let (pending, rejected) = undelivered(entity);
            let held = json!({"want": u8::from(pending), "rejected": rejected, "...": 0});
            disk.insert(entity.name.to_owned(), held);
        }
        self.lines
            .push(json!({"state": {"server": server, "disk": disk}}));
    }

    pub fn assert_matches(&self, name: &str, committed: &str) {
        let committed: Vec<Value> = committed
            .lines()
            .map(|line| serde_json::from_str(line).expect("traces are JSON Lines"))
            .collect();
        let recorded: String = self.lines.iter().map(|line| format!("{line}\n")).collect();
        assert!(
            committed == self.lines,
            "The peer's delivery differs from verification/catalog-outbox/traces/{name}. \
             If that is intended, save this there and run verification/catalog-outbox/check.py:\n\
             {recorded}"
        );
    }
}
