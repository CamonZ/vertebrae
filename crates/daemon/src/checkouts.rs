//! This location's project memberships in Sacrum, and what it observes in the
//! checkouts that serve them.
//!
//! Observing only reads the repository. Paths and the reason a checkout is not
//! ready stay in the local log.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;
use vertebrae_worktree_changes::git;

use crate::repositories::Repositories;

pub(crate) const MEMBERSHIPS_EVENT: &str = "project_locations";
pub(crate) const REPORT_EVENT: &str = "checkout_report";

/// A project the owner enabled at this location.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Membership {
    pub project_id: String,
    /// Changes whenever the membership is disabled or enabled again.
    generation: String,
    /// The last report Sacrum accepted for this generation.
    sequence: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotReady {
    #[error("no checkout is configured here for this project")]
    NotConfigured,
    #[error("the configured checkout is missing")]
    Missing,
    #[error("several repositories in the checkout have the same origin: {0:?}")]
    Ambiguous(Vec<String>),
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

/// In a folder around several repositories, the project's own checkout is the
/// one with its `origin`.
pub(crate) fn observe(checkout: &Path, origin: Option<&str>) -> Observation {
    if !checkout.is_dir() {
        return Err(NotReady::Missing);
    }

    let of_folder = || Repositories::of(checkout).observe(origin?);
    match head_of(checkout) {
        Err(NotReady::Unreadable(error)) => of_folder().unwrap_or(Err(NotReady::Unreadable(error))),
        observation => observation,
    }
}

/// Uncommitted changes do not matter: they are neither read nor touched.
pub(crate) fn head_of(checkout: &Path) -> Observation {
    git::head_at(checkout)
        .map_err(|error| NotReady::Unreadable(error.to_string()))?
        .ok_or(NotReady::NoCommit)
}

impl Membership {
    pub(crate) fn is(&self, project_id: &str, generation: &str) -> bool {
        self.project_id == project_id && self.generation == generation
    }

    /// The next report for this generation. `observation` must have been made
    /// after this membership was fetched. `None` once the sequence cannot grow:
    /// repeating the last one would pass a new observation off as an old report.
    pub(crate) fn report(&self, observation: &Observation) -> Option<Value> {
        let sequence = self.sequence.unwrap_or(0).checked_add(1)?;

        Some(serde_json::json!({
            "project_id": self.project_id,
            "generation": self.generation,
            "sequence": sequence,
            "ready": observation.is_ok(),
            "revision": observation.as_ref().ok(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;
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
            Some(json!({
                "project_id": "p1", "generation": "g1", "sequence": 1,
                "ready": true, "revision": revision,
            }))
        );
        let private = NotReady::Unreadable("/home/me/secret".into());
        assert_eq!(
            membership(json!(7)).report(&Err(private)),
            Some(json!({
                "project_id": "p1", "generation": "g1", "sequence": 8,
                "ready": false, "revision": null,
            }))
        );
    }

    /// The sequence reported after Sacrum lists `field` in a membership, both
    /// as JSON text.
    fn reported_after(field: &str) -> Result<Option<String>, serde_json::Error> {
        let listed =
            format!(r#"{{"locations": [{{"project_id": "p1", "generation": "g1"{field}}}]}}"#);
        let memberships = parse_memberships(&serde_json::from_str(&listed)?)?;
        let report = memberships[0].report(&Err(NotReady::Missing));

        Ok(report.map(|report| report["sequence"].to_string()))
    }

    #[test]
    fn sequences_keep_their_exact_value_on_the_wire() {
        for (field, reported) in [
            ("", Some("1")),
            (r#", "sequence": null"#, Some("1")),
            // The highest sequence Sacrum accepts today is 2147483647.
            (r#", "sequence": 2147483646"#, Some("2147483647")),
            (r#", "sequence": 2147483647"#, Some("2147483648")),
            (r#", "sequence": 4294967295"#, Some("4294967296")),
            (r#", "sequence": 4294967296"#, Some("4294967297")),
            (
                r#", "sequence": 18446744073709551614"#,
                Some("18446744073709551615"),
            ),
            (r#", "sequence": 18446744073709551615"#, None),
        ] {
            assert_eq!(
                reported_after(field).unwrap().as_deref(),
                reported,
                "{field}"
            );
        }

        for field in [
            r#", "sequence": 18446744073709551616"#,
            r#", "sequence": 1.5"#,
            r#", "sequence": "1""#,
        ] {
            assert!(reported_after(field).is_err(), "{field}");
        }
    }

    /// Sacrum takes a new observation only when its sequence is above the last
    /// one. The model counts in `u128`, where nothing here can overflow.
    #[hegel::test]
    fn every_report_is_the_successor_of_the_last_accepted_one(tc: hegel::TestCase) {
        let boundary = tc.draw(gs::sampled_from(vec![
            0,
            u128::from(u32::MAX),
            u128::from(u64::MAX),
        ]));
        let below = tc.draw(gs::integers::<u128>().max_value(5));
        let reports = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let mut last = boundary.saturating_sub(below);

        for _ in 0..reports {
            let reported = reported_after(&format!(r#", "sequence": {last}"#)).unwrap();
            let next = last + 1;

            if next > u128::from(u64::MAX) {
                assert_eq!(reported, None, "after {last}");
                break;
            }
            assert_eq!(reported, Some(next.to_string()), "after {last}");
            last = next;
        }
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
    fn only_a_repository_root_or_a_committed_directory_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        assert_eq!(observe(&root, None), Err(NotReady::Missing));
        assert_eq!(observe(Path::new(""), None), Err(NotReady::Missing));

        std::fs::create_dir_all(root.join("nested")).unwrap();
        assert!(matches!(observe(&root, None), Err(NotReady::Unreadable(_))));

        let git = |args: &[&str]| fixture_git(&root, args);
        git(&["init", "-q"]);
        assert_eq!(observe(&root, None), Err(NotReady::NoCommit));

        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        assert_eq!(observe(&root, None), Ok(git(&["rev-parse", "HEAD"])));
        assert!(matches!(
            observe(&root.join("nested"), None),
            Err(NotReady::Unreadable(_))
        ));

        // A project in a monorepo is part of its commit.
        std::fs::write(root.join("nested/file"), "").unwrap();
        git(&["add", "nested"]);
        assert!(observe(&root.join("nested"), None).is_err());
        git(&["commit", "-q", "-m", "two"]);
        assert_eq!(
            observe(&root.join("nested"), None),
            Ok(git(&["rev-parse", "HEAD"]))
        );
        assert!(observe(&root.join("nested/file"), None).is_err());
    }
}
