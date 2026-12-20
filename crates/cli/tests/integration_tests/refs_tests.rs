use super::mock::mock_services;
use super::{add_section, create_task};
use vertebrae_cli::commands::criterion_ref::CriterionRefCommand;
use vertebrae_cli::commands::r#ref::RefCommand;
use vertebrae_cli::commands::refs::RefsCommand;
use vertebrae_cli::commands::unref::UnrefCommand;
use vertebrae_core::SectionType;

#[tokio::test]
async fn refs_and_unref_full_lifecycle_sorting_and_errors() {
    let services = mock_services();
    let task_id = create_task(&services, "Code Refs Task").await;

    let empty = RefsCommand {
        id: task_id.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(empty.refs.is_empty());
    assert_eq!(empty.to_string(), "No code references defined");

    for (spec, name, desc) in [
        ("src/z.rs:L50", Some("z_fn"), Some("last file")),
        ("src/a.rs:L30-40", Some("a_late"), None),
        ("src/a.rs:L10", Some("a_early"), Some("first")),
        ("src/plain.rs", None, None),
    ] {
        RefCommand {
            id: task_id.clone(),
            file_spec: spec.into(),
            name: name.map(str::to_string),
            description: desc.map(str::to_string),
        }
        .execute(&services)
        .await
        .unwrap();
    }

    let listed = RefsCommand {
        id: task_id.to_uppercase(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(listed.title, "Code Refs Task");
    assert_eq!(listed.refs.len(), 4);
    assert_eq!(listed.refs[0].path, "src/a.rs");
    assert_eq!(listed.refs[0].line_start, Some(10));
    assert_eq!(listed.refs[1].line_start, Some(30));
    assert_eq!(listed.refs[3].path, "src/z.rs");
    let rendered = listed.to_string();
    assert!(
        rendered.contains("L30-40") && rendered.contains("L10") && rendered.contains("a_early")
    );

    let rm_a = UnrefCommand {
        id: task_id.to_uppercase(),
        file: Some("src/a.rs".into()),
        all: false,
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(rm_a.removed_count, 2);

    let rm_none = UnrefCommand {
        id: task_id.clone(),
        file: Some("src/nonexistent.rs".into()),
        all: false,
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(rm_none.removed_count, 0);

    let rm_all = UnrefCommand {
        id: task_id.clone(),
        file: None,
        all: true,
    }
    .execute(&services)
    .await
    .unwrap();
    assert_eq!(rm_all.removed_count, 2);
    assert!(
        RefsCommand {
            id: task_id.clone()
        }
        .execute(&services)
        .await
        .unwrap()
        .refs
        .is_empty()
    );

    let missing = vertebrae_core::fixture_id("missing");
    assert!(
        RefsCommand {
            id: missing.clone()
        }
        .execute(&services)
        .await
        .is_err()
    );
    assert!(
        UnrefCommand {
            id: missing.clone(),
            file: Some("a.rs".into()),
            all: false
        }
        .execute(&services)
        .await
        .is_err()
    );
    assert!(
        UnrefCommand {
            id: missing,
            file: None,
            all: true
        }
        .execute(&services)
        .await
        .is_err()
    );
}

#[tokio::test]
async fn criterion_ref_binds_file_line_range_and_validates_bounds() {
    let services = mock_services();
    let task_id = create_task(&services, "Criteria Task").await;

    assert!(
        CriterionRefCommand {
            id: task_id.clone(),
            index: 1,
            file_spec: "src/lib.rs:1".into(),
            name: None,
            description: None,
        }
        .execute(&services)
        .await
        .is_err()
    );

    add_section(&services, &task_id, SectionType::Goal, "Goal").await;
    add_section(
        &services,
        &task_id,
        SectionType::TestingCriterion,
        "First criterion",
    )
    .await;
    add_section(
        &services,
        &task_id,
        SectionType::TestingCriterion,
        "Second criterion",
    )
    .await;

    for (index, spec, expected) in [
        (1, "src/a.rs:10", "src/a.rs:10"),
        (1, "src/b.rs:5-15", "src/b.rs:5-15"),
        (2, "src/c.rs", "src/c.rs"),
    ] {
        let res = CriterionRefCommand {
            id: task_id.to_uppercase(),
            index,
            file_spec: spec.into(),
            name: Some("test".into()),
            description: None,
        }
        .execute(&services)
        .await
        .unwrap();
        assert!(res.to_string().contains(expected));
    }

    for (id, index, spec) in [
        (task_id.clone(), 0, "src/a.rs:L1"),
        (task_id.clone(), 9, "src/a.rs:L1"),
        (task_id.clone(), 1, "src/a.rs:L20-10"),
        (task_id.clone(), 1, "src/a.rs:Labc"),
        (task_id.clone(), 1, ""),
        (task_id.clone(), 1, ":L10"),
        (vertebrae_core::fixture_id("missing"), 1, "src/a.rs:L1"),
    ] {
        assert!(
            CriterionRefCommand {
                id,
                index,
                file_spec: spec.into(),
                name: None,
                description: None,
            }
            .execute(&services)
            .await
            .is_err(),
            "expected error for index={index} spec={spec:?}"
        );
    }
}
