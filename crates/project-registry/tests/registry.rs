//! Whatever happens around the move from `config.toml` to the database, a
//! confirmed project stays registered. See `verification/project-registry`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Barrier;
use std::time::Duration;

use hegel::{HealthCheck, TestCase, generators as gs};
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::TempDir;
use vertebrae_project_registry::{DISCOVERY_SCHEMA, ProjectRegistry, SCHEMA};
use vertebrae_sacrum_client::client::connection_identity;
use vertebrae_sacrum_client::config::{ConfigWriteGuard, load_config_file_at};
use vertebrae_sacrum_client::{ProjectSection, Projects};

const URL: &str = "http://sacrum.test";
const BOOTSTRAP: &str = "# mine\n[sacrum]\nurl = \"http://sacrum.test\"\ntoken = \"t0\"\n\n\
     [providers.local]\nharness = \"claude\"\nmodels = [\"m\"]\n";

/// Long enough for another thread to be waiting for a lock. The outcome is the
/// same if it is not.
const LOCK_HELD: Duration = Duration::from_millis(50);

/// The user's `config.toml`, shared by several installations.
struct Machine {
    dir: TempDir,
}

impl Machine {
    fn with_projects(projects: &Projects) -> Self {
        let machine = Self {
            dir: TempDir::new().unwrap(),
        };
        std::fs::write(machine.config(), BOOTSTRAP).unwrap();
        machine.edit_config(|config| config.legacy_projects = projects.clone());
        machine
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    fn edit_config(&self, edit: impl FnOnce(&mut vertebrae_sacrum_client::VertebraeConfigFile)) {
        let file = ConfigWriteGuard::lock(&self.config()).unwrap();
        let mut config = file.read().unwrap();
        edit(&mut config);
        file.save(&config).unwrap();
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(self.config()).unwrap()
    }

    fn file_projects(&self) -> Projects {
        load_config_file_at(&self.config()).unwrap().legacy_projects
    }

    fn installation(&self, name: &str) -> Installation {
        let data_dir = self.dir.path().join(name);
        std::fs::create_dir_all(&data_dir).unwrap();
        Installation {
            registry: ProjectRegistry::in_data_dir(&data_dir).with_config(&self.config()),
            database: data_dir.join("local-chat.db"),
        }
    }
}

struct Installation {
    registry: ProjectRegistry,
    database: PathBuf,
}

impl Installation {
    /// What the daemon's migrations do, which run once.
    fn create_tables(&self) {
        if self.has_tables() {
            return;
        }
        let database = Connection::open(&self.database).unwrap();
        database.busy_timeout(Duration::from_secs(5)).unwrap();
        database
            .execute_batch(&format!(
                "PRAGMA journal_mode = WAL; BEGIN IMMEDIATE; {SCHEMA} {DISCOVERY_SCHEMA} COMMIT;"
            ))
            .unwrap();
    }

    fn has_tables(&self) -> bool {
        self.database.exists()
    }

    fn is_marked(&self) -> bool {
        self.has_tables()
            && Connection::open(&self.database)
                .unwrap()
                .prepare("SELECT 1 FROM project_checkouts_import")
                .unwrap()
                .exists([])
                .unwrap()
    }

    /// The registered projects, each with its connection.
    fn rows(&self) -> BTreeMap<String, (ProjectSection, String)> {
        if !self.has_tables() {
            return BTreeMap::new();
        }
        Connection::open(&self.database)
            .unwrap()
            .prepare("SELECT slug, project_id, path, connection_id FROM project_checkouts")
            .unwrap()
            .query_map([], |row| {
                let project = ProjectSection {
                    id: row.get(1)?,
                    path: row.get(2)?,
                };
                Ok((row.get(0)?, (project, row.get(3)?)))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn copy_database(&self, to: &Path) {
        let _ = std::fs::remove_file(to);
        Connection::open(&self.database)
            .unwrap()
            .execute("VACUUM INTO ?1", [to.to_str().unwrap()])
            .unwrap();
    }

    fn restore(&self, backup: &Path) {
        for suffix in ["-wal", "-shm"] {
            let mut name = self.database.clone().into_os_string();
            name.push(suffix);
            let _ = std::fs::remove_file(name);
        }
        std::fs::copy(backup, &self.database).unwrap();
    }
}

fn project(id: &str, path: &str) -> ProjectSection {
    ProjectSection {
        id: id.into(),
        path: path.into(),
    }
}

fn projects(entries: &[(&str, &str)]) -> Projects {
    entries
        .iter()
        .map(|(slug, path)| ((*slug).to_owned(), project("shared-id", path)))
        .collect()
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Register,
    Remove,
    List,
    CreateTables,
    BackUp,
    Restore,
    ChangeToken,
}

/// What an installation should hold, kept apart from the registry.
#[derive(Clone, Default)]
struct Expected {
    tables: bool,
    /// `None` while the file counts.
    rows: Option<BTreeMap<String, (ProjectSection, String)>>,
}

impl Expected {
    /// Any use of the tables first copies what the file holds then.
    fn import(&mut self, file: &Projects, connection: &str) {
        if self.tables && self.rows.is_none() {
            let rows = file
                .iter()
                .map(|(slug, project)| (slug.clone(), (project.clone(), connection.to_owned())));
            self.rows = Some(rows.collect());
        }
    }

    fn projects(&self, file: &Projects) -> Projects {
        self.rows.as_ref().map_or_else(
            || file.clone(),
            |rows| {
                rows.iter()
                    .map(|(slug, (project, _))| (slug.clone(), project.clone()))
                    .collect()
            },
        )
    }
}

/// Two installations share the file. Each follows it until it has tables, and
/// is on its own from then on, also after its database was restored.
#[hegel::test(test_cases = 60, suppress_health_check = [HealthCheck::TooSlow])]
fn installations_keep_every_registration(tc: TestCase) {
    let slugs = [
        "app".to_owned(),
        "web".to_owned(),
        tc.draw(gs::text().max_size(12)),
    ];
    let paths = [
        "/code/app".to_owned(),
        "/code/shared".to_owned(),
        tc.draw(gs::text().max_size(12)),
    ];
    let draw_project = || {
        (
            tc.draw(gs::sampled_from(slugs.to_vec())),
            project(
                &tc.draw(gs::sampled_from(vec!["id-1".to_owned(), "id-2".to_owned()])),
                &tc.draw(gs::sampled_from(paths.to_vec())),
            ),
        )
    };

    let initial = tc.draw(gs::integers::<usize>().max_value(3));
    let mut file: Projects = (0..initial).map(|_| draw_project()).collect();
    let machine = Machine::with_projects(&file);
    let installations = ["installed", "worktree"].map(|name| machine.installation(name));
    let mut expected = [Expected::default(), Expected::default()];
    let mut backups: [Option<Expected>; 2] = [None, None];
    let mut token = "t0".to_owned();

    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(14));
    for step in 0..steps {
        let at = tc.draw(gs::integers::<usize>().max_value(1));
        let action = tc.draw(gs::sampled_from(vec![
            Action::Register,
            Action::Register,
            Action::Remove,
            Action::List,
            Action::CreateTables,
            Action::BackUp,
            Action::Restore,
            Action::ChangeToken,
        ]));
        tc.note(&format!("{step}: {action:?} at {at}"));

        let (installation, expects) = (&installations[at], &mut expected[at]);
        let backup = machine.dir.path().join(format!("backup-{at}.db"));
        let connection = connection_identity(URL, &token);
        let text = machine.config_text();
        let mut writes_file = false;

        match action {
            Action::Register => {
                let (slug, project) = draw_project();
                installation.registry.register(&slug, &project).unwrap();

                expects.import(&file, &connection);
                match &mut expects.rows {
                    Some(rows) => drop(rows.insert(slug, (project, connection))),
                    None => drop(file.insert(slug, project)),
                }
                writes_file = expects.rows.is_none();
            }
            Action::Remove => {
                let slug = tc.draw(gs::sampled_from(slugs.to_vec()));
                let removed = installation.registry.remove(&slug).unwrap();

                expects.import(&file, &connection);
                let was_registered = match &mut expects.rows {
                    Some(rows) => rows.remove(&slug).is_some(),
                    None => file.remove(&slug).is_some(),
                };
                assert_eq!(removed, was_registered);
                writes_file = expects.rows.is_none();
            }
            Action::List => {}
            Action::CreateTables => {
                installation.create_tables();
                expects.tables = true;
            }
            Action::BackUp if expects.tables => {
                installation.copy_database(&backup);
                backups[at] = Some(expects.clone());
            }
            Action::Restore => {
                if let Some(earlier) = &backups[at] {
                    installation.restore(&backup);
                    *expects = earlier.clone();
                }
            }
            Action::BackUp => {}
            Action::ChangeToken => {
                token = format!("t{step}");
                machine.edit_config(|config| config.sacrum.token = Some(token.clone()));
                writes_file = true;
            }
        }

        assert!(writes_file || machine.config_text() == text);
        assert_eq!(machine.file_projects(), file);
        if matches!(action, Action::List) {
            let listed = installation.registry.projects().unwrap();
            expects.import(&file, &connection_identity(URL, &token));
            assert_eq!(listed, expects.projects(&file));
        }
        for (installation, expects) in installations.iter().zip(&expected) {
            assert_eq!(installation.is_marked(), expects.rows.is_some());
            assert_eq!(
                installation.rows(),
                expects.rows.clone().unwrap_or_default()
            );
        }
    }

    let config = load_config_file_at(&machine.config()).unwrap();
    assert!(machine.config_text().starts_with("# mine\n"));
    assert_eq!(config.sacrum.url, URL);
    assert_eq!(config.sacrum.token, Some(token));
    assert_eq!(config.providers.len(), 1);
}

/// Processes start, register, remove and list while the daemon creates the
/// tables. Each has slugs of its own, so the outcome does not depend on order.
#[hegel::test(test_cases = 40, suppress_health_check = [HealthCheck::TooSlow])]
fn racing_processes_lose_nothing(tc: TestCase) {
    let writers = tc.draw(gs::integers::<usize>().min_value(2).max_value(5));
    let creates_after = tc.draw(gs::integers::<u64>().max_value(3000));
    let moves: Vec<bool> = (0..writers).map(|_| tc.draw(gs::booleans())).collect();

    let initial: Projects = (0..writers)
        .map(|n| (format!("old-{n}"), project("id", &format!("/old/{n}"))))
        .collect();
    let machine = Machine::with_projects(&initial);
    let start = Barrier::new(writers + 2);

    std::thread::scope(|scope| {
        for (n, moves) in moves.iter().enumerate() {
            let (machine, start, initial) = (&machine, &start, &initial);
            scope.spawn(move || {
                let registry = machine.installation("data").registry;
                let (new, old) = (format!("new-{n}"), format!("old-{n}"));
                start.wait();

                registry.register(&new, &project("id", "/first")).unwrap();
                if *moves {
                    registry.register(&old, &project("id", "/moved")).unwrap();
                } else {
                    assert!(registry.remove(&old).unwrap());
                }
                registry.register(&new, &project("id", "/second")).unwrap();

                let seen = registry.projects().unwrap();
                assert_eq!(seen[&new].path, "/second");
                assert_eq!(seen.contains_key(&old), *moves);
                assert!(seen.len() <= 2 * initial.len());
            });
        }
        scope.spawn(|| {
            let installation = machine.installation("data");
            start.wait();
            std::thread::sleep(Duration::from_micros(creates_after));
            installation.create_tables();
        });
        start.wait();
    });

    let mut expected = Projects::new();
    for (n, moves) in moves.iter().enumerate() {
        expected.insert(format!("new-{n}"), project("id", "/second"));
        if *moves {
            expected.insert(format!("old-{n}"), project("id", "/moved"));
        }
    }
    assert_eq!(
        machine.installation("data").registry.projects().unwrap(),
        expected
    );
}

/// The `Rechecks` control of the model.
#[test]
fn a_change_that_waited_for_the_file_goes_to_the_new_tables() {
    let machine = Machine::with_projects(&projects(&[("old", "/old")]));
    let installation = machine.installation("data");
    let file = ConfigWriteGuard::lock(&machine.config()).unwrap();
    let text = machine.config_text();

    std::thread::scope(|scope| {
        let change = scope.spawn(|| {
            let registry = &installation.registry;
            registry.register("new", &project("shared-id", "/new"))
        });
        std::thread::sleep(LOCK_HELD);
        installation.create_tables();
        drop(file);
        change.join().unwrap().unwrap();
    });

    assert_eq!(machine.config_text(), text);
    assert_eq!(
        installation.registry.projects().unwrap(),
        projects(&[("old", "/old"), ("new", "/new")])
    );
}

/// The `LocksFile` control of the model.
#[test]
fn an_import_waits_for_a_change_to_the_file() {
    let machine = Machine::with_projects(&projects(&[("old", "/old")]));
    let installation = machine.installation("data");
    let file = ConfigWriteGuard::lock(&machine.config()).unwrap();
    installation.create_tables();

    std::thread::scope(|scope| {
        let read = scope.spawn(|| installation.registry.projects());
        std::thread::sleep(LOCK_HELD);
        let mut config = file.read().unwrap();
        config
            .legacy_projects
            .insert("new".into(), project("shared-id", "/new"));
        file.save(&config).unwrap();
        drop(file);

        let read = read.join().unwrap().unwrap();
        assert_eq!(read, projects(&[("old", "/old"), ("new", "/new")]));
    });
}

/// The `ImportsOnce` control of the model.
#[test]
fn an_import_that_waited_for_another_leaves_its_projects_alone() {
    let machine = Machine::with_projects(&projects(&[("app", "/old")]));
    let installation = machine.installation("data");
    installation.create_tables();
    let other = Connection::open(&installation.database).unwrap();
    other
        .execute_batch(
            "BEGIN IMMEDIATE;
             INSERT INTO project_checkouts VALUES ('app', 'shared-id', '/moved', 'c', 0);
             INSERT INTO project_checkouts_import VALUES (1);",
        )
        .unwrap();

    std::thread::scope(|scope| {
        let read = scope.spawn(|| installation.registry.projects());
        std::thread::sleep(LOCK_HELD);
        other.execute_batch("COMMIT").unwrap();

        let read = read.join().unwrap().unwrap();
        assert_eq!(read, projects(&[("app", "/moved")]));
    });
}

const CHILD_DIR: &str = "VTB_TEST_REGISTRY_DIR";
const CHILD_CREATES_AT: &str = "VTB_TEST_REGISTRY_CREATES_AT";

/// The process that `a_killed_process_loses_nothing_it_confirmed` kills.
#[test]
fn child_registers_until_killed() {
    let Some(directory) = std::env::var_os(CHILD_DIR).map(PathBuf::from) else {
        return;
    };
    let creates_at: usize = std::env::var(CHILD_CREATES_AT).unwrap().parse().unwrap();
    let installation = Installation {
        registry: ProjectRegistry::in_data_dir(&directory)
            .with_config(&directory.join("config.toml")),
        database: directory.join("local-chat.db"),
    };

    for n in 0.. {
        if n == creates_at {
            installation.create_tables();
        }
        let checkout = project("id", &format!("/new/{n}"));
        installation
            .registry
            .register(&format!("new-{n}"), &checkout)
            .unwrap();
        // Not `println!`, which the test harness captures.
        writeln!(std::io::stderr(), "confirmed {n}").unwrap();
    }
}

#[hegel::test(test_cases = 25, suppress_health_check = [HealthCheck::TooSlow])]
fn a_killed_process_loses_nothing_it_confirmed(tc: TestCase) {
    let creates_at = tc.draw(gs::integers::<usize>().max_value(3));
    let confirmed = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let kill_after = tc.draw(gs::integers::<u64>().max_value(12_000));

    let machine = Machine::with_projects(&projects(&[("old", "/old")]));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_registers_until_killed", "--nocapture"])
        .env(CHILD_DIR, machine.dir.path())
        .env(CHILD_CREATES_AT, creates_at.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let seen: Vec<String> = lines
        .by_ref()
        .take(confirmed)
        .collect::<Result<_, _>>()
        .unwrap();
    std::thread::sleep(Duration::from_micros(kill_after));
    child.kill().unwrap();
    child.wait().unwrap();
    let confirmed = seen
        .into_iter()
        .chain(lines.map(Result::unwrap))
        .filter(|line| line.starts_with("confirmed "))
        .count();

    let registry = ProjectRegistry::in_data_dir(machine.dir.path()).with_config(&machine.config());
    let found = registry.projects().unwrap();
    // The last one may have been saved without being confirmed.
    let saved = found.len() - 1;
    assert!(saved == confirmed || saved == confirmed + 1, "{found:?}");
    assert_eq!(found["old"].path, "/old");
    for n in 0..saved {
        assert_eq!(found[&format!("new-{n}")].path, format!("/new/{n}"));
    }
}

#[test]
fn an_unreadable_file_is_not_mistaken_for_an_empty_one() {
    let machine = Machine::with_projects(&projects(&[("old", "/old")]));
    let installation = machine.installation("data");
    installation.create_tables();
    let text = machine.config_text();

    std::fs::write(machine.config(), "[projects").unwrap();
    assert!(installation.registry.projects().is_err());
    assert!(!installation.is_marked());

    std::fs::write(machine.config(), text).unwrap();
    let expected = projects(&[("old", "/old")]);
    assert_eq!(installation.registry.projects().unwrap(), expected);

    // From here on the file is not needed to know the projects.
    std::fs::write(machine.config(), "[projects").unwrap();
    assert_eq!(installation.registry.projects().unwrap(), expected);
}

/// Record histories of one installation for
/// `verification/project-registry/check.py --conform`.
#[hegel::test(test_cases = 30, suppress_health_check = [HealthCheck::TooSlow])]
fn histories_are_recorded_for_the_model(tc: TestCase) {
    let slug = || tc.draw(gs::sampled_from(vec!["a", "b"]));
    let checkout = || tc.draw(gs::integers::<usize>().min_value(1).max_value(2));

    let initial: Projects = (0..tc.draw(gs::integers::<usize>().max_value(2)))
        .map(|_| (slug().to_owned(), project("id", &checkout().to_string())))
        .collect();
    let machine = Machine::with_projects(&initial);
    let installation = machine.installation("data");
    let backup = machine.dir.path().join("backup.db");
    let mut trace = vec![observe(&machine, &installation)];

    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(10)) {
        let registry = &installation.registry;
        let mut action = None;
        match tc.draw(gs::integers::<usize>().max_value(6)) {
            0 | 1 => {
                let project = project("id", &checkout().to_string());
                registry.register(slug(), &project).unwrap();
            }
            2 => drop(registry.remove(slug()).unwrap()),
            3 => drop(registry.projects().unwrap()),
            4 if !installation.has_tables() => {
                installation.create_tables();
                action = Some("CreateTables");
            }
            5 if installation.has_tables() => {
                installation.copy_database(&backup);
                action = Some("BackUp");
            }
            6 if backup.exists() => {
                installation.restore(&backup);
                action = Some("Restore");
            }
            _ => continue,
        }

        let mut observation = observe(&machine, &installation);
        if let Some(action) = action {
            observation["action"] = json!(action);
        }
        trace.push(observation);
    }

    if let Some(directory) = std::env::var_os("VTB_PROJECT_REGISTRY_TRACES") {
        let lines: Vec<String> = trace.iter().map(Value::to_string).collect();
        let name = machine.dir.path().file_name().unwrap().to_str().unwrap();
        let path = Path::new(&directory).join(format!("{}.jsonl", name.trim_start_matches('.')));
        std::fs::write(path, lines.join("\n")).unwrap();
    }
}

fn observe(machine: &Machine, installation: &Installation) -> Value {
    let numbered = |path_of: &dyn Fn(&str) -> Option<String>| {
        let number = |slug| path_of(slug).map_or(0, |path| path.parse::<u32>().unwrap());
        json!({ "a": number("a"), "b": number("b") })
    };
    let (file, rows) = (machine.file_projects(), installation.rows());

    json!({ "state": {
        "file": numbered(&|slug| file.get(slug).map(|project| project.path.clone())),
        "tables": installation.has_tables(),
        "marked": installation.is_marked(),
        "rows": numbered(&|slug| rows.get(slug).map(|(project, _)| project.path.clone())),
    }})
}
