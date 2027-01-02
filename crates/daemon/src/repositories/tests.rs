use std::collections::BTreeSet;
use std::process::Command;

use hegel::{HealthCheck, TestCase, generators as gs};

use super::*;
use crate::checkouts::observe;

const PROJECT: &str = "11111111-1111-4111-8111-111111111111";
const MARKET: &str = "host/team/market_processor";
const GATEWAY: &str = "host/team/trade_gateway";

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

fn commit(repository: &Path) -> String {
    git(repository, &["commit", "-q", "--allow-empty", "-m", "work"]);
    git(repository, &["rev-parse", "HEAD"])
}

/// A clone without a commit.
fn clone(path: &Path, origin: &str) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q"]);
    let url = format!("https://user:SECRET@{origin}.git");
    git(path, &["remote", "add", "origin", &url]);
}

fn declare(origins: &[&str]) -> Vec<DeclaredRepository> {
    origins
        .iter()
        .zip(1_u128..)
        .map(|(origin, n)| {
            let id = uuid::Uuid::from_u128(n);
            let declared = json!({
                "id": id, "project_id": PROJECT, "origin": origin, "name": format!("r{n}"),
            });
            serde_json::from_value(declared).unwrap()
        })
        .collect()
}

/// By origin, what is reported as `ready` and `revision`.
fn reported(checkout: &Path, origins: &[&str]) -> (BTreeMap<String, (Value, Value)>, bool) {
    let checkouts = BTreeMap::from([(PROJECT.to_owned(), checkout.to_owned())]);
    let (observed, complete) = observe_declared(declare(origins), &checkouts);
    let reports = observed.iter().map(ObservedRepository::report);
    let by_origin = reports
        .map(|report| {
            let text = report.to_string();
            assert!(!text.contains("SECRET") && !text.contains(checkout.to_str().unwrap()));
            assert_eq!(report.as_object().unwrap().len(), 4);
            let origin = report["origin"].as_str().unwrap().to_owned();
            (
                origin,
                (report["ready"].clone(), report["revision"].clone()),
            )
        })
        .collect();
    (by_origin, complete)
}

fn folder() -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().canonicalize().unwrap().join("tradebananas");
    std::fs::create_dir(&folder).unwrap();
    (home, folder)
}

/// Clones come, go, commit, change their remote, and get linked worktrees and
/// links beside them. What is reported is always what the disk holds then.
#[hegel::test(test_cases = 25, suppress_health_check = [HealthCheck::TooSlow])]
fn a_folder_is_reported_as_its_main_checkouts_are(tc: TestCase) {
    const PLACES: [&str; 3] = ["market_processor", "trade_gateway", "other"];
    const ORIGINS: [&str; 3] = [MARKET, GATEWAY, "host/fork/undeclared"];
    let (home, folder) = folder();
    let outside = home.path().join("outside");
    clone(&outside, GATEWAY);
    commit(&outside);
    // By place, the origin and the commit, if any.
    let mut disk = BTreeMap::<&str, (&str, Option<String>)>::new();

    for step in 0..tc.draw(gs::integers::<usize>().min_value(4).max_value(14)) {
        let place = tc.draw(gs::sampled_from(PLACES.to_vec()));
        let path = folder.join(place);
        let origin = tc.draw(gs::sampled_from(ORIGINS.to_vec()));
        let action = tc.draw(gs::integers::<usize>().max_value(6));
        match (action, disk.get_mut(place)) {
            (0..=2, None) => {
                clone(&path, origin);
                disk.insert(place, (origin, None));
            }
            (0 | 1, Some((_, head))) => *head = Some(commit(&path)),
            (2, Some(_)) => {
                std::fs::remove_dir_all(&path).unwrap();
                disk.remove(place);
            }
            (3, Some((now, _))) => {
                git(
                    &path,
                    &[
                        "remote",
                        "set-url",
                        "origin",
                        &format!("git@{}", origin.replacen('/', ":", 1)),
                    ],
                );
                *now = origin;
            }
            (4, Some((_, Some(_)))) => {
                let (linked, branch) = (format!("../linked-{step}"), format!("b{step}"));
                git(&path, &["worktree", "add", "-q", "-b", &branch, &linked]);
                commit(&folder.join(format!("linked-{step}")));
            }
            (5, _) => {
                let link = folder.join(format!("link-{step}"));
                std::os::unix::fs::symlink(&outside, link).unwrap();
            }
            (6, _) => clone(&folder.join(format!("deep-{step}/inside")), GATEWAY),
            _ => {}
        }

        let declared = [MARKET, GATEWAY];
        let expected: BTreeMap<String, (Value, Value)> = declared
            .into_iter()
            .filter_map(|origin| {
                let clones: Vec<_> = disk.values().filter(|(of, _)| *of == origin).collect();
                let state = match clones.as_slice() {
                    [] => return None,
                    [(_, Some(head))] => (json!(true), json!(head)),
                    [(_, None)] => (json!(false), Value::Null),
                    _ => (Value::Null, Value::Null),
                };
                Some((origin.to_owned(), state))
            })
            .collect();
        assert_eq!(
            reported(&folder, &declared),
            (expected.clone(), true),
            "{disk:?}"
        );

        let own = observe(&folder, Some(MARKET)).ok();
        let market = expected.get(MARKET).map(|(_, revision)| revision.clone());
        assert_eq!(json!(own), market.unwrap_or_default());
        assert!(!folder.join(".git").exists());
    }
}

#[test]
fn a_repository_and_a_directory_in_one_stand_for_themselves() {
    let (_home, folder) = folder();
    let market = folder.join("market_processor");
    clone(&market, MARKET);
    std::fs::create_dir(market.join("app")).unwrap();
    std::fs::write(market.join("app/file"), "").unwrap();
    git(&market, &["add", "."]);
    let revision = commit(&market);
    clone(&folder.join("trade_gateway"), GATEWAY);

    for checkout in [market.clone(), market.join("app")] {
        let (found, complete) = reported(&checkout, &[MARKET, GATEWAY]);
        let ready = (json!(true), json!(revision));
        assert_eq!(found, BTreeMap::from([(MARKET.to_owned(), ready)]));
        assert!(complete, "the sibling is not part of this checkout");
        // The project's own origin does not matter where there is no choice.
        assert_eq!(observe(&checkout, Some(GATEWAY)), Ok(revision.clone()));
        assert!(!is_folder(&checkout));
    }
    assert!(is_folder(&folder));
}

#[test]
fn a_folder_without_its_own_repository_is_not_ready() {
    let (_home, folder) = folder();
    let market = folder.join("market_processor");
    clone(&market, MARKET);
    commit(&market);

    assert!(matches!(
        observe(&folder, None),
        Err(NotReady::Unreadable(_))
    ));
    assert!(matches!(
        observe(&folder, Some(GATEWAY)),
        Err(NotReady::Unreadable(_))
    ));
    clone(&folder.join("again"), MARKET);
    assert!(matches!(
        observe(&folder, Some(MARKET)),
        Err(NotReady::Ambiguous(paths)) if paths.len() == 2
    ));
}

#[test]
fn absence_is_only_claimed_after_seeing_everything() {
    let (_home, folder) = folder();
    let nothing = BTreeMap::new();
    assert_eq!(reported(&folder, &[MARKET]), (nothing.clone(), true));
    let gone = folder.join("gone");
    assert_eq!(reported(&gone, &[MARKET]), (nothing.clone(), true));
    // A project that is not served here has no repositories here.
    assert_eq!(
        observe_declared(declare(&[MARKET]), &BTreeMap::new()),
        (Vec::new(), true)
    );

    let broken = folder.join("broken");
    std::fs::create_dir_all(broken.join(".git")).unwrap();
    assert_eq!(reported(&broken, &[MARKET]), (nothing.clone(), false));

    use std::os::unix::fs::PermissionsExt;
    let locked = folder.join("locked");
    std::fs::create_dir(&locked).unwrap();
    let allow = |mode| {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o000);
    // Root can read it all the same.
    let is_locked = locked.read_dir().is_err();
    let seen = reported(&folder, &[MARKET]);
    allow(0o700);
    assert_eq!(seen, (nothing.clone(), !is_locked));

    let names: BTreeSet<String> = (0..=vertebrae_project_registry::MAX_ENTRIES)
        .map(|n| format!("file-{n}"))
        .collect();
    for name in names {
        std::fs::write(folder.join(name), "").unwrap();
    }
    assert_eq!(reported(&folder, &[MARKET]), (nothing, false));
}
