//! What a machine says about the commits other locations reported, asked
//! through its local server and checked against Git's own count.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use tokio::sync::watch;
use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
use vertebrae_core::{ProjectRevisions, RevisionRelation};
use vertebrae_daemon::host::{LocalHost, WorkflowHostState};
use vertebrae_daemon::local_server::{
    LocalServer, LocalServerConfig, LocalServerRequest, LocalServerState,
};
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::ProjectSection;

#[path = "support/git.rs"]
mod support;

use support::{command, git};

const PROJECT: &str = "11111111-1111-4111-8111-111111111111";
const ELSEWHERE: &str = "22222222-2222-4222-8222-222222222222";
/// The asking machine, and two ready locations.
const MACHINES: [&str; 3] = ["asking", "studio", "attic"];

struct Lab {
    dir: tempfile::TempDir,
    server: LocalServer,
}

impl Lab {
    /// Clones of one remote. Only the first is known to the asking daemon.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        git(
            dir.path(),
            &["init", "-q", "--bare", "-b", "main", "remote"],
        );
        git(dir.path(), &["clone", "-q", "remote", "seed"]);
        let seed = dir.path().join("seed");
        git(&seed, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&seed, &["push", "-q", "origin", "HEAD:main"]);
        for machine in MACHINES {
            git(dir.path(), &["clone", "-q", "remote", machine]);
        }

        drop(LocalChatStore::open_installation(&data).unwrap());
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "").unwrap();
        let checkout = ProjectSection {
            id: PROJECT.into(),
            path: dir.path().join(MACHINES[0]).display().to_string(),
        };
        ProjectRegistry::in_data_dir(&data)
            .with_config(&config)
            .register("app", &checkout)
            .unwrap();

        let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
        let host = Arc::new(LocalHost::with_manager(manager));
        let (_, workflow) = watch::channel(WorkflowHostState::Unenrolled);
        let state = LocalServerState::new(
            LocalServerConfig::new().with_data_dir(&data),
            host,
            workflow,
            PathAuthorizer::with_roots(Vec::new()),
        );
        let server = LocalServer::bind(Arc::new(state)).await.unwrap();

        Self { dir, server }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn head(&self, machine: &str) -> String {
        git(&self.at(machine), &["rev-parse", "HEAD"])
    }

    /// The target of `project`, as JSON that names no local path.
    async fn ask(&self, project: &str, revisions: Vec<String>) -> Value {
        let request = LocalServerRequest::CompareRevisions {
            projects: vec![ProjectRevisions {
                project_id: project.parse().unwrap(),
                revisions,
            }],
        };
        let text = reqwest::Client::new()
            .post(format!("{}/api/v1/rpc", self.server.http_url()))
            .bearer_auth(self.server.bearer_token())
            .json(&request)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let root = self.dir.path().file_name().unwrap().to_str().unwrap();
        assert!(!text.contains(root), "{text}");

        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["data"]["kind"], "project_freshness", "{answer}");
        assert_eq!(answer["data"]["value"][0]["project_id"], project);
        answer["data"]["value"][0]["target"].clone()
    }
}

/// Git's own answer, from the repository of the machine that asked.
fn counted(asking: &Path, commit: &str, tip: &str) -> RevisionRelation {
    let object = format!("{commit}^{{commit}}");
    let known = command(asking).args(["cat-file", "-e", &object]).output();
    if !known.unwrap().status.success() {
        return RevisionRelation::NotFound;
    }

    let range = format!("{commit}...{tip}");
    let counts = git(asking, &["rev-list", "--left-right", "--count", &range]);
    let (ahead, behind) = counts.split_once('\t').unwrap();
    match (ahead.parse().unwrap(), behind.parse().unwrap()) {
        (0, 0) => RevisionRelation::Equal,
        (ahead, 0) => RevisionRelation::Ahead { ahead },
        (0, behind) => RevisionRelation::Behind { behind },
        (ahead, behind) => RevisionRelation::Diverged { ahead, behind },
    }
}

/// Machines commit, push to the integration branch or to one of their own, and
/// take in what the others pushed.
fn act(lab: &Lab, machine: &str, action: usize) {
    let checkout = lab.at(machine);
    match action {
        0 => {
            git(&checkout, &["commit", "-q", "--allow-empty", "-m", machine]);
        }
        // Refused when the branch moved on, as for any developer.
        1 => {
            let push = ["push", "-q", "origin", "HEAD:main"];
            command(&checkout).args(push).output().unwrap();
        }
        2 => {
            let own = format!("+HEAD:refs/heads/{machine}");
            git(&checkout, &["push", "-q", "origin", &own]);
        }
        3 => {
            git(&checkout, &["fetch", "-q", "origin"]);
        }
        _ => {
            git(
                &checkout,
                &["pull", "-q", "--no-rebase", "--no-edit", "origin", "main"],
            );
        }
    }
}

#[hegel::test(test_cases = 20, suppress_health_check = [HealthCheck::TooSlow])]
fn each_reported_commit_is_compared_as_git_counts(tc: TestCase) {
    let action = gs::tuples!(
        gs::integers::<usize>().max_value(MACHINES.len() - 1),
        gs::integers::<usize>().max_value(4)
    );
    let history: Vec<(usize, usize)> = tc.draw(gs::vecs(action).max_size(10));

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let lab = Lab::new().await;
        for (machine, action) in history {
            act(&lab, MACHINES[machine], action);
        }
        let heads: Vec<String> = MACHINES[1..].iter().map(|name| lab.head(name)).collect();
        let refs = || {
            git(
                &lab.at(MACHINES[0]),
                &["for-each-ref", "refs/heads", "refs/remotes"],
            )
        };
        let before = refs();

        let target = lab.ask(PROJECT, heads.clone()).await;

        let tip = git(&lab.at("remote"), &["rev-parse", "main"]);
        assert_eq!(target["state"], "fetched", "{target}");
        assert_eq!(
            (&target["branch"], &target["revision"]),
            (&json!("main"), &json!(tip))
        );
        let expected: Vec<Value> = heads
            .iter()
            .map(|head| {
                let relation = counted(&lab.at(MACHINES[0]), head, &tip);
                json!({ "revision": head, "relation": relation })
            })
            .collect();
        assert_eq!(target["compared"], json!(expected));
        assert_eq!(refs(), before);
        lab.server.shutdown().await;
    });
}

#[tokio::test]
async fn two_ready_locations_go_through_every_relation() {
    let lab = Lab::new().await;
    act(&lab, "studio", 0);
    act(&lab, "studio", 1);
    act(&lab, "attic", 0);
    act(&lab, "attic", 2);
    act(&lab, MACHINES[0], 3);
    let (equal, diverged) = (lab.head("studio"), lab.head("attic"));
    let behind = git(&lab.at("seed"), &["rev-parse", "HEAD"]);
    act(&lab, "studio", 0);
    act(&lab, "studio", 2);
    act(&lab, MACHINES[0], 3);
    let ahead = lab.head("studio");
    act(&lab, "studio", 0);
    let unpushed = lab.head("studio");

    let reported = [equal, behind, ahead, diverged, unpushed, "no commit".into()];
    let target = lab.ask(PROJECT, reported.to_vec()).await;

    let relations: Vec<&Value> = target["compared"]
        .as_array()
        .unwrap()
        .iter()
        .map(|compared| &compared["relation"])
        .collect();
    assert_eq!(
        json!(relations),
        json!([
            { "kind": "equal" },
            { "kind": "behind", "behind": 1 },
            { "kind": "ahead", "ahead": 1 },
            { "kind": "diverged", "ahead": 1, "behind": 1 },
            { "kind": "not_found" },
            { "kind": "unknown" },
        ])
    );
    lab.server.shutdown().await;
}

#[tokio::test]
async fn what_keeps_the_target_unknown_is_told_as_a_code() {
    let unknown = |reason: &str| json!({ "state": "unknown", "reason": reason });

    let lab = Lab::new().await;
    let head = vec![lab.head("studio")];
    assert_eq!(
        lab.ask(ELSEWHERE, head.clone()).await,
        unknown("no_checkout")
    );
    std::fs::rename(lab.at("remote"), lab.at("unplugged")).unwrap();
    assert_eq!(
        lab.ask(PROJECT, head.clone()).await,
        unknown("fetch_failed")
    );

    git(&lab.at(MACHINES[0]), &["remote", "remove", "origin"]);
    assert_eq!(lab.ask(PROJECT, head).await, unknown("no_target"));
    lab.server.shutdown().await;
}
