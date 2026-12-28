use super::*;
use std::collections::HashMap;
use vertebrae_github::{
    ActionsJob, ActionsRun, CheckOutcome, CheckStatus, ReferencedWorkflow, RepoRef,
};

const HEAD: &str = "head";
const MERGE: &str = "merge";
const MAIN: &str = ".github/workflows/main.yml";

/// One run and the workflow files it was made from, by `path@sha`.
struct FakeRun {
    run: ActionsRun,
    jobs: Vec<ActionsJob>,
    files: HashMap<String, String>,
}

impl RunLookup for FakeRun {
    async fn run(
        &self,
        _: &RepoRef,
        _: u64,
        attempt: Option<u32>,
    ) -> Result<ActionsRun, GitHubError> {
        let mut run = self.run.clone();
        run.attempt = attempt.unwrap_or(run.attempt);
        Ok(run)
    }

    async fn run_jobs(&self, _: &RepoRef, _: u64, _: u32) -> Result<Vec<ActionsJob>, GitHubError> {
        Ok(self.jobs.clone())
    }

    async fn workflow_file(
        &self,
        repo: &RepoRef,
        path: &str,
        sha: &str,
    ) -> Result<Arc<str>, GitHubError> {
        let at = match repo.full_name().as_str() {
            "example/demo-repo" => format!("{path}@{sha}"),
            other => format!("{other}/{path}@{sha}"),
        };
        let text = self.files.get(&at).map(|text| text.as_str().into());
        text.ok_or(GitHubError::NotFound { message: at })
    }
}

/// `12:MM:SS` of one day from seconds, so times compare as GitHub's do.
fn at(seconds: u32) -> String {
    format!("2026-12-28T12:{:02}:{:02}Z", seconds / 60, seconds % 60)
}

/// A job that waited a second for its runner.
fn job(name: &str, start: u32, end: u32) -> ActionsJob {
    ActionsJob {
        id: 0,
        name: name.into(),
        url: None,
        status: CheckStatus::Passed,
        outcome: Some(CheckOutcome::Success),
        created_at: Some(at(start - 1)),
        started_at: Some(at(start)),
        completed_at: Some(at(end)),
    }
}

fn skipped(name: &str, end: u32) -> ActionsJob {
    ActionsJob {
        outcome: Some(CheckOutcome::Skipped),
        started_at: None,
        ..job(name, end, end)
    }
}

impl FakeRun {
    fn new(workflow: &str, jobs: Vec<ActionsJob>) -> Self {
        let jobs = jobs
            .into_iter()
            .zip(1..)
            .map(|(job, id)| ActionsJob { id, ..job });
        Self {
            run: ActionsRun {
                id: 9,
                name: "CI".into(),
                url: None,
                event: "pull_request".into(),
                attempt: 1,
                finished: true,
                started_at: Some(at(0)),
                head_sha: HEAD.into(),
                path: MAIN.into(),
                referenced_workflows: Vec::new(),
            },
            jobs: jobs.collect(),
            files: HashMap::from([(format!("{MAIN}@{HEAD}"), workflow.to_owned())]),
        }
    }

    /// Adds a workflow called from the same repository, at the merge commit.
    fn calling(mut self, name: &str, workflow: &str) -> Self {
        let path = format!(".github/workflows/{name}");
        self.run.referenced_workflows.push(ReferencedWorkflow {
            path: format!("example/demo-repo/{path}@{MERGE}"),
            sha: MERGE.into(),
            git_ref: Some("refs/pull/7/merge".into()),
        });
        self.files
            .insert(format!("{path}@{MERGE}"), workflow.to_owned());
        if let Some(main) = self.files.remove(&format!("{MAIN}@{HEAD}")) {
            self.files.insert(format!("{MAIN}@{MERGE}"), main);
        }
        self
    }

    async fn read(&self) -> GithubCiRun {
        let request = GithubCiRunRequest {
            host: "github.com".into(),
            repo: "example/demo-repo".into(),
            run: "9".into(),
            attempt: None,
        };
        ci_run(&request, self).await.unwrap()
    }
}

/// The marked chain by name, or why there is none.
fn chain(run: &GithubCiRun) -> Result<Vec<&str>, String> {
    let name = |id: &String| {
        let job = run.jobs.iter().find(|job| job.id == *id).unwrap();
        job.name.as_str()
    };
    match &run.chain {
        GithubCiChain::Known { jobs } => Ok(jobs.iter().map(name).collect()),
        GithubCiChain::Unfinished => Err("unfinished".into()),
        GithubCiChain::Unreadable { path, .. } => Err(format!("unreadable {path}")),
        GithubCiChain::Unmatched { reason } => Err(reason.clone()),
    }
}

fn needs<'a>(run: &'a GithubCiRun, name: &str) -> Vec<(&'a str, usize)> {
    let job = run.jobs.iter().find(|job| job.name == name).unwrap();
    let needs = job.needs.as_ref().unwrap().iter();
    needs
        .map(|need| (need.key.as_str(), need.jobs.len()))
        .collect()
}

/// Acceptance Tests run 52210517491 of this repository, as GitHub gives it.
fn acceptance_run() -> FakeRun {
    #[derive(serde::Deserialize)]
    struct Recorded {
        id: u64,
        name: String,
        conclusion: String,
        created_at: String,
        started_at: String,
        completed_at: String,
    }
    let recorded: Vec<Recorded> =
        serde_json::from_str(include_str!("fixtures/run_52210517491/jobs.json")).unwrap();
    let jobs = recorded.into_iter().map(|job| {
        let skipped = job.conclusion == "skipped";
        ActionsJob {
            id: job.id,
            name: job.name,
            url: None,
            status: CheckStatus::Passed,
            outcome: Some(if skipped {
                CheckOutcome::Skipped
            } else {
                CheckOutcome::Success
            }),
            created_at: Some(job.created_at),
            started_at: (!skipped).then_some(job.started_at),
            completed_at: Some(job.completed_at),
        }
    });
    let mut run = FakeRun::new(
        include_str!("fixtures/run_52210517491/acceptance.yml"),
        Vec::new(),
    );
    run.jobs = jobs.collect();
    run.calling(
        "acceptance-images.yml",
        include_str!("fixtures/run_52210517491/acceptance-images.yml"),
    )
    .calling(
        "acceptance-runtime-ready.yml",
        include_str!("fixtures/run_52210517491/acceptance-runtime-ready.yml"),
    )
    .calling(
        "acceptance-shards.yml",
        include_str!("fixtures/run_52210517491/acceptance-shards.yml"),
    )
    .calling(
        "acceptance-build.yml",
        include_str!("fixtures/run_52210517491/acceptance-build.yml"),
    )
}

#[tokio::test]
async fn the_recorded_acceptance_run_has_its_chain() {
    let run = acceptance_run().read().await;
    assert_eq!(
        chain(&run).unwrap(),
        [
            "gui-image / Prepare gui runner",
            "gui-runtime / runtime",
            "gui-shards / Acceptance gui (3/8)",
            "Acceptance Tests",
        ]
    );
    assert_eq!(
        needs(&run, "Acceptance Tests"),
        [
            ("cli-build", 1),
            ("cli-shards", 2),
            ("daemon-build", 1),
            ("daemon-shards", 6),
            ("gui-build", 1),
            ("gui-shards", 8),
        ]
    );
    assert_eq!(
        needs(&run, "cli-shards / Acceptance cli (1/2)"),
        [("cli-runtime", 1)]
    );
    let starts: Vec<_> = run
        .jobs
        .iter()
        .filter_map(|job| job.started_at.as_ref())
        .collect();
    assert!(starts.is_sorted());
    assert_eq!(run.jobs.last().unwrap().part, GithubCiJobPart::Skipped);
}

#[tokio::test]
async fn a_matrix_is_matched_by_its_values_and_by_its_own_name() {
    let run = FakeRun::new(
        "
jobs:
  setup: {}
  unit: {needs: setup, strategy: {matrix: {os: [a, b]}}}
  e2e: {needs: [setup], name: 'E2E ${{ matrix.n }} of 2', strategy: {matrix: {n: [1, 2]}}}
  done: {needs: [unit, e2e]}
",
        vec![
            job("setup", 1, 10),
            job("unit (a, 18)", 12, 20),
            job("unit (b, 18)", 12, 40),
            job("E2E 1 of 2", 12, 30),
            job("E2E 2 of 2", 12, 31),
            job("done", 42, 50),
        ],
    )
    .read()
    .await;
    assert_eq!(chain(&run).unwrap(), ["setup", "unit (b, 18)", "done"]);
    assert_eq!(needs(&run, "done"), [("unit", 2), ("e2e", 2)]);
}

/// Each instance of a call made by a matrix has its own jobs inside.
#[tokio::test]
async fn needs_inside_a_called_workflow_stay_in_their_instance() {
    let run = FakeRun::new(
        "
jobs:
  first: {}
  call: {needs: first, uses: ./.github/workflows/part.yml, strategy: {matrix: {os: [a, b]}}}
",
        vec![
            job("first", 1, 5),
            job("call (a) / build", 7, 30),
            job("call (b) / build", 7, 20),
            job("call (a) / test", 32, 40),
            job("call (b) / test", 32, 60),
        ],
    )
    .calling("part.yml", "jobs: {build: {}, test: {needs: build}}")
    .read()
    .await;
    assert_eq!(
        chain(&run).unwrap(),
        ["first", "call (b) / build", "call (b) / test"]
    );
}

#[tokio::test]
async fn a_workflow_of_another_repository_is_read_at_its_own_commit() {
    let uses = "octo/tools/.github/workflows/lint.yml@v1";
    let mut fake = FakeRun::new(
        &format!("jobs: {{a: {{}}, lint: {{needs: a, uses: {uses}}}}}"),
        vec![job("a", 1, 5), job("lint / check", 7, 9)],
    );
    fake.run.referenced_workflows.push(ReferencedWorkflow {
        path: uses.into(),
        sha: "tag".into(),
        git_ref: Some("refs/tags/v1".into()),
    });
    fake.files.insert(
        "octo/tools/.github/workflows/lint.yml@tag".into(),
        "jobs: {check: {}}".into(),
    );
    assert_eq!(chain(&fake.read().await).unwrap(), ["a", "lint / check"]);
}

/// A skipped job, or a call that was skipped whole, set no time itself.
#[tokio::test]
async fn the_chain_passes_through_skipped_jobs() {
    let run = FakeRun::new(
        "
jobs:
  build: {}
  call: {needs: build, uses: ./.github/workflows/part.yml}
  report: {needs: call}
",
        vec![
            job("build", 1, 20),
            skipped("call", 21),
            job("report", 23, 30),
        ],
    )
    .calling("part.yml", "jobs: {inner: {}}")
    .read()
    .await;
    assert_eq!(chain(&run).unwrap(), ["build", "report"]);
}

#[tokio::test]
async fn a_rerun_leaves_out_the_jobs_it_kept() {
    let mut fake = FakeRun::new(
        "jobs: {build: {}, test: {needs: build}, done: {needs: test}}",
        vec![
            job("build", 1, 20),
            job("test", 110, 130),
            job("done", 132, 140),
        ],
    );
    fake.run.attempt = 2;
    fake.run.started_at = Some(at(100));
    let run = fake.read().await;
    assert_eq!(run.jobs[0].part, GithubCiJobPart::Kept);
    assert_eq!(chain(&run).unwrap(), ["test", "done"]);
    assert_eq!((run.attempt, run.latest_attempt), (2, 2));

    let request = GithubCiRunRequest {
        host: "github.com".into(),
        repo: "example/demo-repo".into(),
        run: "9".into(),
        attempt: Some(1),
    };
    let first = ci_run(&request, &fake).await.unwrap();
    assert_eq!((first.attempt, first.latest_attempt), (1, 2));
}

#[tokio::test]
async fn a_run_still_going_has_needs_but_no_chain() {
    let mut fake = FakeRun::new(
        "jobs: {build: {}, test: {needs: build}, done: {needs: test}}",
        vec![job("build", 1, 20), job("test", 22, 30)],
    );
    fake.run.finished = false;
    fake.jobs[1].completed_at = None;
    let run = fake.read().await;
    assert_eq!(chain(&run).unwrap_err(), "unfinished");
    assert_eq!(needs(&run, "test"), [("build", 1)]);
}

/// Without a sure match the times stay and the reason is given.
#[tokio::test]
async fn no_chain_is_guessed() {
    let two = |a: &str, b: &str| vec![job(a, 1, 10), job(b, 12, 20)];
    let cases = [
        (
            "jobs: {a: {}}",
            two("a", "b"),
            "no job in the workflow file has the name “b”",
        ),
        (
            "jobs: {a: {}, b: {name: a}}",
            two("a", "a"),
            "more than one job in the workflow file could be “a”",
        ),
        (
            "jobs: {a: {}}",
            two("a", "a"),
            "the run has more than one job named “a”",
        ),
        (
            "jobs: {a: {}, b: {needs: c}, c: {}}",
            two("a", "b"),
            "GitHub lists no job for c, which “b” needs",
        ),
        (
            "jobs: {a: {needs: b}, b: {}}",
            vec![job("a", 5, 30), job("b", 1, 20)],
            "“a” started before “b” ended, which the workflow file says it needs",
        ),
        (
            "jobs: {a: {uses: ./.github/workflows/x.yml}}",
            two("a", "b"),
            "GitHub does not list the called workflow ./.github/workflows/x.yml",
        ),
        (
            "jobs: [",
            two("a", "b"),
            ".github/workflows/main.yml is not a workflow file",
        ),
    ];
    for (workflow, jobs, reason) in cases {
        let run = FakeRun::new(workflow, jobs).read().await;
        assert_eq!(chain(&run).unwrap_err(), reason);
        assert!(run
            .jobs
            .iter()
            .all(|job| job.started_at.is_some() && job.needs.is_none()));
    }

    let mut unread = FakeRun::new("", two("a", "b"));
    unread.files.clear();
    let run = unread.read().await;
    assert_eq!(chain(&run).unwrap_err(), format!("unreadable {MAIN}"));
    assert_eq!(run.jobs.len(), 2);

    let mut target = FakeRun::new("jobs: {a: {}, b: {needs: a}}", two("a", "b"));
    target.run.event = "pull_request_target".into();
    assert!(chain(&target.read().await)
        .unwrap_err()
        .contains("base branch"));
}
