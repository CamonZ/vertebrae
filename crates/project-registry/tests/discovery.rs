//! Which found checkouts are associated, against a rule written pair by pair.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use hegel::{HealthCheck, TestCase, generators as gs};
use rusqlite::Connection;
use vertebrae_project_registry::{
    Checkouts, DISCOVERY_SCHEMA, Discovery, FoundCheckout, ProjectRegistry, RegistryError,
    RepositoryOrigin, SCHEMA, Scan, Unmatched,
};
use vertebrae_sacrum_client::{ProjectOrigin, ProjectSection, Projects};

const ORIGINS: [&str; 3] = ["h/upstream/app", "h/fork/app", "h/team/mono"];
const SLUGS: [&str; 3] = ["app", "web", "api"];
const IDS: [&str; 4] = ["id-0", "id-1", "id-2", "id-3"];
const ROOTS: [&str; 2] = ["/code", "/work"];
const PATHS: [&str; 5] = ["/code/a", "/code/b", "/code/deep/c", "/work/d", "/work/e"];

fn registry(home: &tempfile::TempDir, migrations: &[&str]) -> ProjectRegistry {
    Connection::open(home.path().join("local-chat.db"))
        .unwrap()
        .execute_batch(&migrations.concat())
        .unwrap();
    let config = home.path().join("config.toml");
    std::fs::write(&config, "[sacrum]\nurl = \"http://sacrum.test\"\n").unwrap();
    ProjectRegistry::in_data_dir(home.path()).with_config(&config)
}

fn current(home: &tempfile::TempDir) -> ProjectRegistry {
    registry(home, &[SCHEMA, DISCOVERY_SCHEMA])
}

fn checkout(id: &str, path: &str) -> ProjectSection {
    ProjectSection {
        id: id.into(),
        path: path.into(),
    }
}

fn authorized(id: &str, slug: &str, origin: Option<&str>) -> ProjectOrigin {
    ProjectOrigin {
        id: id.into(),
        slug: slug.into(),
        origin: origin.map(Into::into),
    }
}

fn found(path: &str, origin: &str) -> FoundCheckout {
    let remote = format!("https://user:secret@{origin}.git");
    FoundCheckout {
        path: path.into(),
        origin: RepositoryOrigin::from_remote(&remote).unwrap(),
    }
}

fn scan(roots: &[&str], checkouts: Vec<FoundCheckout>) -> Scan {
    Scan {
        roots: roots.iter().map(PathBuf::from).collect(),
        checkouts,
        complete: true,
    }
}

#[derive(Default)]
struct World {
    projects: BTreeMap<&'static str, (&'static str, Option<&'static str>)>,
    disk: BTreeMap<&'static str, &'static str>,
    roots: BTreeSet<&'static str>,
    registered: BTreeMap<&'static str, (&'static str, &'static str)>,
    removed: BTreeSet<&'static str>,
    /// By project, its slug then and its checkout.
    discovered: BTreeMap<&'static str, (&'static str, &'static str)>,
}

impl World {
    fn is_visible(&self, path: &str) -> bool {
        self.roots.iter().any(|root| path.starts_with(root))
    }

    /// Whether the project and the checkout belong together beyond doubt, and
    /// the user has said nothing else about either.
    fn belongs(&self, id: &str, path: &str) -> bool {
        let (slug, origin) = self.projects[id];
        let Some(origin) = origin else { return false };
        let others = |other: &str| other != id;

        self.disk.get(path) == Some(&origin)
            && self.is_visible(path)
            && !self
                .disk
                .iter()
                .any(|(other, same)| *other != path && *same == origin && self.is_visible(other))
            && !self.projects.iter().any(|(other, (taken, same))| {
                others(other) && (*same == Some(origin) || *taken == slug)
            })
            && !self.registered.contains_key(slug)
            && !self
                .registered
                .values()
                .any(|(known, at)| *known == id || *at == path)
            && !self.removed.contains(id)
    }

    fn discover(&mut self, complete: bool) {
        let mut now = BTreeMap::new();
        for id in self.projects.keys() {
            for path in PATHS {
                let kept = self.discovered.get(id).is_some_and(|(_, at)| *at == path);
                if self.belongs(id, path) && (complete || kept) {
                    now.insert(*id, (self.projects[id].0, path));
                }
            }
        }
        self.discovered = now;
    }

    fn expected(&self) -> Checkouts {
        let registered = self.registered.iter();
        Checkouts {
            registered: registered
                .map(|(slug, (id, path))| ((*slug).to_owned(), checkout(id, path)))
                .collect(),
            discovered: self
                .discovered
                .iter()
                .map(|(id, (slug, path))| ((*slug).to_owned(), checkout(id, path)))
                .collect(),
        }
    }
}

/// Projects share origins and slugs, checkouts are cloned, moved and deleted,
/// and the user registers, removes and changes roots in between.
#[hegel::test(test_cases = 150, suppress_health_check = [HealthCheck::TooSlow])]
fn only_unique_authorized_matches_are_discovered(tc: TestCase) {
    let home = tempfile::tempdir().unwrap();
    let registry = current(&home);
    let mut world = World::default();
    for id in IDS {
        world.projects.insert(id, (SLUGS[0], None));
    }
    let origin = || tc.draw(gs::optional(gs::sampled_from(ORIGINS.to_vec())));
    let slug = || tc.draw(gs::sampled_from(SLUGS.to_vec()));
    let id = || tc.draw(gs::sampled_from(IDS.to_vec()));
    let path = || tc.draw(gs::sampled_from(PATHS.to_vec()));

    for step in 0..tc.draw(gs::integers::<usize>().min_value(8).max_value(40)) {
        let action = tc.draw(gs::integers::<usize>().max_value(11));
        match action {
            0..=2 => drop(world.projects.insert(id(), (slug(), origin()))),
            3..=5 => {
                let path = path();
                match origin() {
                    Some(origin) => world.disk.insert(path, origin),
                    None => world.disk.remove(path),
                };
            }
            6 => {
                let root = tc.draw(gs::sampled_from(ROOTS.to_vec()));
                if world.roots.remove(root) {
                    assert!(registry.remove_root(root).unwrap());
                    let roots = world.roots.clone();
                    world
                        .discovered
                        .retain(|_, (_, path)| roots.iter().any(|root| path.starts_with(root)));
                } else {
                    registry.add_root(root).unwrap();
                    world.roots.insert(root);
                }
            }
            7 => {
                let (slug, id, path) = (slug(), id(), path());
                registry.register(slug, &checkout(id, path)).unwrap();
                world
                    .discovered
                    .retain(|known, (taken, _)| *known != id && *taken != slug);
                world.registered.insert(slug, (id, path));
                world.removed.remove(id);
            }
            8 => {
                let slug = slug();
                let registered = world.registered.remove(slug).map(|(id, _)| id);
                let discovered = world.discovered.iter().find(|(_, at)| at.0 == slug);
                let id = registered.or(discovered.map(|(id, _)| *id));
                if let Some(id) = id {
                    world.removed.insert(id);
                    world.discovered.retain(|_, (known, _)| *known != slug);
                }
                assert_eq!(registry.remove(slug).unwrap(), id.is_some());
            }
            _ => {
                let projects: Vec<_> = world
                    .projects
                    .iter()
                    .map(|(id, (slug, origin))| authorized(id, slug, *origin))
                    .collect();
                let roots: Vec<_> = world.roots.iter().copied().collect();
                let seen = world.disk.iter().filter(|(path, _)| world.is_visible(path));
                let mut scan = scan(&roots, seen.map(|(path, of)| found(path, of)).collect());
                scan.complete = tc.draw(gs::integers::<usize>().max_value(3)) > 0;

                let before = world.expected();
                world.discover(scan.complete);
                let decided = registry.associate(&projects, &scan).unwrap();
                let changed = before != world.expected();
                assert!(
                    matches!(decided, Discovery::Decided { changed: now, .. } if now == changed)
                );
            }
        }
        assert_eq!(
            registry.checkouts().unwrap(),
            world.expected(),
            "after step {step}, action {action}"
        );
    }

    let mut all = world.expected().registered;
    all.extend(world.expected().discovered);
    assert_eq!(registry.projects().unwrap(), all);
}

/// The ticket's cases, whatever the generator draws.
#[test]
fn ambiguous_origins_and_slugs_are_left_to_the_user() {
    let home = tempfile::tempdir().unwrap();
    let registry = current(&home);
    registry.add_root("/code").unwrap();
    let unmatched = |projects: &[ProjectOrigin], checkouts| match registry
        .associate(projects, &scan(&["/code"], checkouts))
    {
        Ok(Discovery::Decided { unmatched, .. }) => unmatched,
        other => panic!("{other:?}"),
    };
    let app = authorized("id-0", "app", Some("h/team/mono"));

    let clones = vec![
        found("/code/a", "h/team/mono"),
        found("/code/b", "h/team/mono"),
    ];
    let twice = unmatched(std::slice::from_ref(&app), clones);
    assert_eq!(
        twice,
        [Unmatched::Ambiguous {
            projects: vec!["app".into()],
            paths: vec!["/code/a".into(), "/code/b".into()],
        }]
    );

    let monorepo = [app.clone(), authorized("id-1", "web", Some("h/team/mono"))];
    let one_clone = || vec![found("/code/a", "h/team/mono")];
    assert_eq!(unmatched(&monorepo, one_clone()).len(), 1);

    let namesakes = [app.clone(), authorized("id-1", "app", Some("h/fork/app"))];
    assert!(matches!(
        unmatched(&namesakes, one_clone()).as_slice(),
        [Unmatched::SlugTaken { .. }]
    ));
    assert!(registry.projects().unwrap().is_empty());

    // Both projects of a monorepo, by hand.
    registry
        .register("app", &checkout("id-0", "/code/a"))
        .unwrap();
    registry
        .register("web", &checkout("id-1", "/code/a/web"))
        .unwrap();
    assert!(unmatched(&monorepo, one_clone()).is_empty());
    assert_eq!(registry.checkouts().unwrap().registered.len(), 2);
}

/// The `DecideLate` and `CheckRoots` controls of `CheckoutDiscovery.tla`: what
/// the user did while a scan ran counts.
#[test]
fn a_scan_never_overrides_what_the_user_did_meanwhile() {
    let home = tempfile::tempdir().unwrap();
    let registry = current(&home);
    registry.add_root("/code").unwrap();
    let projects = [authorized("id-0", "app", Some("h/upstream/app"))];
    let scan = scan(&["/code"], vec![found("/code/a", "h/upstream/app")]);
    let discovered = || registry.checkouts().unwrap().discovered;

    registry.associate(&projects, &scan).unwrap();
    assert_eq!(discovered()["app"], checkout("id-0", "/code/a"));

    assert!(registry.remove("app").unwrap());
    registry.associate(&projects, &scan).unwrap();
    assert_eq!(discovered(), Projects::new());

    registry
        .register("mine", &checkout("id-0", "/else"))
        .unwrap();
    registry.associate(&projects, &scan).unwrap();
    assert_eq!(discovered(), Projects::new());

    assert!(registry.remove_root("/code").unwrap());
    let decided = registry.associate(&projects, &scan).unwrap();
    assert_eq!(decided, Discovery::RootsChanged);
}

/// A daemon of the previous release may still own the database.
#[test]
fn checkouts_are_registered_before_the_daemon_can_discover_any() {
    let home = tempfile::tempdir().unwrap();
    let registry = registry(&home, &[SCHEMA]);

    registry
        .register("app", &checkout("id-0", "/code/a"))
        .unwrap();
    assert_eq!(registry.projects().unwrap().len(), 1);
    assert!(registry.remove("app").unwrap());

    assert!(registry.roots().unwrap().is_empty());
    assert!(matches!(
        registry.add_root("/code"),
        Err(RegistryError::NoDiscovery)
    ));
}
