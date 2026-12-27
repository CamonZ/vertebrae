//! One change at a time for each branch's review.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{Mutex as Queue, OwnedMutexGuard};

type Key = (String, String);

/// Held while changing a branch's review.
pub(super) type Turn = OwnedMutexGuard<()>;

#[derive(Default)]
pub(super) struct Locks(Mutex<HashMap<Key, Arc<Queue<()>>>>);

impl Locks {
    pub(super) async fn turn(&self, project_id: &str, branch: &str) -> Turn {
        self.queue(project_id, branch).lock_owned().await
    }

    /// `None` while someone else has the turn.
    pub(super) fn turn_now(&self, project_id: &str, branch: &str) -> Option<Turn> {
        self.queue(project_id, branch).try_lock_owned().ok()
    }

    fn queue(&self, project_id: &str, branch: &str) -> Arc<Queue<()>> {
        let mut queues = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A queue only the map knows has nobody in it.
        queues.retain(|_, queue| Arc::strong_count(queue) > 1);

        Arc::clone(
            queues
                .entry((project_id.to_owned(), branch.to_owned()))
                .or_default(),
        )
    }
}
