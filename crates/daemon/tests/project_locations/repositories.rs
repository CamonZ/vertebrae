//! One project of several repositories, registered as the folder around them.

use super::*;

const MARKET: &str = "git.test/team/market_processor";
const GATEWAY: &str = "git.test/team/trade_gateway";
const FORK: &str = "git.test/fork/trade_gateway";

/// The ID the fake Sacrum gives the repository with `origin`.
fn id_of(origin: &str) -> String {
    let n = if origin == MARKET { 1 } else { 2 };
    Uuid::from_u128(n).to_string()
}

fn declared(origin: &str) -> Value {
    let (_, name) = origin.rsplit_once('/').unwrap();
    json!({
        "id": id_of(origin), "project_id": PROJECTS[0], "name": name, "origin": origin,
    })
}

fn ready(revision: &str) -> (Value, Value) {
    (json!(true), json!(revision))
}

fn commit(repository: &Path) -> String {
    git(
        repository,
        &["commit", "-q", "--allow-empty", "-m", "more work"],
    );
    git(repository, &["rev-parse", "HEAD"])
}

/// Look again on `core`, and check all that Sacrum now knows of its repositories.
async fn expect(sacrum: &Sacrum, core: &Core, expected: &[(&str, (Value, Value))]) {
    sacrum.rediscover().await;
    let expected: BTreeMap<_, _> = expected
        .iter()
        .map(|(origin, state)| (id_of(origin), state.clone()))
        .collect();
    sacrum.change(|state| {
        assert_eq!(
            state.inventories[core.id].repositories,
            expected,
            "{}",
            core.log()
        );
        assert!(state.refused.is_empty(), "{:?}", state.refused);
    });
    assert!(
        !core.code().join(".git").exists(),
        "the folder is no repository"
    );
    assert!(!core.log().contains("SECRET"));
}

/// Both machines register the folder once. One has all repositories and the
/// other a part of them, which changes without registering again.
#[tokio::test]
async fn a_folder_is_registered_once_and_its_repositories_are_followed() {
    let sacrum = Sacrum::start().await;
    let project = PROJECTS[0];
    sacrum.authorize(project, Some(MARKET));
    sacrum.change(|state| state.declared = Some(vec![declared(MARKET), declared(GATEWAY)]));
    let (mac, linux) = tokio::join!(Core::boot(CORES[0], &sacrum), Core::boot(CORES[1], &sacrum));

    let mut market = Vec::new();
    for core in [&mac, &linux] {
        let repository = core.clone_of(MARKET, "market_processor");
        market.push(git(&repository, &["rev-parse", "HEAD"]));
        core.configure(project, Some(core.code()));
        sacrum.set(core.id, project, true);
    }
    let gateway = mac.clone_of(GATEWAY, "trade_gateway");
    let gateway_head = git(&gateway, &["rev-parse", "HEAD"]);

    let both = [(MARKET, ready(&market[0])), (GATEWAY, ready(&gateway_head))];
    expect(&sacrum, &mac, &both).await;
    expect(&sacrum, &linux, &[(MARKET, ready(&market[1]))]).await;
    for (core, revision) in [&mac, &linux].into_iter().zip(&market) {
        assert_eq!(sacrum.inventory(core.id), [project]);
        sacrum
            .until("the project's own repository to be ready", |state| {
                state.memberships[&key(core.id, project)].observed == Some(Some(revision.clone()))
            })
            .await;
    }

    // Work starts in the folder, where all repositories are at hand.
    let step = sacrum.run(linux.id, project, "pwd -P; ls");
    let output = sacrum.status(&step, "completed").await;
    assert!(output.contains(linux.code().to_str().unwrap()), "{output}");

    // A sibling is added later; a fork in its place is not taken for it.
    let added = linux.clone_of(FORK, "trade_gateway");
    expect(&sacrum, &linux, &[(MARKET, ready(&market[1]))]).await;
    std::fs::remove_dir_all(&added).unwrap();
    let added = linux.clone_of(GATEWAY, "trade_gateway");
    let first = git(&added, &["rev-parse", "HEAD"]);
    let both = [(MARKET, ready(&market[1])), (GATEWAY, ready(&first))];
    expect(&sacrum, &linux, &both).await;

    // Each repository has a commit of its own, whatever its worktrees are at.
    git(&added, &["worktree", "add", "-q", "-b", "task", "../task"]);
    commit(&linux.code().join("task"));
    expect(&sacrum, &linux, &both).await;
    let second = commit(&added);
    let both = [(MARKET, ready(&market[1])), (GATEWAY, ready(&second))];
    expect(&sacrum, &linux, &both).await;

    // Nobody can tell which of two clones is meant.
    let twin = linux.clone_of(GATEWAY, "twin");
    let unclear = (GATEWAY, (Value::Null, Value::Null));
    expect(&sacrum, &linux, &[(MARKET, ready(&market[1])), unclear]).await;

    // What leads out of the folder does not count, and what is gone is gone.
    std::fs::remove_dir_all(&twin).unwrap();
    let outside = linux.home.path().join("outside");
    std::fs::rename(&added, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &added).unwrap();
    expect(&sacrum, &linux, &[(MARKET, ready(&market[1]))]).await;
}

/// Only the repository itself is registered, on a machine without siblings.
#[tokio::test]
async fn a_registered_repository_is_reported_as_the_declared_one() {
    let sacrum = Sacrum::start().await;
    sacrum.authorize(PROJECTS[0], None);
    sacrum.change(|state| state.declared = Some(vec![declared(MARKET), declared(GATEWAY)]));
    let core = Core::boot(CORES[0], &sacrum).await;
    let market = core.clone_of(MARKET, "market_processor");
    core.clone_of(GATEWAY, "trade_gateway");
    core.configure(PROJECTS[0], Some(market.clone()));

    let revision = git(&market, &["rev-parse", "HEAD"]);
    expect(&sacrum, &core, &[(MARKET, ready(&revision))]).await;
}

/// An origin that changes during a round is refused, and looked up again.
#[tokio::test]
async fn a_repository_that_is_no_longer_declared_is_not_insisted_on() {
    let sacrum = Sacrum::start().await;
    sacrum.authorize(PROJECTS[0], Some(MARKET));
    sacrum.change(|state| state.declared = Some(vec![declared(MARKET)]));
    let core = Core::boot(CORES[0], &sacrum).await;
    core.clone_of(MARKET, "market_processor");
    core.configure(PROJECTS[0], Some(core.code()));
    sacrum.change(|state| state.refuse_inventory = Some("unknown_repository"));
    sacrum.push(core.id, Push::Disconnect);
    sacrum
        .until("the refusal", |state| {
            state.refused == ["unknown_repository"]
        })
        .await;

    sacrum.change(|state| {
        state.refused.clear();
        state.declared = Some(Vec::new());
    });
    expect(&sacrum, &core, &[]).await;
}
