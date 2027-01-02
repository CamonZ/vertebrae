use std::collections::BTreeMap;
use std::process::Command;

use hegel::{HealthCheck, TestCase, generators as gs};

use vertebrae_sacrum_client::DeclaredRepository;

use super::*;

fn git(directory: &Path, args: &[&str]) {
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
}

/// A repository as a clone leaves it, without running Git.
fn clone(path: &Path, origin: &str) {
    init(path);
    let config = path.join(".git/config");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str(&format!(
        "[remote \"origin\"]\n\turl = https://user:SECRET@{origin}.git\n"
    ));
    std::fs::write(config, text).unwrap();
}

fn init(path: &Path) {
    let git = path.join(".git");
    for directory in ["objects", "refs/heads"] {
        std::fs::create_dir_all(git.join(directory)).unwrap();
    }
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        git.join("config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = false\n",
    )
    .unwrap();
}

fn home() -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().canonicalize().unwrap();
    (home, path)
}

fn paths(scan: &Scan) -> BTreeMap<PathBuf, String> {
    scan.checkouts
        .iter()
        .map(|found| (found.path.clone().into(), found.origin.as_str().to_owned()))
        .collect()
}

/// Repositories at generated places, some hidden, nested or outside the roots.
#[hegel::test(test_cases = 40, suppress_health_check = [HealthCheck::TooSlow])]
fn exactly_the_outermost_visible_repositories_under_the_roots_are_found(tc: TestCase) {
    let (_home, home) = home();
    let names = ["a", "b", ".hidden"];
    let directory = || {
        let depth = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        (0..depth)
            .map(|_| tc.draw(gs::sampled_from(names.to_vec())))
            .collect::<PathBuf>()
    };

    let repositories: BTreeSet<PathBuf> = (0..tc.draw(gs::integers::<usize>().max_value(6)))
        .map(|_| directory())
        .collect();
    for (n, repository) in repositories.iter().enumerate() {
        clone(&home.join(repository), &format!("host/{n}"));
    }
    let roots: BTreeSet<PathBuf> = (0..tc.draw(gs::integers::<usize>().max_value(3)))
        .map(|_| directory())
        .collect();

    let is_found = |repository: &PathBuf| {
        roots.iter().any(|root| {
            let Ok(below) = repository.strip_prefix(root) else {
                return false;
            };
            let hidden = below.iter().any(|name| name == ".hidden");
            let nested = repositories.iter().any(|outer| {
                outer != repository && repository.starts_with(outer) && outer.starts_with(root)
            });
            !hidden && !nested
        })
    };
    let expected: BTreeMap<PathBuf, String> = repositories
        .iter()
        .enumerate()
        .filter(|(_, repository)| is_found(repository))
        .map(|(n, repository)| (home.join(repository), format!("host/{n}")))
        .collect();

    let roots: BTreeSet<PathBuf> = roots.iter().map(|root| home.join(root)).collect();
    let known = repositories.iter().map(|path| home.join(path)).collect();
    for known in [Vec::new(), known] {
        // Only what an earlier scan found is ever known.
        let known: Vec<PathBuf> = known;
        let known = known
            .into_iter()
            .filter(|path| expected.contains_key(path))
            .collect();
        let scan = scan(roots.clone(), known, MAX_DIRECTORIES);
        assert!(scan.complete);
        assert_eq!(paths(&scan), expected);
        assert!(!format!("{scan:?}").contains("SECRET"));
    }
}

#[test]
fn linked_worktrees_and_links_are_not_checkouts_of_their_own() {
    let (_home, home) = home();
    let root = home.join("code");
    std::fs::create_dir_all(root.join("app")).unwrap();
    git(&root.join("app"), &["init", "-q"]);
    git(
        &root.join("app"),
        &["commit", "-q", "--allow-empty", "-m", "one"],
    );
    git(
        &root.join("app"),
        &["remote", "add", "origin", "git@host:team/app.git"],
    );
    git(
        &root.join("app"),
        &["worktree", "add", "-q", "../app-feature"],
    );
    clone(&home.join("outside"), "host/outside");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(home.join("outside"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(&root, home.join("root-link")).unwrap();
    }

    let found = scan(BTreeSet::from([root.clone()]), Vec::new(), MAX_DIRECTORIES);
    assert_eq!(
        paths(&found),
        BTreeMap::from([(root.join("app"), "host/team/app".to_owned())])
    );
    let linked = scan(
        BTreeSet::from([home.join("root-link")]),
        Vec::new(),
        MAX_DIRECTORIES,
    );
    assert!(linked.checkouts.is_empty());
}

#[test]
fn a_scan_that_did_not_see_everything_says_so_and_keeps_to_known_checkouts() {
    let (_home, home) = home();
    for n in 0..10 {
        clone(&home.join(format!("{n}")), &format!("host/{n}"));
    }
    let roots = BTreeSet::from([home.clone()]);

    let cut = scan(roots.clone(), vec![home.join("9")], 3);
    assert!(!cut.complete);
    assert!(paths(&cut).contains_key(&home.join("9")));

    let gone = scan(BTreeSet::from([home.join("gone")]), Vec::new(), 3);
    assert!(gone.complete && gone.checkouts.is_empty());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = home.join("locked");
        std::fs::create_dir(&locked).unwrap();
        let allow = |mode| {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o000);
        // Root can read it all the same.
        let is_locked = locked.read_dir().is_err();
        let scan = scan(roots, Vec::new(), MAX_DIRECTORIES);
        allow(0o700);
        assert_eq!(scan.complete, !is_locked);
        assert_eq!(scan.checkouts.len(), 10);
    }
}

fn declared(n: usize) -> DeclaredRepository {
    serde_json::from_value(json!({
        "id": uuid::Uuid::from_u128(n as u128),
        "project_id": uuid::Uuid::from_u128(1),
        "name": format!("repository-{n}"),
        "origin": format!("host/team/{n}"),
    }))
    .unwrap()
}

/// Sacrum applies a complete snapshot by replacing and a partial one by adding,
/// both for projects and for repositories.
#[hegel::test]
fn snapshots_add_up_to_the_inventory(tc: TestCase) {
    let count = || tc.draw(gs::sampled_from(vec![0, 1, 2, 499, 500, 501, 1000, 1203]));
    let sequence = tc.draw(gs::integers::<u32>().min_value(1).max_value(1000));
    let repositories = tc.draw(gs::booleans()).then(|| {
        (0..count())
            .map(|n| ObservedRepository {
                declared: declared(n),
                observation: Ok(format!("{n:040}")),
            })
            .collect::<Vec<_>>()
    });
    let inventory = Inventory {
        project_ids: (0..count()).map(|n| format!("id-{n}")).collect(),
        repositories,
        complete: tc.draw(gs::booleans()),
    };

    let snapshots = inventory.snapshots("g", sequence);

    let mut fields = BTreeSet::from(["version", "generation", "sequence", "complete", "checkouts"]);
    let version = match inventory.repositories {
        None => 1,
        Some(_) => {
            fields.extend(["ttl_seconds", "repositories"]);
            2
        }
    };
    let mut listed = BTreeSet::new();
    let mut seen = Vec::new();
    for (snapshot, expected) in snapshots.iter().zip(sequence..) {
        let object = snapshot.as_object().unwrap();
        assert_eq!(
            object.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            fields
        );
        assert_eq!(snapshot["version"], version);
        assert_eq!(snapshot["sequence"], expected);
        let checkouts = snapshot["checkouts"].as_array().unwrap();
        assert!(checkouts.len() <= 500);
        for checkout in checkouts {
            assert_eq!(checkout.as_object().unwrap().len(), 1);
            assert!(listed.insert(checkout["project_id"].as_str().unwrap().to_owned()));
        }
        if version == 2 {
            let repositories = snapshot["repositories"].as_array().unwrap();
            assert!(repositories.len() <= 500);
            assert!((1..=300).contains(&snapshot["ttl_seconds"].as_u64().unwrap()));
            seen.extend(repositories.iter().cloned());
        }
        assert_eq!(
            snapshot["complete"],
            inventory.complete && snapshots.len() == 1
        );
    }
    assert_eq!(listed, inventory.project_ids);
    let observed = inventory.repositories.iter().flatten();
    assert_eq!(
        seen,
        observed.map(ObservedRepository::report).collect::<Vec<_>>()
    );
}

#[test]
fn only_an_inventory_of_the_known_version_is_opened() {
    for (versions, takes_repositories) in [
        (None, false),
        (Some(json!([1])), false),
        (Some(json!([1, 2])), true),
        (Some(json!([1, 2, 3])), true),
    ] {
        let mut opened = json!({"version": 1, "generation": "g", "sequence": 0});
        if let Some(versions) = versions {
            opened["versions"] = versions;
        }
        assert_eq!(
            parse_opened(&opened).unwrap(),
            Opened {
                generation: "g".to_owned(),
                sequence: 0,
                takes_repositories,
            }
        );
    }

    for response in [
        json!({}),
        json!({"accepted": true}),
        json!({"version": 2, "generation": "g", "sequence": 0}),
        json!({"version": 1, "generation": null, "sequence": 0}),
        json!({"version": 1, "generation": "g", "sequence": -1}),
    ] {
        assert!(parse_opened(&response).is_err(), "{response}");
    }
}
