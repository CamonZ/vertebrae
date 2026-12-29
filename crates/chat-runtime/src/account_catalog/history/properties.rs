//! Compares history reads with a full scan of the account document, and with a
//! model of what Sacrum holds, under generated sequences of changes.

use super::super::{delivery::Outcome, *};
use super::{reference, HistoryQuery};
use crate::store::{LocalChatStore, LOCAL_CHAT_DB_FILENAME};
use hegel::{generators as gs, HealthCheck, TestCase};

const PROJECTS: [&str; 2] = ["p0", "p1"];

struct RemoteChat {
    project: &'static str,
    revision: u64,
    payload: Value,
}

/// Sacrum's catalog. It alone knows which tickets are completed.
#[derive(Default)]
struct Sacrum {
    chats: BTreeMap<String, RemoteChat>,
    completed: BTreeSet<String>,
}

impl Sacrum {
    fn entry(&self, id: &str) -> (&'static str, Entry) {
        let chat = &self.chats[id];
        let entry = Entry {
            id: EntityKey::chat(id),
            revision: chat.revision,
            payload: chat.payload.clone(),
        };
        (chat.project, entry)
    }

    fn is_open(&self, payload: &Value) -> bool {
        payload["task_id"]
            .as_str()
            .is_none_or(|task| !self.completed.contains(task))
    }

    fn answer(&self, project: &str, include_completed: bool) -> BTreeMap<EntityKey, Entry> {
        self.chats
            .iter()
            .filter(|(_, chat)| {
                chat.project == project && (include_completed || self.is_open(&chat.payload))
            })
            .map(|(id, _)| (EntityKey::chat(id), self.entry(id).1))
            .collect()
    }

    fn shown(&self, project: &str, include_completed: bool) -> Vec<&str> {
        let lists = |id: &str| {
            self.chats.get(id).is_some_and(|chat| {
                chat.project == project
                    && chat.payload["deleted"] != true
                    && (include_completed || self.is_open(&chat.payload))
            })
        };
        self.chats
            .iter()
            .filter(|(id, chat)| {
                lists(id)
                    && (!delivery::is_discussion(&chat.payload)
                        || chat.payload["parent_chat_id"].as_str().is_some_and(lists))
            })
            .map(|(id, _)| id.as_str())
            .collect()
    }
}

/// The document without mutation IDs, which are random.
fn comparable(catalog: &Catalog) -> Value {
    let mut document = json!(catalog);
    let projects = document["projects"].as_object_mut().unwrap();
    for records in projects.values_mut() {
        for record in records.as_object_mut().unwrap().values_mut() {
            record.as_object_mut().unwrap().remove("mutation_id");
        }
    }
    document
}

struct World {
    dir: tempfile::TempDir,
    store: LocalChatStore,
    sacrum: Sacrum,
    /// Realtime changes on their way, with the revision they were sent at.
    events: Vec<(&'static str, Entry)>,
    /// What each project's last active read hid, in the order it was reported.
    exclusions: BTreeMap<&'static str, Vec<String>>,
    created: usize,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalChatStore::open(dir.path().join(LOCAL_CHAT_DB_FILENAME)).unwrap();
        Self {
            dir,
            store,
            sacrum: Sacrum::default(),
            events: vec![],
            exclusions: BTreeMap::new(),
            created: 0,
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join(TEST_DOCUMENT)
    }

    fn run<T>(&self, work: impl FnOnce(&Path) -> T) -> T {
        let path = self.path();
        let store = Some(self.store.clone());
        futures::executor::block_on(with_catalog_store(store, async { work(&path) }))
    }

    /// The saved document, read without the view under test.
    fn document(&self) -> Catalog {
        self.run(|path| load(path).unwrap())
    }

    fn change(&self, edit: impl FnOnce(&mut Catalog) -> Mutation) {
        self.run(|path| {
            let mut store = DurableCatalog::load(path.into()).unwrap();
            let _ = store.apply(edit);
            store.commit(SaveTrigger::LocalEdit).unwrap();
        });
    }

    fn payload(&mut self, tc: &TestCase, project: &str) -> Value {
        self.created += 1;
        let mut payload = super::super::tests::payload((self.created % 200) as u8);
        let task = tc.draw(gs::integers::<u8>().max_value(3));
        if task > 0 {
            payload["task_id"] = json!(format!("t{task}"));
        }
        let parents: Vec<_> = self
            .document()
            .records(project)
            .filter(|(_, record)| !delivery::is_discussion(record.visible()))
            .map(|(id, _)| id.to_string())
            .collect();
        if !parents.is_empty() && tc.draw(gs::integers::<u8>().max_value(3)) == 3 {
            let parent = tc.draw(gs::integers::<usize>().max_value(parents.len() - 1));
            payload["metadata"]["kind"] = json!("discussion");
            payload["parent_chat_id"] = json!(parents[parent]);
            payload["review_thread_id"] = json!(Uuid::new_v4());
        }
        payload
    }

    fn pick(tc: &TestCase, ids: Vec<String>) -> Option<String> {
        let last = ids.len().checked_sub(1)?;
        Some(ids[tc.draw(gs::integers::<usize>().max_value(last))].clone())
    }

    fn pick_remote(&self, tc: &TestCase) -> Option<String> {
        let live = self
            .sacrum
            .chats
            .iter()
            .filter(|(_, c)| c.payload["deleted"] != true);
        Self::pick(tc, live.map(|(id, _)| id.clone()).collect())
    }

    fn announce(&mut self, id: &str) {
        self.events.push(self.sacrum.entry(id));
    }

    fn remote_change(&mut self, tc: &TestCase) {
        let kind = tc.draw(gs::integers::<u8>().max_value(4));
        let existing = if kind == 0 {
            None
        } else {
            self.pick_remote(tc)
        };
        let Some(id) = existing else {
            let project = Self::project(tc);
            let payload = self.payload(tc, project);
            let id = format!("r{}", self.created);
            let chat = RemoteChat {
                project,
                revision: 1,
                payload,
            };
            self.sacrum.chats.insert(id.clone(), chat);
            return self.announce(&id);
        };
        let edited = tc.draw(gs::integers::<u8>().max_value(9));
        let chat = self.sacrum.chats.get_mut(&id).unwrap();
        chat.revision += 1;
        match kind {
            1 => chat.payload["metadata"]["label"] = json!(format!("remote {edited}")),
            2 => chat.payload["task_id"] = json!(format!("t{}", edited % 3 + 1)),
            3 => chat.payload["deleted"] = json!(true),
            _ => chat.project = if chat.project == "p0" { "p1" } else { "p0" },
        }
        self.announce(&id);
    }

    /// Deliver any waiting change, so later ones overtake it. Some are lost and
    /// some arrive twice.
    fn realtime(&mut self, tc: &TestCase) {
        if self.events.is_empty() {
            return;
        }
        let at = tc.draw(gs::integers::<usize>().max_value(self.events.len() - 1));
        let fate = tc.draw(gs::integers::<u8>().max_value(4));
        let (project, entry) = if fate == 3 {
            self.events[at].clone()
        } else {
            self.events.remove(at)
        };
        if fate != 4 {
            self.run(|path| {
                let mut store = DurableCatalog::load(path.into()).unwrap();
                let _ = apply_entry(&mut store, project, entry);
            });
        }
    }

    fn local_edit(&mut self, tc: &TestCase) {
        let project = Self::project(tc);
        let kind = tc.draw(gs::integers::<u8>().max_value(2));
        let ids = self
            .document()
            .records(project)
            .map(|(id, _)| id.to_string())
            .collect();
        let existing = if kind == 0 { None } else { Self::pick(tc, ids) };
        let (id, payload) = match existing {
            None => {
                let payload = self.payload(tc, project);
                (format!("l{}", self.created), payload)
            }
            Some(id) => {
                let mut payload = self
                    .document()
                    .chat(project, &id)
                    .unwrap()
                    .visible()
                    .clone();
                if kind == 1 {
                    self.created += 1;
                    payload["metadata"]["label"] = json!(format!("local {}", self.created));
                } else {
                    payload["deleted"] = json!(true);
                }
                (id, payload)
            }
        };
        let sidecar = Sidecar {
            project_path: Some(format!("/{project}")),
            discussion: None,
            association: Some(json!({"worktreePath": format!("/work/{id}"), "branch": id})),
            gate: None,
            steering_turn_ids: None,
        };
        self.change(|catalog| {
            let changed = enqueue(catalog, project, &id, payload);
            if changed.is_changed() {
                catalog.sidecars.insert(key(project, &id), sidecar);
            }
            changed
        });
    }

    fn reconnect(&mut self) {
        for project in PROJECTS {
            let mut catalog = self.document();
            for id in delivery::pending_order(&catalog, project) {
                for _ in 0..delivery::DELIVERY_ATTEMPTS {
                    let Some(record) = catalog.record(project, &id).filter(|r| r.is_pending())
                    else {
                        break;
                    };
                    let desired = record.desired().unwrap().clone();
                    let expected = record.remote.revision;
                    self.put(&mut catalog, project, &id, expected, desired);
                }
            }
            self.run(|path| save(path, &catalog).unwrap());
        }
    }

    fn put(
        &mut self,
        catalog: &mut Catalog,
        project: &'static str,
        id: &EntityKey,
        expected: u64,
        desired: Value,
    ) {
        let name = id.to_string();
        let current = self.sacrum.chats.get(&name).map_or(0, |chat| chat.revision);
        let accepted = current == expected
            && self
                .sacrum
                .chats
                .get(&name)
                .is_none_or(|c| c.project == project);
        if accepted {
            let chat = RemoteChat {
                project,
                revision: current + 1,
                payload: desired,
            };
            self.sacrum.chats.insert(name.clone(), chat);
            self.announce(&name);
        }
        let (owner, entry) = self.sacrum.entry(&name);
        if owner != project {
            let _ = merge(catalog, owner, entry);
        } else {
            let outcome = if accepted {
                Outcome::Accepted(entry)
            } else {
                Outcome::Conflict(Some(entry))
            };
            let _ = delivery::apply_outcome(catalog, project, id, outcome);
        }
    }

    /// A writer that does not maintain the view, such as an older daemon.
    fn foreign_write(&mut self, tc: &TestCase) {
        let Some(id) = self.pick_remote(tc) else {
            return;
        };
        let (project, entry) = self.sacrum.entry(&id);
        let mut catalog = self.document();
        let _ = merge(&mut catalog, project, entry);
        let raw = String::from_utf8(storage::encode(&catalog).unwrap()).unwrap();
        let scope = document_key(&self.path()).unwrap();
        rusqlite::Connection::open(self.store.path())
            .unwrap()
            .execute(
                "UPDATE catalog_sidecars SET value_json=?1
                 WHERE kind='catalog_document' AND sidecar_key=?2",
                [raw, scope],
            )
            .unwrap();
    }

    fn restart(&mut self) {
        self.store = LocalChatStore::open(self.store.path()).unwrap();
    }

    fn toggle_ticket(&mut self, tc: &TestCase) {
        let task = format!(
            "t{}",
            tc.draw(gs::integers::<u8>().min_value(1).max_value(3))
        );
        if !self.sacrum.completed.remove(&task) {
            self.sacrum.completed.insert(task);
        }
    }

    fn project(tc: &TestCase) -> &'static str {
        PROJECTS[usize::from(tc.draw(gs::booleans()))]
    }

    fn read(
        &mut self,
        project: &'static str,
        include_completed: bool,
        meanwhile: impl FnOnce(&mut Self),
    ) -> LocalChatProjectHistory {
        let work = format!("/{project}");
        let known = reference::known_ids(&self.document(), project);
        let query = self.run(|path| {
            let view = ChatView::open(path).unwrap();
            HistoryQuery::begin(&view, project, &work, include_completed).unwrap()
        });
        let answer = self.sacrum.answer(project, include_completed);
        meanwhile(self);

        let mut expected_document = self.document();
        let expected =
            reference::read(&mut expected_document, project, &work, known, &answer).history;
        let actual = self.run(|path| query.merge(&ChatView::open(path).unwrap(), answer).unwrap());

        assert_eq!(json!(actual.sessions), json!(expected.sessions));
        assert_eq!(actual.excluded_ids, expected.excluded_ids);
        assert_eq!(comparable(&self.document()), comparable(&expected_document));
        let ids: Vec<_> = actual.sessions.iter().map(|chat| &chat.id).collect();
        assert!(ids.is_sorted() && ids.iter().collect::<BTreeSet<_>>().len() == ids.len());
        for chat in &actual.sessions {
            assert_eq!(chat.project_path.as_deref(), Some(work.as_str()));
            if let Some(discussion) = &chat.discussion_binding {
                assert!(ids.contains(&&discussion.parent_chat_id));
            }
        }
        if !include_completed {
            self.exclusions.insert(project, actual.excluded_ids.clone());
        }
        actual
    }

    fn check_saved_view(&mut self) {
        let document = self.document();
        for project in PROJECTS {
            let expected = self.exclusions.entry(project).or_default();
            // Hiding a chat says nothing about it once it leaves the project.
            expected.retain(|id| document.chat(project, id).is_some());
            let expected = expected.clone();
            self.run(|path| {
                let view = ChatView::open(path).unwrap();
                assert_eq!(view.exclusions(project).unwrap(), expected);

                let mut cached = Vec::new();
                let chats = view.project_chats(project).unwrap();
                hydrate_snapshot(&chats, project, "/work", &mut cached);
                let mut scanned = Vec::new();
                reference::hydrate(&document, project, "/work", &mut scanned);
                assert_eq!(json!(cached), json!(scanned));
            });
        }
    }

    fn settle(&mut self) {
        for (project, entry) in std::mem::take(&mut self.events) {
            self.change(|catalog| merge(catalog, project, entry));
        }
        while PROJECTS.iter().any(|project| {
            self.document()
                .records(project)
                .any(|(_, r)| r.is_pending())
        }) {
            self.reconnect();
        }
        for include_completed in [false, true] {
            // The first round may still move chats between the projects.
            for project in PROJECTS.repeat(2) {
                self.read(project, include_completed, |_| {});
            }
            for project in PROJECTS {
                let history = self.read(project, include_completed, |_| {});
                let shown: Vec<_> = history
                    .sessions
                    .iter()
                    .map(|chat| chat.id.as_str())
                    .collect();
                assert_eq!(shown, self.sacrum.shown(project, include_completed));
            }
        }
    }
}

#[hegel::test(test_cases = 150, suppress_health_check = [HealthCheck::TooSlow])]
fn history_matches_a_full_scan_and_sacrum(tc: TestCase) {
    let mut world = World::new();
    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(30)) {
        match tc.draw(gs::integers::<u8>().max_value(15)) {
            0..=3 => world.remote_change(&tc),
            4..=5 => world.realtime(&tc),
            6..=7 => world.local_edit(&tc),
            8..=9 => world.toggle_ticket(&tc),
            10 => world.reconnect(),
            11 => world.foreign_write(&tc),
            12 => world.restart(),
            _ => {
                let project = World::project(&tc);
                let include_completed = tc.draw(gs::booleans());
                let race = tc.draw(gs::integers::<u8>().max_value(3));
                world.read(project, include_completed, |world| match race {
                    0 => {}
                    1 => world.realtime(&tc),
                    2 => world.local_edit(&tc),
                    _ => world.foreign_write(&tc),
                });
            }
        }
        world.check_saved_view();
    }
    world.settle();
}

/// Sessions as the index and other projects left them, in any order and with
/// duplicates, are replaced exactly as by one scan per record.
#[hegel::test]
fn indexed_hydration_matches_repeated_scans(tc: TestCase) {
    let mut catalog = Catalog::default();
    for n in 0..tc.draw(gs::integers::<u8>().max_value(6)) {
        let mut payload = super::super::tests::payload(n);
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => payload["deleted"] = json!(true),
            1 => payload["metadata"] = json!("unreadable"),
            _ => {}
        }
        let _ = enqueue(&mut catalog, "p0", &n.to_string(), payload);
    }
    let mut source = Catalog::default();
    let mut sessions = Vec::new();
    for _ in 0..tc.draw(gs::integers::<u8>().max_value(8)) {
        let id = tc.draw(gs::integers::<u8>().max_value(8));
        source.projects.clear();
        let _ = enqueue(
            &mut source,
            "p1",
            &id.to_string(),
            super::super::tests::payload(id),
        );
        let mut session = Vec::new();
        reference::hydrate(&source, "p1", "/p1", &mut session);
        sessions.append(&mut session);
    }
    let mut expected = sessions.clone();
    reference::hydrate(&catalog, "p0", "/p0", &mut expected);
    hydrate_snapshot(&catalog, "p0", "/p0", &mut sessions);
    assert_eq!(json!(sessions), json!(expected));
}
