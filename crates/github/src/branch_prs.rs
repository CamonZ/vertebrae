//! The pull requests made from given branches, whatever became of them.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::GitHubToken,
    wire::{GraphQlMerge, GraphQlPullRequestNode},
    GitHubClient, GitHubError, PullRequestMerge, PullRequestSummary, RepoRef,
};

/// Branches asked about in one request.
const BRANCHES_PER_QUERY: usize = 50;

/// A pull request with the commit its branch had when GitHub was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchPullRequest {
    pub summary: PullRequestSummary,
    pub head_oid: String,
    pub merged: Option<PullRequestMerge>,
}

#[derive(Debug, Deserialize)]
struct Data {
    repository: Option<HashMap<String, Connection>>,
}

#[derive(Debug, Deserialize)]
struct Connection {
    nodes: Vec<Option<Node>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    head_ref_oid: String,
    #[serde(flatten)]
    merge: GraphQlMerge,
    #[serde(flatten)]
    pr: GraphQlPullRequestNode,
}

/// Names travel as variables: a branch's name is never part of the query.
fn query(branches: usize) -> String {
    let variables: String = (0..branches)
        .map(|index| format!(", $h{index}: String!"))
        .collect();
    let fields: String = (0..branches)
        .map(|index| {
            format!(
                "    b{index}: pullRequests(headRefName: $h{index}, first: 10, \
                 orderBy: {{ field: UPDATED_AT, direction: DESC }}) {{ nodes {{ ...Pr }} }}\n"
            )
        })
        .collect();

    format!(
        "query BranchPullRequests($owner: String!, $repo: String!{variables}) {{
  repository(owner: $owner, name: $repo) {{
{fields}  }}
}}
fragment Pr on PullRequest {{
  number title state isDraft headRefName headRefOid
  headRepository {{ nameWithOwner }}
  baseRefName url author {{ login }} updatedAt mergedAt baseRefOid
}}"
    )
}

impl GitHubClient {
    /// The last pull requests of each branch, open or not and from any
    /// repository, most recently updated first.
    pub async fn list_prs_of_branches(
        &self,
        token: &GitHubToken,
        repo: &RepoRef,
        branches: &[String],
    ) -> Result<HashMap<String, Vec<BranchPullRequest>>, GitHubError> {
        let mut found = HashMap::with_capacity(branches.len());
        for asked in branches.chunks(BRANCHES_PER_QUERY) {
            let mut variables = json!({ "owner": repo.owner, "repo": repo.repo });
            for (index, branch) in asked.iter().enumerate() {
                variables[format!("h{index}")] = json!(branch);
            }
            let data: Data = self.graphql(token, &query(asked.len()), variables).await?;
            let mut answers = data.repository.ok_or_else(|| GitHubError::NotFound {
                message: format!("Repository {} not found", repo.full_name()),
            })?;

            for (index, branch) in asked.iter().enumerate() {
                let answer =
                    answers
                        .remove(&format!("b{index}"))
                        .ok_or_else(|| GitHubError::Decode {
                            message: format!("GitHub did not answer for {branch}"),
                        })?;
                let prs = answer
                    .nodes
                    .into_iter()
                    .flatten()
                    .map(|node| {
                        Ok(BranchPullRequest {
                            summary: node.pr.try_into()?,
                            merged: node.merge.into(),
                            head_oid: node.head_ref_oid,
                        })
                    })
                    .collect::<Result<_, GitHubError>>()?;
                found.insert(branch.clone(), prs);
            }
        }

        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PullRequestState;
    use wiremock::{
        matchers::{body_partial_json, body_string_contains},
        Mock, MockServer, ResponseTemplate,
    };

    fn node(number: u64, state: &str) -> serde_json::Value {
        json!({
            "number": number, "title": "Retry", "state": state, "isDraft": false,
            "headRefName": "one", "headRefOid": "abc",
            "headRepository": { "nameWithOwner": "example/demo-repo" },
            "baseRefName": "main", "url": "https://github.com/example/demo-repo/pull/1",
            "author": null, "updatedAt": null, "baseRefOid": "def",
            "mergedAt": (state == "MERGED").then_some("2026-12-28T10:00:00Z")
        })
    }

    #[tokio::test]
    async fn every_branch_is_answered_across_requests() {
        let server = MockServer::start().await;
        let branches: Vec<String> = std::iter::once("one\") { x }".to_owned())
            .chain((1..=BRANCHES_PER_QUERY).map(|index| format!("b/{index}")))
            .collect();
        let empty = json!({ "nodes": [] });
        let mut first: serde_json::Map<_, _> = (0..BRANCHES_PER_QUERY)
            .map(|index| (format!("b{index}"), empty.clone()))
            .collect();
        first["b0"] = json!({ "nodes": [node(7, "MERGED"), null] });
        for (name, answer) in [
            (&branches[0], json!(first)),
            (
                &branches[BRANCHES_PER_QUERY],
                json!({ "b0": { "nodes": [node(8, "OPEN")] } }),
            ),
        ] {
            Mock::given(body_partial_json(json!({ "variables": { "h0": name } })))
                .and(body_string_contains("headRefName: $h0"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({ "data": { "repository": answer } })),
                )
                .expect(1)
                .mount(&server)
                .await;
        }

        let client = GitHubClient::with_base_url(&server.uri()).unwrap();
        let found = client
            .list_prs_of_branches(
                &GitHubToken::new("gho_synthetic_token").unwrap(),
                &RepoRef::new("github.com", "example", "demo-repo"),
                &branches,
            )
            .await
            .unwrap();

        assert_eq!(found.len(), branches.len());
        let merged = &found[&branches[0]];
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].summary.state, PullRequestState::Merged);
        assert_eq!(merged[0].head_oid, "abc");
        let merge = merged[0].merged.as_ref().unwrap();
        assert_eq!(
            (merge.at.as_str(), merge.base_oid.as_str()),
            ("2026-12-28T10:00:00Z", "def")
        );
        assert_eq!(found[&branches[BRANCHES_PER_QUERY]][0].summary.number, 8);
        assert_eq!(found[&branches[BRANCHES_PER_QUERY]][0].merged, None);
        assert!(found["b/1"].is_empty());
    }
}
