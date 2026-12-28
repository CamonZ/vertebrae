//! Which ticket a review is for.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use specta::Type;
use vertebrae_core::Level;
use vertebrae_sacrum_client::TaskCheckout;
use vertebrae_worktree_changes::checkouts::Checkouts;

use super::ReviewService;
use super::error::{ReviewError, blocking};

/// The ticket a review is for, by what opens it and what names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewTicket {
    pub id: String,
    pub key: String,
}

impl ReviewService {
    /// The ticket of each review, in the order asked. One without a key has
    /// no name to show, and is left out.
    pub async fn tickets(
        &self,
        project_id: String,
        review_ids: Vec<String>,
        tasks: Vec<TaskCheckout>,
    ) -> Result<Vec<Option<ReviewTicket>>, ReviewError> {
        let found = self.ticket_tasks(project_id, review_ids, tasks).await?;
        let named = |task: TaskCheckout| {
            Some(ReviewTicket {
                id: task.id.to_string(),
                key: task.key?.to_string(),
            })
        };

        Ok(found.into_iter().map(|task| task.and_then(named)).collect())
    }

    /// The task each review is for, in the order asked: the one the review
    /// names, else the only one of `tasks` whose worktree is on its branch.
    pub(super) async fn ticket_tasks(
        &self,
        project_id: String,
        review_ids: Vec<String>,
        tasks: Vec<TaskCheckout>,
    ) -> Result<Vec<Option<TaskCheckout>>, ReviewError> {
        let checkouts = self.checkouts(&project_id).await;
        let store = self.store.clone();

        blocking(move || {
            let reviews = store.reviews(Some(&project_id))?;
            let by_branch = tickets_by_branch(&tasks, &checkouts);
            let ticket_of = |id: &String| {
                let review = reviews.iter().find(|review| review.id == *id)?;
                match &review.ticket_id {
                    Some(named) => tasks.iter().find(|task| task.id.to_string() == *named),
                    None => match by_branch.get(review.branch.as_str())?.as_slice() {
                        [only] => Some(*only),
                        _ => None,
                    },
                }
                .cloned()
            };

            Ok::<_, ReviewError>(review_ids.iter().map(ticket_of).collect())
        })
        .await
    }
}

/// The tickets being worked on, by the branch their worktree is on now. An
/// epic or a task may share a ticket's worktree, and is not what is reviewed.
fn tickets_by_branch<'a>(
    tasks: &'a [TaskCheckout],
    checkouts: &'a Checkouts,
) -> HashMap<&'a str, Vec<&'a TaskCheckout>> {
    let mut by_branch: HashMap<_, Vec<_>> = HashMap::new();
    for task in tasks {
        if task.level != Level::Ticket || task.archived {
            continue;
        }
        let Some(worktree) = task.worktree.as_deref().map(Path::new) else {
            continue;
        };
        if let Some(branch) = worktree
            .is_absolute()
            .then(|| worktree.canonicalize().ok())
            .flatten()
            .and_then(|root| checkouts.at(&root))
        {
            by_branch.entry(branch).or_default().push(task);
        }
    }

    by_branch
}
