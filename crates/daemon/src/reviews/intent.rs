//! What a branch is for, in its author's own words.

use serde::{Deserialize, Serialize};
use specta::Type;
use vertebrae_core::SectionType;
use vertebrae_review_engine::github::{PrLookup, pr_text};
use vertebrae_review_engine::review_story::ReviewStoryPr;
use vertebrae_sacrum_client::GraphqlClient;

use super::error::{ReviewError, blocking};
use super::{ReviewService, known};

/// The best there is without a story, and where it is from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewIntent {
    PullRequest {
        number: u32,
        title: String,
        /// Markdown; empty when there is none.
        description: String,
    },
    Ticket {
        /// Not every project gives its tickets keys.
        key: Option<String>,
        title: String,
        /// Markdown; empty when there is none.
        goal: String,
    },
    /// Only what the branch's commits say, which its outline holds.
    Commits,
}

/// GitHub does not show the comments a template leaves in a description.
fn without_comments(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        let Some((_, after)) = after.split_once("-->") else {
            break;
        };
        shown.push_str(before);
        rest = after;
    }
    shown.push_str(rest);

    shown.trim().to_owned()
}

impl ReviewService {
    /// What the pull request `pr` says, else the review's ticket, else its
    /// commits. One that cannot be read is passed over: the next still helps.
    pub async fn intent<L: PrLookup>(
        &self,
        review_id: String,
        pr: Option<ReviewStoryPr>,
        lookup: &L,
        sacrum: Option<&GraphqlClient>,
    ) -> Result<ReviewIntent, ReviewError> {
        let store = self.store.clone();
        let review = blocking(move || known(&store, &review_id)).await?;

        if let Some(pr) = pr {
            let main = self.main_checkout(&review.project_id).await?;
            match pr_text(main, review.branch.clone(), &pr, lookup).await {
                Ok(text) => {
                    return Ok(ReviewIntent::PullRequest {
                        number: pr.number,
                        title: text.title,
                        description: without_comments(&text.body),
                    });
                }
                Err(failure) => {
                    tracing::warn!(
                        error = failure.message,
                        review = review.id,
                        "pull request text not read"
                    );
                }
            }
        }
        let Some(sacrum) = sacrum.filter(|client| client.project_id() == review.project_id) else {
            return Ok(ReviewIntent::Commits);
        };
        let id = review.id.clone();
        let ticket = self.ticket_text(review.project_id, review.id, sacrum).await;

        Ok(ticket
            .unwrap_or_else(|error| {
                tracing::warn!(error, review = id, "review ticket not read");
                None
            })
            .unwrap_or(ReviewIntent::Commits))
    }

    async fn ticket_text(
        &self,
        project_id: String,
        review_id: String,
        sacrum: &GraphqlClient,
    ) -> Result<Option<ReviewIntent>, String> {
        let tasks = sacrum
            .list_task_checkouts()
            .await
            .map_err(|error| error.to_string())?;
        let found = self
            .ticket_tasks(project_id, vec![review_id], tasks)
            .await
            .map_err(|error| error.to_string())?;
        let Some(ticket) = found.into_iter().flatten().next() else {
            return Ok(None);
        };
        let task = sacrum
            .get_task_without_lookups(ticket.id)
            .await
            .map_err(|error| error.to_string())?;
        let goal = task
            .sections
            .into_iter()
            .find(|section| section.section_type == SectionType::Goal)
            .map(|section| section.content.trim().to_owned());

        Ok(Some(ReviewIntent::Ticket {
            key: ticket.key.map(|key| key.to_string()),
            title: task.title,
            goal: goal.unwrap_or_default(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::without_comments;

    #[test]
    fn a_templates_comments_are_not_part_of_a_description() {
        let written = "<!-- What? -->\n## Why\n<!--\nTwo\nlines --> It spins.\n";
        assert_eq!(without_comments(written), "## Why\n It spins.");
        assert_eq!(
            without_comments("a <!-- never closed"),
            "a <!-- never closed"
        );
        assert_eq!(without_comments("<!-- only -->\n"), "");
    }
}
