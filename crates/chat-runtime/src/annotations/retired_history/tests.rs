use std::collections::BTreeMap;

use hegel::{generators as gs, TestCase};
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use super::*;

const SESSIONS: [&str; 2] = ["chat-1", "chat-2"];

/// An annotation directory beside a repository with two commits.
struct Fixture {
    dir: TempDir,
    store: LocalChatAnnotationStore,
    repo: git2::Repository,
    commits: [git2::Oid; 2],
}

impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let annotations = dir.path().join("annotations");
        fs::create_dir(&annotations).unwrap();
        let repo = git2::Repository::init(dir.path().join("repo")).unwrap();
        let author = git2::Signature::now("Test", "test@example.com").unwrap();
        let commits = ["first", "second"].map(|message| {
            let tree = repo.treebuilder(None).unwrap().write().unwrap();
            let tree = repo.find_tree(tree).unwrap();
            repo.commit(None, &author, &author, message, &tree, &[])
                .unwrap()
        });
        Self {
            store: LocalChatAnnotationStore::new(
                Ok(annotations),
                LocalChatEventSink::inert_for_tests(),
            ),
            dir,
            repo,
            commits,
        }
    }

    fn annotations(&self) -> PathBuf {
        self.dir.path().join("annotations")
    }

    fn log(&self, session: &str) -> PathBuf {
        self.annotations().join(format!("{session}.jsonl"))
    }

    fn write_record(&self, session: &str, name: &str, entry: &Value) {
        let records = self.annotations().join(format!("{session}.records"));
        fs::create_dir_all(&records).unwrap();
        fs::write(
            records.join(format!("{name}.header.json")),
            entry.to_string(),
        )
        .unwrap();
        fs::write(records.join(format!("{name}.body.json")), "{}").unwrap();
    }

    fn add_ref(&self, name: &str, target: git2::Oid) {
        self.repo.reference(name, target, false, "test").unwrap();
    }

    fn refs(&self) -> BTreeMap<String, git2::Oid> {
        self.repo
            .references()
            .unwrap()
            .map(|reference| {
                let reference = reference.unwrap();
                (
                    reference.name().unwrap().to_owned(),
                    reference.target().unwrap(),
                )
            })
            .collect()
    }

    /// The entry with which an association kept `base_head` alive.
    fn retention(&self, session: &str, epoch: &str, base_head: git2::Oid) -> Value {
        json!({
            "session_id": session,
            "tool_id": "",
            "subject": { "kind": "association", "id": epoch },
            "kind": "worktree_retention",
            "payload": {
                "epoch": epoch,
                "repository": self.repo.path(),
                "base_head": base_head.to_string(),
            },
            "recorded_at": "2026-12-23T00:00:00Z",
        })
    }
}

fn history_ref(epoch: &str) -> String {
    format!("refs/vertebrae/chat-history/{epoch}")
}

fn annotation(session: &str, tool: &str, kind: &str) -> Value {
    json!({
        "session_id": session,
        "tool_id": tool,
        "kind": kind,
        "payload": { "worktree_history": tool },
        "recorded_at": "2026-12-23T00:00:00Z",
    })
}

/// Draw a log line and say whether retiring keeps it.
fn draw_line(tc: &TestCase, session: &str, index: usize) -> (String, bool) {
    let tool = format!("tool-{index}");
    match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => (
            annotation(session, &tool, "worktree_delta").to_string(),
            true,
        ),
        1 => (annotation(session, &tool, "later_kind").to_string(), true),
        2 => ("{\"kind\":\"worktree_history\",".to_owned(), true),
        3 => (String::new(), true),
        _ => {
            let kind = tc.draw(gs::sampled_from(RETIRED_KINDS.to_vec()));
            (annotation(session, &tool, kind).to_string(), false)
        }
    }
}

/// Retiring removes the retired entries, the keyed records and the refs that
/// still point where their entry says. Every other byte and ref survives.
#[hegel::test(test_cases = 60)]
fn only_the_retired_history_is_removed(tc: TestCase) {
    let fixture = Fixture::new();
    let [base, other] = fixture.commits;
    fixture.add_ref("refs/heads/main", base);
    fixture.add_ref("refs/tags/v1", other);
    fixture.add_ref(&history_ref("not-an-epoch"), base);
    fixture.add_ref(&history_ref(&uuid::Uuid::new_v4().to_string()), base);
    let mut expected_refs = fixture.refs();

    let mut expected_logs = BTreeMap::new();
    for session in SESSIONS {
        let lines = tc.draw(gs::integers::<usize>().max_value(8));
        let mut lines: Vec<_> = (0..lines)
            .map(|index| draw_line(&tc, session, index))
            .collect();

        for index in 0..tc.draw(gs::integers::<usize>().max_value(3)) {
            let epoch = uuid::Uuid::new_v4().to_string();
            let moved = tc.draw(gs::booleans());
            let target = if moved { other } else { base };
            fixture.add_ref(&history_ref(&epoch), target);
            if moved {
                expected_refs.insert(history_ref(&epoch), target);
            }

            let entry = fixture.retention(session, &epoch, base);
            if tc.draw(gs::booleans()) {
                fixture.write_record(session, &index.to_string(), &entry);
            } else {
                lines.push((entry.to_string(), false));
            }
        }
        lines.push((
            fixture.retention(session, "not-an-epoch", base).to_string(),
            false,
        ));

        // A crash can leave the last line without its newline.
        let end = if tc.draw(gs::booleans()) { "\n" } else { "" };
        lines.push((
            annotation(session, "last", "worktree_delta").to_string(),
            true,
        ));
        let text = |lines: Vec<&str>| lines.join("\n") + end;
        let all = lines.iter().map(|(line, _)| line.as_str()).collect();
        let kept = lines
            .iter()
            .filter(|(_, kept)| *kept)
            .map(|(line, _)| line.as_str())
            .collect();
        fs::write(fixture.log(session), text(all)).unwrap();
        expected_logs.insert(session, text(kept));
    }
    fs::write(fixture.annotations().join("notes.txt"), "keep").unwrap();
    let before = SESSIONS.map(|session| fixture.store.load(session).unwrap());

    // Repeating it changes nothing.
    for _ in 0..2 {
        fixture.store.retire_turn_history().unwrap();

        assert_eq!(fixture.refs(), expected_refs);
        for session in SESSIONS {
            assert_eq!(
                fs::read_to_string(fixture.log(session)).unwrap(),
                expected_logs[session]
            );
        }
        let mut files: Vec<_> = fs::read_dir(fixture.annotations())
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(
            files,
            ["chat-1.jsonl", "chat-2.jsonl", "notes.txt", LOGS_DONE]
        );
        assert_eq!(
            SESSIONS.map(|session| fixture.store.load(session).unwrap()),
            before
        );
    }
}

#[test]
fn a_ref_in_an_absent_repository_is_released_once_the_repository_returns() {
    for in_log in [true, false] {
        let fixture = Fixture::new();
        let [base, _] = fixture.commits;
        let epoch = uuid::Uuid::new_v4().to_string();
        fixture.add_ref(&history_ref(&epoch), base);
        let entry = fixture.retention("chat-1", &epoch, base);
        if in_log {
            fs::write(fixture.log("chat-1"), format!("{entry}\n")).unwrap();
        } else {
            fixture.write_record("chat-1", "retention", &entry);
        }
        let repository = fixture.dir.path().join("repo");
        let away = fixture.dir.path().join("away");

        fs::rename(&repository, &away).unwrap();
        fixture.store.retire_turn_history().unwrap();
        assert!(fixture.store.load("chat-1").unwrap().is_empty());

        fs::rename(&away, &repository).unwrap();
        fixture.store.retire_turn_history().unwrap();
        assert!(fixture.refs().is_empty());
        assert!(!fixture.annotations().join("chat-1.records").exists());
    }
}

#[test]
fn deleting_or_sweeping_a_session_releases_its_refs_first() {
    for sweep in [true, false] {
        let fixture = Fixture::new();
        let [base, _] = fixture.commits;
        let epochs = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
        for epoch in &epochs {
            fixture.add_ref(&history_ref(epoch), base);
        }
        let logged = fixture.retention("chat-1", &epochs[0], base);
        fs::write(fixture.log("chat-1"), format!("{logged}\n")).unwrap();
        let recorded = fixture.retention("chat-1", &epochs[1], base);
        fixture.write_record("chat-1", "retention", &recorded);

        if sweep {
            fixture
                .store
                .sweep_orphans(&HashSet::new(), &HashSet::new())
                .unwrap();
        } else {
            fixture.store.delete("chat-1").unwrap();
        }

        assert!(fixture.refs().is_empty());
        assert!(!fixture.log("chat-1").exists());
        assert!(!fixture.annotations().join("chat-1.records").exists());
    }
}
