use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use uuid::Uuid;

use super::*;

/// A copy of Sacrum's `test/support/fixtures/revision_evidence.json`.
const SACRUM_FIXTURE: &str = include_str!("../../fixtures/revision_evidence.json");

const ABSENT: &str = "ffffffffffffffffffffffffffffffffffffffff";
const MARKET: &str = "git.test/team/market";
const GATEWAY: &str = "git.test/team/gateway";

/// What `Sacrum.RevisionEvidence` accepts, as project and commit.
fn parse(revisions: &Value) -> Option<Vec<(Uuid, String)>> {
    let fields = revisions.as_object()?;
    let entries = fields.get("entries")?.as_array()?;
    let well_formed = fields.len() == 3
        && fields.get("version") == Some(&json!(1))
        && (1..=300).contains(&fields.get("ttl_seconds")?.as_u64()?)
        && entries.len() <= 128;
    let parsed = entries
        .iter()
        .map(|entry| {
            let revision = entry["revision"].as_str()?;
            let is_hex = |it: u8| it.is_ascii_digit() || (b'a'..=b'f').contains(&it);
            let is_full = [40, 64].contains(&revision.len()) && revision.bytes().all(is_hex);
            let project = Uuid::parse_str(entry["project_id"].as_str()?).ok()?;
            (is_full && entry.as_object()?.len() == 2).then(|| (project, revision.to_owned()))
        })
        .collect::<Option<Vec<_>>>()?;
    let distinct: BTreeSet<_> = parsed.iter().collect();

    (well_formed && distinct.len() == parsed.len()).then_some(parsed)
}

#[test]
fn the_model_of_sacrums_parser_agrees_with_its_fixture() {
    for case in serde_json::from_str::<Vec<Value>>(SACRUM_FIXTURE).unwrap() {
        let Some(revisions) = case["report"].get("revisions") else {
            continue;
        };
        let is_malformed = case["reason"] == "invalid_report";
        assert_eq!(parse(revisions).is_none(), is_malformed, "{}", case["name"]);
    }
}

fn git(directory: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn repository(path: &Path, origin: &str) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q"]);
    git(
        path,
        &["remote", "add", "origin", &format!("https://{origin}.git")],
    );
    commit(path);
}

fn commit(path: &Path) -> String {
    git(
        path,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("{}", Uuid::new_v4()),
        ],
    );
    git(path, &["rev-parse", "HEAD"])
}

fn required(project: Uuid, revisions: Vec<String>) -> RequiredRevisions {
    RequiredRevisions {
        project_id: project.into(),
        origins: vec![MARKET.into(), GATEWAY.into()],
        revisions,
    }
}

fn reported(required: &[RequiredRevisions], checkouts: &[(Uuid, &Path)]) -> Vec<(Uuid, String)> {
    let checkouts = checkouts
        .iter()
        .map(|(id, path)| ((*id).into(), path.to_path_buf()))
        .collect();
    let found = ReadableRevisions::find(required, &checkouts, Instant::now());
    let message = found.payload().unwrap();

    assert_eq!(message.as_object().unwrap().len(), 1, "{message}");
    parse(&message["revisions"]).unwrap_or_else(|| panic!("Sacrum refuses {message}"))
}

/// Everything about a repository that a search could change.
fn state(path: &Path) -> [String; 3] {
    [
        git(path, &["for-each-ref"]),
        git(path, &["status", "--porcelain=v2", "--branch"]),
        git(path, &["count-objects", "-v"]),
    ]
}

/// Commits are made in a producer, fetched or not, and left behind by a reset.
/// Exactly those whose objects arrived are reported, whatever is checked out.
#[hegel::test(test_cases = 20, suppress_health_check = [HealthCheck::TooSlow])]
fn a_commit_is_reported_exactly_while_it_is_here(tc: TestCase) {
    let home = tempfile::tempdir().unwrap();
    let (producer, consumer) = (home.path().join("a"), home.path().join("b"));
    repository(&producer, MARKET);
    repository(&consumer, MARKET);
    let from = producer.to_str().unwrap();
    let project = Uuid::from_u128(1);
    let mut made = Vec::new();
    let mut here = BTreeSet::new();

    for _ in 0..tc.draw(gs::integers::<usize>().min_value(2).max_value(7)) {
        match tc.draw(gs::integers::<usize>().max_value(3)) {
            0 | 1 => made.push(commit(&producer)),
            2 => {
                git(&consumer, &["fetch", "-q", from, "HEAD"]);
                here.extend(made.iter().cloned());
            }
            _ => {
                here.insert(commit(&consumer));
                made.extend(
                    here.iter()
                        .filter(|it| !made.contains(it))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                git(&consumer, &["reset", "-q", "--soft", "HEAD~1"]);
            }
        }

        let before = state(&consumer);
        let needed: Vec<String> = made.iter().cloned().chain([ABSENT.into()]).collect();
        let found = reported(&[required(project, needed)], &[(project, &consumer)]);

        let found: BTreeSet<String> = found.into_iter().map(|(_, revision)| revision).collect();
        assert_eq!(found, here);
        assert_eq!(state(&consumer), before, "looking changes nothing");
    }
}

#[test]
fn a_folder_is_searched_only_where_its_projects_work_belongs() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("tradebananas");
    let project = Uuid::from_u128(1);
    for (name, origin) in [
        ("market", MARKET),
        ("gateway", GATEWAY),
        ("fork", "git.test/fork/gateway"),
    ] {
        repository(&folder.join(name), origin);
    }
    let [market, gateway, fork] =
        ["market", "gateway", "fork"].map(|name| git(&folder.join(name), &["rev-parse", "HEAD"]));
    let needed = vec![market.clone(), gateway.clone(), fork];
    let found = || reported(&[required(project, needed.clone())], &[(project, &folder)]);

    assert_eq!(found(), [(project, market.clone()), (project, gateway)]);

    // Nobody can tell which of two clones work would use.
    repository(&folder.join("twin"), GATEWAY);
    assert_eq!(found(), [(project, market)]);
}

#[test]
fn projects_without_a_checkout_or_a_need_are_not_named() {
    let home = tempfile::tempdir().unwrap();
    repository(home.path(), MARKET);
    let head = git(home.path(), &["rev-parse", "HEAD"]);
    let [served, idle, elsewhere] = [1, 2, 3].map(Uuid::from_u128);
    let needs = [
        required(served, vec![head.clone()]),
        required(idle, Vec::new()),
        required(elsewhere, vec![head.clone()]),
    ];
    let gone = home.path().join("gone");

    let found = reported(&needs, &[(served, home.path()), (idle, home.path())]);
    assert_eq!(found, [(served, head)]);
    assert_eq!(reported(&needs, &[(served, &gone)]), []);
}

#[test]
fn over_the_limit_each_project_keeps_its_latest_commits() {
    let home = tempfile::tempdir().unwrap();
    repository(home.path(), MARKET);
    let tree = git(home.path(), &["rev-parse", "HEAD^{tree}"]);
    let commits: Vec<String> = (0..100)
        .map(|n| git(home.path(), &["commit-tree", &tree, "-m", &n.to_string()]))
        .collect();
    let projects = [1, 2].map(Uuid::from_u128);

    let found = reported(
        &projects.map(|project| required(project, commits.clone())),
        &projects.map(|project| (project, home.path())),
    );

    for project in projects {
        let kept: Vec<_> = found.iter().filter(|(id, _)| *id == project).collect();
        assert_eq!(kept.len(), 64);
        assert!(
            kept.iter()
                .zip(&commits)
                .all(|((_, it), commit)| it == commit)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_result_expires_by_its_own_age() {
    let found = ReadableRevisions {
        entries: Vec::new(),
        since: Instant::now(),
    };
    let ttl = || {
        found
            .payload()
            .map(|it| it["revisions"]["ttl_seconds"].clone())
    };
    assert_eq!(ttl(), Some(json!(90)));

    tokio::time::advance(Duration::from_secs(60)).await;
    assert_eq!(ttl(), Some(json!(30)));

    tokio::time::advance(Duration::from_secs(30)).await;
    assert_eq!(ttl(), None);
}
