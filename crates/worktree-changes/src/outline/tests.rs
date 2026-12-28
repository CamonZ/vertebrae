use super::*;
use crate::capture::tests::Fixture;
use crate::chunks::changes;

fn lines(count: u32) -> ChangeSize {
    ChangeSize {
        files: 1,
        chunks: 1,
        additions: count,
        deletions: 0,
    }
}

fn paths(files: &[(&str, u32)]) -> Vec<String> {
    let sized: Vec<_> = files
        .iter()
        .map(|&(path, count)| (path, lines(count)))
        .collect();
    areas(&sized).into_iter().map(|area| area.path).collect()
}

#[test]
fn areas_go_as_deep_as_few_of_them_can() {
    assert_eq!(
        paths(&[("src/a/one.rs", 1), ("src/a/two.rs", 1)]),
        ["src/a"]
    );
    assert_eq!(
        paths(&[
            ("README.md", 1),
            ("crates/gui/src/a.ts", 9),
            ("crates/daemon/src/reviews/b.rs", 5),
        ]),
        ["crates/gui/src", "crates/daemon/src/reviews", ""]
    );
    // Its own file keeps a directory whole.
    assert_eq!(paths(&[("src/lib.rs", 1), ("src/a/one.rs", 5)]), ["src"]);
    let many: Vec<_> = (0..=AREA_LIMIT)
        .map(|at| (format!("src/part{at}/x.rs"), 1))
        .collect();
    let many: Vec<_> = many.iter().map(|(path, n)| (path.as_str(), *n)).collect();
    assert_eq!(paths(&many), ["src"]);
}

/// Every file is counted once, in an area that holds it, and no area is
/// inside another.
#[hegel::test]
fn areas_part_the_files(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let names = gs::from_regex("([a-c]/){0,4}[f-h]").fullmatch(true);
    let files = tc.draw(gs::hashmaps(names, gs::integers::<u32>().max_value(50)).max_size(30));
    let sized: Vec<_> = files
        .iter()
        .map(|(path, count)| (path.as_str(), lines(*count)))
        .collect();
    let areas = areas(&sized);

    let all: ChangeSize = sized.iter().map(|(_, size)| *size).sum();
    assert_eq!(areas.iter().map(|area| area.size).sum::<ChangeSize>(), all);
    for (path, _) in &sized {
        let holding = areas.iter().filter(|area| match area.path.as_str() {
            "" => !path.contains('/'),
            directory => path.starts_with(&format!("{directory}/")),
        });
        assert_eq!(holding.count(), 1, "{path} in {areas:?}");
    }
}

#[test]
fn the_branch_is_told_by_its_own_commits_and_size() {
    let fixture = Fixture::new();
    fixture.git(&["checkout", "-q", "-B", "feature"]);
    fixture.write("src/one.rs", "fn one() {}\n");
    fixture.git(&["add", "-A"]);
    fixture.git(&[
        "commit",
        "-q",
        "-m",
        "Add one\nof them",
        "-m",
        "It was missing.\n\nReally.",
    ]);
    fixture.git(&["checkout", "-q", "main"]);
    fixture.write("elsewhere.txt", "not ours\n");
    fixture.commit("on main");
    fixture.git(&["checkout", "-q", "feature"]);
    fixture.git(&["merge", "-q", "--no-edit", "main"]);
    fixture.write("src/two.rs", "fn two() {}\n");
    fixture.commit("Add two");
    // Not committed, and counted.
    fixture.write("notes.md", "one\ntwo\n");

    let capture = fixture.capture();
    let files = changes(fixture.root(), &capture).unwrap().files;
    let outline = outline(fixture.root(), &capture, &files).unwrap();

    let told: Vec<_> = outline
        .commits
        .iter()
        .map(|commit| (commit.subject.as_str(), commit.body.as_str()))
        .collect();
    assert_eq!(
        told,
        [
            ("Add one of them", "It was missing.\n\nReally."),
            ("Add two", "")
        ]
    );
    assert_eq!(outline.commits_left_out, 0);
    let size = |files, additions| ChangeSize {
        files,
        chunks: files,
        additions,
        deletions: 0,
    };
    assert_eq!(outline.size, size(3, 4));
    let areas: Vec<_> = outline
        .areas
        .iter()
        .map(|area| (area.path.as_str(), area.size))
        .collect();
    assert_eq!(areas, [("", size(1, 2)), ("src", size(2, 2))]);
}

#[test]
fn a_long_branch_lists_its_last_commits() {
    let fixture = Fixture::new();
    fixture.git(&["checkout", "-q", "-B", "feature"]);
    for at in 0..=COMMIT_LIMIT {
        fixture.git(&["commit", "-q", "--allow-empty", "-m", &format!("Step {at}")]);
    }

    let outline = outline(fixture.root(), &fixture.capture(), &[]).unwrap();

    assert_eq!(outline.commits.len(), COMMIT_LIMIT);
    assert_eq!(outline.commits_left_out, 1);
    assert_eq!(outline.commits[0].subject, "Step 1");
}
