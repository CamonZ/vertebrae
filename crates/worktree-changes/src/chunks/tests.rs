use super::*;
use crate::capture::tests::Fixture;
use crate::capture::OmittedFile;

const TWO: &str = "struct S;\n\nimpl S {\n    fn one(&self) -> u32 {\n        1\n    }\n\n\n\n\n\n\n\n    fn two(&self) -> u32 {\n        2\n    }\n}\n";

fn of(fixture: &Fixture) -> Vec<ChangeChunk> {
    chunks(fixture.root(), &fixture.capture()).unwrap()
}

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.git(&["checkout", "-q", "main"]);
    fixture.write("s.rs", TWO);
    fixture.commit("two functions");
    fixture.git(&["checkout", "-q", "-B", "feature"]);
    fixture
}

#[test]
fn a_chunk_names_its_declaration_and_lines() {
    let fixture = fixture();
    fixture.write(
        "s.rs",
        &TWO.replace("        1\n", "        10\n")
            .replace("        2\n", "        20\n"),
    );
    fixture.write("b.txt", "one\n");

    let chunks = of(&fixture);

    let named: Vec<_> = chunks
        .iter()
        .map(|chunk| (chunk.path.as_str(), chunk.scope.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("b.txt", ""),
            ("s.rs", "impl S > fn one"),
            ("s.rs", "impl S > fn two")
        ]
    );
    assert_eq!(chunks[1].lines, Some(LineSpan { start: 2, end: 8 }));
    assert_ne!(chunks[1].fingerprint, chunks[2].fingerprint);
}

#[test]
fn chunks_are_the_walk_of_the_working_tree() {
    let fixture = fixture();
    fixture.write("s.rs", &TWO.replace("1\n", "11\n"));
    fixture.write("new.rs", "fn n() {}\n\nfn m() {}\n");
    fixture.git(&["mv", "b.txt", "moved.txt"]);
    let live = comparison::load_comparison(
        fixture.root(),
        ComparisonRequest {
            base: None,
            target: ComparisonEndpoint::WorkingTree,
            merge_base: true,
        },
    )
    .unwrap();

    let walked: Vec<_> = live
        .files
        .iter()
        .flat_map(walk::steps)
        .map(|step| (step.new_lines(), step.fingerprint))
        .collect();
    let captured: Vec<_> = of(&fixture)
        .into_iter()
        .map(|chunk| (chunk.lines, chunk.fingerprint))
        .collect();

    assert!(captured.len() >= 3, "{captured:?}");
    assert_eq!(captured, walked);
}

#[test]
fn a_rebase_that_changes_no_chunk_keeps_every_fingerprint_and_scope() {
    let fixture = fixture();
    fixture.write("s.rs", &TWO.replace("2\n", "22\n"));
    fixture.commit("change two");
    let before = of(&fixture);
    fixture.git(&["checkout", "-q", "main"]);
    fixture.write("s.rs", &format!("// moved down\n{TWO}"));
    fixture.commit("upstream");
    fixture.git(&["checkout", "-q", "feature"]);
    fixture.git(&["rebase", "-q", "main"]);
    let after = of(&fixture);

    let names = |chunks: &[ChangeChunk]| -> Vec<_> {
        chunks
            .iter()
            .map(|chunk| (chunk.fingerprint.clone(), chunk.scope.clone()))
            .collect()
    };
    assert_eq!(names(&before), names(&after));
    assert_ne!(before, after, "its lines moved");
}

#[test]
fn an_omitted_file_is_one_whole_chunk() {
    let fixture = fixture();
    fixture.write("z.txt", "last\n");
    let mut capture = fixture.capture();
    capture.omitted.push(OmittedFile {
        path: "large.bin".into(),
        size: 1,
    });

    let chunks = chunks(fixture.root(), &capture).unwrap();

    let paths: Vec<_> = chunks.iter().map(|chunk| chunk.path.as_str()).collect();
    assert_eq!(paths, ["large.bin", "z.txt"]);
    assert_eq!(chunks[0].lines, None);
}

#[test]
fn a_file_without_a_patch_is_a_new_chunk_when_its_contents_change() {
    let fixture = fixture();
    let binary = |byte: char| {
        fixture.write("image.bin", &format!("\0{byte}"));
        let chunks = of(&fixture);
        let chunk = chunks.into_iter().find(|chunk| chunk.path == "image.bin");
        chunk.unwrap().fingerprint
    };

    let first = binary('a');
    let second = binary('b');

    assert_ne!(first, second);
    assert_eq!(binary('a'), first);
}
