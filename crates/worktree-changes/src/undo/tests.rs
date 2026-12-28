use hegel::{generators as gs, TestCase};

use super::*;
use crate::capture::tests::Fixture;

/// Some places of a text get other lines: how many of its own go at each, and
/// what comes instead. Distinct and in order.
fn changes(tc: &TestCase, length: usize, tag: &str) -> Vec<(Range<usize>, Vec<String>)> {
    let mut made = Vec::new();
    let mut from = 0;
    for count in 0..tc.draw(gs::integers::<usize>().max_value(3)) {
        if from > length {
            break;
        }
        let start = tc.draw(gs::integers::<usize>().min_value(from).max_value(length));
        let end = tc.draw(
            gs::integers::<usize>()
                .min_value(start)
                .max_value(length.min(start + 3)),
        );
        let come = tc.draw(gs::integers::<usize>().max_value(2));
        if (start..end).is_empty() && come == 0 {
            continue;
        }
        let lines = (0..come).map(|n| format!("{tag} {count}.{n}\n")).collect();
        made.push((start..end, lines));
        // Two that touch are one.
        from = end + 1;
    }
    made
}

fn changed(text: &[String], changes: &[(Range<usize>, Vec<String>)]) -> Vec<String> {
    let mut text = text.to_vec();
    for (range, lines) in changes.iter().rev() {
        text.splice(range.clone(), lines.iter().cloned());
    }
    text
}

/// Every line is told from every other, so which came from where is known.
/// The edit is made of `old`; the later changes too, on what it left alone.
#[hegel::test(test_cases = 400)]
fn undo_restores_exactly_the_edits_lines_or_refuses_since_they_changed(tc: TestCase) {
    let length = tc.draw(gs::integers::<usize>().max_value(9));
    let old: Vec<String> = (0..length).map(|n| format!("line {n}\n")).collect();
    let edit = changes(&tc, length, "edit");
    let new = changed(&old, &edit);
    let later = changes(&tc, new.len(), "later");
    let now = changed(&new, &later);

    // Where each line the edit made, or removed lines before, is in `new`.
    let mut moved = 0;
    let edited: Vec<Range<usize>> = edit
        .iter()
        .map(|(range, lines)| {
            let start = range.start + moved - removed_before(&edit, range.start);
            moved += lines.len();
            start..start + lines.len()
        })
        .collect();
    let untouched = edited
        .iter()
        .all(|edited| later.iter().all(|(later, _)| apart(edited, later)));

    let back = lines_taken_back(
        old.concat().as_bytes(),
        new.concat().as_bytes(),
        now.concat().as_bytes(),
    )
    .unwrap()
    .map(|bytes| String::from_utf8(bytes).unwrap());

    assert_eq!(back.is_some(), untouched);
    let Some(back) = back else { return };
    // The later changes made to `old` itself.
    let mut expected = String::new();
    let mut at = 0;
    let mut each = edit.iter().zip(&edited).peekable();
    let mut each_later = later.iter().peekable();
    loop {
        if let Some((range, lines)) = each_later.peek() {
            let here = range.start == at;
            // Put before lines the edit removed only when it took lines after.
            let first = each
                .peek()
                .is_none_or(|(_, edited)| edited.start != at || range.is_empty());
            if here && first {
                expected.extend(lines.iter().map(String::as_str));
                at = range.end;
                each_later.next();
                continue;
            }
        }
        if let Some(((range, _), edited)) = each.peek() {
            if edited.start == at {
                expected.extend(old[range.clone()].iter().map(String::as_str));
                at = edited.end;
                each.next();
                continue;
            }
        }
        let Some(line) = new.get(at) else { break };
        expected.push_str(line);
        at += 1;
    }
    assert_eq!(back, expected);
}

fn removed_before(edit: &[(Range<usize>, Vec<String>)], start: usize) -> usize {
    edit.iter()
        .filter(|(range, _)| range.end <= start && range.start < start)
        .map(|(range, _)| range.len())
        .sum()
}

/// Lines alike, no last newline, anything: nothing since takes back all of it,
/// and what came since is never lost.
#[hegel::test(test_cases = 400)]
fn undo_loses_nothing_of_what_came_since(tc: TestCase) {
    let text = || {
        let parts = gs::vecs(gs::sampled_from(&["a\n", "b\n", "\n", "a", "}\n"][..]));
        tc.draw(parts.max_size(7)).concat().into_bytes()
    };
    let (old, new, now) = (text(), text(), text());

    let back = lines_taken_back(&old, &new, &new).unwrap();
    assert_eq!(back.as_deref(), Some(&old[..]));

    let Some(back) = lines_taken_back(&old, &new, &now).unwrap() else {
        return;
    };
    let sorted = |of: &[&[u8]]| {
        let mut all: Vec<Vec<u8>> = of
            .iter()
            .flat_map(|text| lines(text))
            .map(<[u8]>::to_vec)
            .collect();
        all.sort();
        all
    };
    let (mut came, mut went) = (Vec::new(), Vec::new());
    for (was, is) in hunks(&old, &new).unwrap() {
        came.push(lines(&new)[is].concat());
        went.push(lines(&old)[was].concat());
    }
    let came: Vec<&[u8]> = came.iter().map(Vec::as_slice).chain([&back[..]]).collect();
    let went: Vec<&[u8]> = went.iter().map(Vec::as_slice).chain([&now[..]]).collect();
    assert_eq!(sorted(&came), sorted(&went));
}

fn undone(fixture: &Fixture, before: &Capture, after: &Capture) -> Result<Vec<String>, Refusal> {
    undo(fixture.root(), before, after).unwrap()
}

#[test]
fn an_edit_over_several_files_is_taken_back_whole() {
    let fixture = Fixture::new();
    fixture.write("b.txt", "one\nmine\n");
    let before = fixture.capture();
    fixture.write("a.rs", "fn a() -> u32 {\n    2\n}\n");
    fixture.write("new/dir/c.rs", "c\n");
    fs::remove_file(fixture.root().join("b.txt")).unwrap();
    let after = fixture.capture();

    let files = undone(&fixture, &before, &after).unwrap();

    assert_eq!(files, ["a.rs", "b.txt", "new/dir/c.rs"]);
    assert_eq!(fixture.capture(), before);
    assert!(!fixture.root().join("new").exists());
}

#[test]
fn what_changed_since_stays_and_in_the_same_place_stops_all_of_it() {
    let fixture = Fixture::new();
    let before = fixture.capture();
    fixture.write("a.rs", "fn a() -> u32 {\n    2\n}\n");
    fixture.write("b.txt", "one\nTWO\n");
    let after = fixture.capture();

    fixture.write("a.rs", "// Mine.\nfn a() -> u32 {\n    2\n}\n");
    fixture.write("b.txt", "one\nTwo!\n");
    let now = fixture.capture();
    let refused = undone(&fixture, &before, &after).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "b.txt was changed again in the same place"
    );
    assert_eq!(fixture.capture(), now);

    fixture.write("b.txt", "one\nTWO\nthree\n");
    // Also once the edit is committed.
    fixture.commit("all of it");
    undone(&fixture, &before, &after).unwrap();
    let read = |path: &str| fs::read_to_string(fixture.root().join(path)).unwrap();
    assert_eq!(read("a.rs"), "// Mine.\nfn a() -> u32 {\n    1\n}\n");
    assert_eq!(read("b.txt"), "one\ntwo\nthree\n");
}

#[test]
fn a_file_the_edit_made_or_deleted_must_be_as_it_left_it() {
    let fixture = Fixture::new();
    let before = fixture.capture();
    fixture.write("new.rs", "new\n");
    fs::remove_file(fixture.root().join("b.txt")).unwrap();
    let after = fixture.capture();

    fixture.write("new.rs", "new\nmine\n");
    assert_eq!(
        undone(&fixture, &before, &after).unwrap_err().path,
        "new.rs"
    );
    // Gone already is as good as taken back.
    fs::remove_file(fixture.root().join("new.rs")).unwrap();
    fixture.write("b.txt", "mine\n");
    assert_eq!(undone(&fixture, &before, &after).unwrap_err().path, "b.txt");
    fs::remove_file(fixture.root().join("b.txt")).unwrap();
    assert_eq!(undone(&fixture, &before, &after).unwrap(), ["b.txt"]);
}

#[test]
fn a_file_too_large_to_keep_stops_it() {
    let fixture = Fixture::new();
    let before = fixture.capture();
    let large = fs::File::create(fixture.root().join("large.bin")).unwrap();
    large.set_len(17 * 1024 * 1024).unwrap();
    fixture.write("a.rs", "fn a() {}\n");
    let after = fixture.capture();

    let refused = undone(&fixture, &before, &after).unwrap_err();

    assert_eq!(refused.reason, Reason::TooLarge);
    assert_eq!(fixture.capture(), after);
}

#[cfg(unix)]
#[test]
fn modes_and_links_are_put_back_and_nothing_is_written_through_a_link() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.write("dir/d.txt", "d\n");
    let before = fixture.capture();
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(root.join("a.rs"), executable).unwrap();
    fs::remove_file(root.join("b.txt")).unwrap();
    symlink("a.rs", root.join("b.txt")).unwrap();
    fixture.write("dir/d.txt", "D\n");
    let after = fixture.capture();

    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("d.txt"), "D\n").unwrap();
    fs::rename(root.join("dir"), root.join("aside")).unwrap();
    symlink(elsewhere.path(), root.join("dir")).unwrap();
    let refused = undone(&fixture, &before, &after).unwrap_err();
    assert_eq!(
        (refused.path.as_str(), refused.reason),
        ("dir/d.txt", Reason::Unlike)
    );

    fs::remove_file(root.join("dir")).unwrap();
    fs::rename(root.join("aside"), root.join("dir")).unwrap();
    undone(&fixture, &before, &after).unwrap();
    assert_eq!(fixture.capture(), before);
    let mode = fs::metadata(root.join("a.rs"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0);
}
