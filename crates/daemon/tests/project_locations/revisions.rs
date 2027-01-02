//! Commits that tickets need from each other, as real daemons prove them.

use super::*;

/// Connect again and return what each core then reports as readable.
async fn proven(sacrum: &Sacrum, cores: &[&Core]) -> Vec<Vec<(String, String)>> {
    let before = sacrum.change(|state| state.joined.clone());
    sacrum.reconnect().await;
    sacrum
        .until("the readable commits", |state| {
            cores.iter().all(|core| {
                let last = state.revision_reports.get(core.id).and_then(|it| it.last());
                last.is_some_and(|(connection, _)| *connection > before[core.id])
            })
        })
        .await;

    sacrum.change(|state| {
        cores
            .iter()
            .map(|core| {
                let (_, report) = state.revision_reports[core.id].last().unwrap();
                let text = |value: &Value| value.as_str().unwrap().to_owned();
                let entries = report["entries"].as_array().unwrap().iter();
                entries
                    .map(|entry| (text(&entry["project_id"]), text(&entry["revision"])))
                    .collect()
            })
            .collect()
    })
}

/// A commit counts once it is fetched, without being checked out. Nothing but
/// the owner's own fetch brings it there.
#[tokio::test]
async fn a_machine_proves_a_commit_once_its_owner_fetched_it() {
    let sacrum = Sacrum::start().await;
    let project = PROJECTS[0];
    sacrum.authorize(project, None);
    sacrum.change(|state| state.required_revisions = Some(BTreeMap::new()));
    let (mac, linux) = tokio::join!(Core::boot(CORES[0], &sacrum), Core::boot(CORES[1], &sacrum));
    for core in [&mac, &linux] {
        let checkout = core.checkout("app");
        core.configure(project, Some(checkout));
        sacrum.set(core.id, project, true);
    }
    let (made_at, needed_at) = (linux.checkout("app"), mac.checkout("app"));
    git(&made_at, &["checkout", "-q", "-b", "ticket"]);
    git(&made_at, &["commit", "-q", "--allow-empty", "-m", "ticket"]);
    let commit = git(&made_at, &["rev-parse", "HEAD"]);

    assert_eq!(proven(&sacrum, &[&mac, &linux]).await, [[], []]);

    let needs = BTreeMap::from([(project.to_owned(), vec![commit.clone()])]);
    sacrum.change(|state| state.required_revisions = Some(needs));
    let entry = (project.to_owned(), commit);
    let found = proven(&sacrum, &[&mac, &linux]).await;
    assert_eq!(found, [vec![], vec![entry.clone()]]);

    let head = git(&needed_at, &["rev-parse", "HEAD"]);
    let refs = git(&needed_at, &["for-each-ref"]);
    git(
        &needed_at,
        &["fetch", "-q", made_at.to_str().unwrap(), "ticket"],
    );
    let found = proven(&sacrum, &[&mac, &linux]).await;
    assert_eq!(found, [vec![entry.clone()], vec![entry]]);
    assert_eq!(git(&needed_at, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&needed_at, &["for-each-ref"]), refs);
}

/// An older Sacrum gets no message that it could refuse, and everything else
/// goes on.
#[tokio::test]
async fn an_older_sacrum_gets_no_readable_commits() {
    let sacrum = Sacrum::start().await;
    sacrum.authorize(PROJECTS[0], None);
    let core = Core::boot(CORES[0], &sacrum).await;
    core.configure(PROJECTS[0], Some(core.checkout("app")));
    sacrum.set(core.id, PROJECTS[0], true);

    sacrum.reconnect().await;
    sacrum.reconnect().await;
    let step = sacrum.run(core.id, PROJECTS[0], "echo done");
    assert!(sacrum.status(&step, "completed").await.contains("done"));

    sacrum.change(|state| {
        assert!(state.revision_reports.is_empty());
        assert!(state.refused.is_empty(), "{:?}", state.refused);
    });
    assert!(!core.log().contains("Needed commits are unknown"));
}
