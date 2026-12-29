//! Latency of history reads at the scale of a sampled account. Run with
//! `forge test --release -p vertebrae-chat-runtime --lib history::bench -- --ignored --nocapture`.

use super::super::*;
use super::{reference, HistoryQuery};
use crate::store::{chat_visibility::read_stats, LocalChatStore, LOCAL_CHAT_DB_FILENAME};
use std::time::{Duration, Instant};

const PROJECT: &str = "project";
const WORK: &str = "/work";

#[derive(Clone, Copy, Debug)]
struct Scale {
    visible: usize,
    excluded: usize,
    unrelated: usize,
}

const SAMPLED: Scale = Scale {
    visible: 408,
    excluded: 989,
    unrelated: 300,
};

fn chat_payload(id: &str) -> Value {
    let mut payload = super::super::tests::payload(1);
    payload["metadata"]["label"] = json!(format!("Conversation {id}"));
    payload["metadata"]["title"] =
        json!(format!("Investigate and fix the reported problem in {id}"));
    payload["task_id"] = json!(Uuid::new_v4());
    // Brings a record to the 3.2 KB average of the sampled 5.4 MB catalog.
    payload["classifications"] = (0..9)
        .map(|n| {
            json!({
                "tool_id": format!("toolu_{n:024}"),
                "input_hash": "a".repeat(64),
                "classifier_fingerprint": "b".repeat(64),
                "labels": ["search", "read"],
            })
        })
        .collect();
    payload
}

fn seed(scale: Scale) -> (Catalog, BTreeMap<EntityKey, Entry>) {
    let mut catalog = Catalog::default();
    let mut snapshot = BTreeMap::new();
    for (project, prefix, count) in [
        (PROJECT, "active", scale.visible),
        (PROJECT, "done", scale.excluded),
        ("other", "other", scale.unrelated),
    ] {
        for n in 0..count {
            let id = format!("{:04}-{prefix}", n * 7919 % 10_000);
            let entry = Entry {
                id: EntityKey::chat(&id),
                revision: 3,
                payload: chat_payload(&id),
            };
            let _ = merge(&mut catalog, project, entry.clone());
            catalog.sidecars.insert(key(project, &id), Sidecar {
                project_path: Some(WORK.into()),
                discussion: None,
                association: Some(json!({
                    "worktreePath": format!("{WORK}-{id}"), "branch": id, "lastProcessedAt": null,
                    "processedAtCount": 0, "awaitingWorktree": null, "recentWorktrees": [format!("{WORK}-{id}")],
                })),
                gate: None,
                steering_turn_ids: None,
            });
            catalog
                .annotations
                .insert(key(project, &id), AnnotationInventory::default());
            catalog.migration.verified.insert(key(project, &id));
            if prefix == "active" {
                snapshot.insert(entry.id.clone(), entry);
            }
        }
    }
    catalog.migration.version = migration::VERSION;
    (catalog, snapshot)
}

struct Fixture {
    dir: tempfile::TempDir,
    snapshot: BTreeMap<EntityKey, Entry>,
}

impl Fixture {
    fn new(scale: Scale) -> Self {
        let (catalog, snapshot) = seed(scale);
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
            snapshot,
        };
        fixture.run(&fixture.open(), |path| save(path, &catalog).unwrap());
        fixture
    }

    fn database(&self) -> PathBuf {
        self.dir.path().join(LOCAL_CHAT_DB_FILENAME)
    }

    fn open(&self) -> LocalChatStore {
        LocalChatStore::open(self.database()).unwrap()
    }

    fn run<T>(&self, store: &LocalChatStore, work: impl FnOnce(&Path) -> T) -> T {
        let path = self.dir.path().join(TEST_DOCUMENT);
        let work = with_catalog_store(Some(store.clone()), async { work(&path) });
        futures::executor::block_on(work)
    }

    /// As in a database that was just upgraded.
    fn drop_view(&self, store: &LocalChatStore) {
        store
            .with_conn(|conn| {
                Ok(conn
                    .execute_batch("DELETE FROM catalog_chats; DELETE FROM catalog_chat_views;")?)
            })
            .unwrap();
    }

    /// What a history read did before the view, without its network request.
    fn full_scan(&self, store: &LocalChatStore) -> LocalChatProjectHistory {
        self.run(store, |path| {
            let catalog = load(path).unwrap();
            // Delivering an empty outbox encoded the catalog twice.
            assert_eq!(
                storage::encode(&catalog).unwrap(),
                storage::encode(&catalog).unwrap()
            );
            let known = reference::known_ids(&catalog, PROJECT);
            let mut catalog = load(path).unwrap();
            let scan = reference::read(&mut catalog, PROJECT, WORK, known, &self.snapshot);
            assert_eq!(
                scan.rows_hydrated,
                scan.history.sessions.len() + scan.history.excluded_ids.len()
            );
            scan.history
        })
    }

    fn view_read(&self, store: &LocalChatStore) -> LocalChatProjectHistory {
        self.run(store, |path| {
            let view = ChatView::open(path).unwrap();
            assert!(!view.has_deliverable_changes(PROJECT).unwrap());
            let query = HistoryQuery::begin(&view, PROJECT, WORK, false).unwrap();
            query
                .merge(&ChatView::open(path).unwrap(), self.snapshot.clone())
                .unwrap()
        })
    }

    fn view_exclusions(&self, store: &LocalChatStore) -> Vec<String> {
        self.run(store, |path| {
            ChatView::open(path).unwrap().exclusions(PROJECT).unwrap()
        })
    }
}

/// Warm reads cost what they show: they decode no account document, and other
/// projects' chats and hidden ones add nothing to what they decode or hydrate.
#[test]
fn warm_reads_do_not_grow_with_unrelated_or_excluded_chats() {
    let base = Scale {
        visible: 12,
        excluded: 10,
        unrelated: 10,
    };
    let mut costs = vec![];
    for scale in [
        base,
        Scale {
            unrelated: 200,
            ..base
        },
        Scale {
            excluded: 200,
            ..base
        },
    ] {
        let fixture = Fixture::new(scale);
        let store = fixture.open();
        fixture.view_read(&store);
        read_stats::take();

        let history = fixture.view_read(&store);
        let cost = read_stats::take();
        assert_eq!(history.sessions.len(), scale.visible);
        assert_eq!(cost.document_bytes, 0);
        assert_eq!(cost.rows_hydrated, scale.visible);
        costs.push(cost);

        assert_eq!(fixture.view_exclusions(&store), history.excluded_ids);
        assert_eq!(history.excluded_ids.len(), scale.excluded);
        assert_eq!(read_stats::take(), Default::default());
    }
    assert!(costs.iter().all(|cost| *cost == costs[0]), "{costs:?}");
}

/// Completing or reopening a ticket moves its chat without loading or saving
/// the account document.
#[test]
fn completion_and_reopening_leave_the_document_alone() {
    let mut fixture = Fixture::new(Scale {
        visible: 4,
        excluded: 3,
        unrelated: 2,
    });
    let store = fixture.open();
    fixture.view_read(&store);
    let everything = fixture.snapshot.clone();
    let (completed, _) = fixture.snapshot.pop_first().unwrap();
    read_stats::take();

    let done = fixture.view_read(&store);
    assert_eq!(done.sessions.len(), 3);
    assert!(done.excluded_ids.contains(&completed.to_string()));
    assert_eq!(fixture.view_exclusions(&store), done.excluded_ids);

    fixture.snapshot = everything;
    let reopened = fixture.view_read(&store);
    assert_eq!(reopened.sessions.len(), 4);
    assert_eq!(
        fixture.view_exclusions(&fixture.open()),
        reopened.excluded_ids
    );
    assert_eq!(read_stats::take().document_bytes, 0);
}

fn quantiles(samples: &mut [Duration]) -> String {
    samples.sort();
    let at = |q: usize| samples[(samples.len() * q).div_ceil(100) - 1].as_secs_f64() * 1e3;
    format!("{:8.2} | {:8.2}", at(50), at(95))
}

/// Time `work` on a database connection that `prepare` readies unmeasured.
fn measure<T>(
    label: &str,
    prepare: impl Fn() -> LocalChatStore,
    work: impl Fn(&LocalChatStore) -> T,
) {
    let mut samples = vec![];
    let mut stats = Default::default();
    for _ in 0..20 {
        let store = prepare();
        read_stats::take();
        let start = Instant::now();
        let result = work(&store);
        samples.push(start.elapsed());
        drop(result);
        stats = read_stats::take();
    }
    println!(
        "| {label:42} | {} | {:9} | {:9} | {:5} |",
        quantiles(&mut samples),
        stats.document_bytes,
        stats.chat_bytes,
        stats.rows_hydrated
    );
}

#[test]
#[ignore = "benchmark"]
fn report_history_read_latency() {
    for (name, scale) in [
        ("sampled", SAMPLED),
        (
            "4x unrelated",
            Scale {
                unrelated: 4 * SAMPLED.unrelated,
                ..SAMPLED
            },
        ),
        (
            "4x excluded",
            Scale {
                excluded: 4 * SAMPLED.excluded,
                ..SAMPLED
            },
        ),
    ] {
        let fixture = Fixture::new(scale);
        let warm = fixture.open();
        let bytes = fixture.run(&warm, |path| transport_read(path).unwrap().unwrap().len());
        println!("\n{name}: {scale:?}, document {bytes} bytes");
        println!("| read | median ms | p95 ms | document bytes | chat bytes | rows hydrated |");
        let open = || fixture.open();
        let reuse = || warm.clone();
        let upgraded = || {
            let store = fixture.open();
            fixture.drop_view(&store);
            store
        };
        let old_exclusions = |store: &LocalChatStore| {
            fixture.run(store, |path| {
                load(path).unwrap().history_exclusions.remove(PROJECT)
            })
        };
        measure("history, before, new connection", open, |s| {
            fixture.full_scan(s)
        });
        measure("history, before, open connection", reuse, |s| {
            fixture.full_scan(s)
        });
        measure("history, after, view not built", upgraded, |s| {
            fixture.view_read(s)
        });
        measure("history, after, new connection", open, |s| {
            fixture.view_read(s)
        });
        measure("history, after, open connection", reuse, |s| {
            fixture.view_read(s)
        });
        measure("exclusions, before, new connection", open, old_exclusions);
        measure("exclusions, before, open connection", reuse, old_exclusions);
        measure("exclusions, after, new connection", open, |s| {
            fixture.view_exclusions(s)
        });
        measure("exclusions, after, open connection", reuse, |s| {
            fixture.view_exclusions(s)
        });

        let catalog = fixture.run(&warm, |path| load(path).unwrap());
        measure("cached index, before", reuse, |s| {
            fixture.run(s, |path| {
                reference::hydrate(&load(path).unwrap(), PROJECT, WORK, &mut vec![])
            })
        });
        measure("cached index, after", reuse, |s| {
            fixture.run(s, |path| {
                let chats = ChatView::open(path)
                    .unwrap()
                    .project_chats(PROJECT)
                    .unwrap();
                hydrate_snapshot(&chats, PROJECT, WORK, &mut vec![]);
            })
        });
        measure("save document", reuse, |s| {
            fixture.run(s, |path| save(path, &catalog).unwrap())
        });
    }
}
