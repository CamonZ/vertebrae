//! This location's project memberships in Sacrum, and what it observes in the
//! checkouts that serve them.
//!
//! Observing only reads the repository. Paths and the reason a checkout is not
//! ready stay in the local log.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;
use vertebrae_worktree_changes::git;

pub(crate) const MEMBERSHIPS_EVENT: &str = "project_locations";
pub(crate) const REPORT_EVENT: &str = "checkout_report";

/// A project the owner enabled at this location.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Membership {
    pub project_id: String,
    /// Changes whenever the membership is disabled or enabled again.
    generation: String,
    /// The last report Sacrum accepted for this generation.
    sequence: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotReady {
    #[error("no checkout is configured here for this project")]
    NotConfigured,
    #[error("the configured checkout is missing")]
    Missing,
    #[error("the checkout has no commit yet")]
    NoCommit,
    #[error("the checkout cannot be read: {0}")]
    Unreadable(String),
}

/// The commit a checkout is at, or why no work can start from it.
pub type Observation = Result<String, NotReady>;

pub(crate) fn parse_memberships(response: &Value) -> Result<Vec<Membership>, serde_json::Error> {
    #[derive(Deserialize)]
    struct Response {
        locations: Vec<Membership>,
    }

    Response::deserialize(response).map(|response| response.locations)
}

/// Uncommitted changes do not matter: they are neither read nor touched.
pub(crate) fn observe(checkout: &Path) -> Observation {
    if !checkout.is_dir() {
        return Err(NotReady::Missing);
    }

    git::repository(checkout)
        .and_then(|repository| git::head_id(&repository))
        .map_err(|error| NotReady::Unreadable(error.to_string()))?
        .ok_or(NotReady::NoCommit)
}

impl Membership {
    pub(crate) fn is(&self, project_id: &str, generation: &str) -> bool {
        self.project_id == project_id && self.generation == generation
    }

    /// The next report for this generation. `observation` must have been made
    /// after this membership was fetched.
    pub(crate) fn report(&self, observation: &Observation) -> Value {
        serde_json::json!({
            "project_id": self.project_id,
            "generation": self.generation,
            "sequence": self.sequence.unwrap_or(0).saturating_add(1),
            "ready": observation.is_ok(),
            "revision": observation.as_ref().ok(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn membership(sequence: Value) -> Membership {
        let response = json!({"locations": [
            {"project_id": "p1", "generation": "g1", "sequence": sequence}
        ]});
        parse_memberships(&response).unwrap().remove(0)
    }

    fn fixture_git(root: &Path, args: &[&str]) -> String {
        let mut command = std::process::Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let output = command
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");

        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn a_report_has_exactly_the_fields_sacrum_accepts() {
        let revision = "0123456789abcdef0123456789abcdef01234567";

        assert_eq!(
            membership(Value::Null).report(&Ok(revision.into())),
            json!({
                "project_id": "p1", "generation": "g1", "sequence": 1,
                "ready": true, "revision": revision,
            })
        );
        let private = NotReady::Unreadable("/home/me/secret".into());
        assert_eq!(
            membership(json!(7)).report(&Err(private)),
            json!({
                "project_id": "p1", "generation": "g1", "sequence": 8,
                "ready": false, "revision": null,
            })
        );
    }

    #[test]
    fn a_malformed_membership_list_is_rejected() {
        for response in [
            json!({}),
            json!({"locations": null}),
            json!({"locations": [{"project_id": "p1"}]}),
            json!({"locations": [{"project_id": "p1", "generation": "g", "sequence": -1}]}),
        ] {
            assert!(parse_memberships(&response).is_err(), "{response}");
        }
    }

    #[test]
    fn only_a_repository_root_with_a_commit_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        assert_eq!(observe(&root), Err(NotReady::Missing));
        assert_eq!(observe(Path::new("")), Err(NotReady::Missing));

        std::fs::create_dir_all(root.join("nested")).unwrap();
        assert!(matches!(observe(&root), Err(NotReady::Unreadable(_))));

        let git = |args: &[&str]| fixture_git(&root, args);
        git(&["init", "-q"]);
        assert_eq!(observe(&root), Err(NotReady::NoCommit));

        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        assert_eq!(observe(&root), Ok(git(&["rev-parse", "HEAD"])));
        assert!(matches!(
            observe(&root.join("nested")),
            Err(NotReady::Unreadable(_))
        ));
    }
}
