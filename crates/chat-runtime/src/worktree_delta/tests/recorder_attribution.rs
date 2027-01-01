//! Attribution property of the live recorder: whenever a provider runs a tool
//! relative to its announcement, and whatever the pauses between tools, each
//! tool's annotation holds exactly the file that tool wrote.

use hegel::generators as gs;
use hegel::{HealthCheck, TestCase};

use super::*;

/// When a tool writes its file, relative to its announcement.
#[derive(Debug, Clone, Copy)]
enum Write {
    /// Before the recorder handled the announcement, and done at once.
    Racing,
    AfterBaseline,
}

/// What the recorder is doing when the next tool is announced.
#[derive(Debug, Clone, Copy)]
enum Meanwhile {
    Settling,
    Confirming,
    Nothing,
    /// A late report of the last tool's file makes it read the worktree.
    Refreshing,
    /// It has read an edit that no tool made.
    AfterHandEdit,
}

#[hegel::test(test_cases = 30, suppress_health_check = [HealthCheck::TooSlow])]
fn each_tool_is_attributed_exactly_the_file_it_wrote(tc: TestCase) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let writes = gs::sampled_from(vec![Write::Racing, Write::AfterBaseline]);
    let pauses = gs::sampled_from(vec![
        Meanwhile::Settling,
        Meanwhile::Confirming,
        Meanwhile::Nothing,
        Meanwhile::Refreshing,
        Meanwhile::AfterHandEdit,
    ]);
    let plan = tc.draw(
        gs::vecs(gs::tuples!(writes, pauses))
            .min_size(1)
            .max_size(5),
    );

    runtime.block_on(async {
        let (_repo, worktree) = repo();
        let (_annotations, store) = store();
        let (session, reports) = Session::reported(&worktree, store, fast_config());
        let gate = session.tap.gate();
        gate.watching().await;

        for (index, (when, meanwhile)) in plan.iter().enumerate() {
            let (id, file) = (format!("toolu_{index}"), format!("f{index}.txt"));
            session.root(tool_call(&id, "Edit")).await;
            if let Write::AfterBaseline = when {
                gate.caught_up().await;
            }
            write(&worktree, &file, format!("content {index}\n"));
            session.root(tool_output(&id)).await;

            match meanwhile {
                Meanwhile::Settling => gate.reached(Phase::Settling).await,
                Meanwhile::Confirming => gate.reached(Phase::Confirming).await,
                Meanwhile::Nothing => gate.caught_up().await,
                Meanwhile::Refreshing => {
                    gate.caught_up().await;
                    reports.changed(&file).await;
                    gate.until("refreshing", |now| now.phase == Phase::Refreshing)
                        .await;
                }
                Meanwhile::AfterHandEdit => {
                    gate.caught_up().await;
                    let edit = format!("by-hand-{index}.txt");
                    write(&worktree, &edit, "no tool wrote this\n");
                    reports.changed(&edit).await;
                    gate.idle("aware of the edit", |idle| idle.files.contains_key(&edit))
                        .await;
                }
            }
        }

        gate.caught_up().await;
        let attributed: Vec<_> = session
            .annotations()
            .into_iter()
            .map(|(id, annotation)| (id, paths(&annotation.payload)))
            .collect();
        let written: Vec<_> = (0..plan.len())
            .map(|index| (format!("toolu_{index}"), vec![format!("f{index}.txt")]))
            .collect();
        assert_eq!(attributed, written);
    });
}

/// Hold patch computation until after the next writer has changed both a dirty
/// path and a path that reverted to HEAD. No scheduler/timing assumption is
/// needed: the channel is the end-capture/next-write barrier.
#[test]
fn captured_end_excludes_later_writes_even_when_a_path_reverted_to_head() {
    let (_repo, root) = repo();
    let limits = git::Limits::default();
    write(&root, "edit.txt", "dirty before\n");
    let start = git::snapshot(&root, &limits, "main").unwrap();

    write(&root, "edit.txt", numbered(10));
    write(&root, "new.txt", "first tool\n");
    let end = git::snapshot(&root, &limits, "main").unwrap();

    let (resume, wait) = std::sync::mpsc::sync_channel(0);
    let worker_root = root.clone();
    let worker = std::thread::spawn(move || {
        wait.recv().unwrap();
        delta::compute(&worker_root, &start, &end, &limits).unwrap()
    });

    write(&root, "edit.txt", "later edit\n");
    write(&root, "new.txt", "next tool\n");
    resume.send(()).unwrap();
    let delta = worker.join().unwrap();

    assert!(delta.patch.contains("-dirty before"));
    assert!(delta.patch.contains("+line 1"));
    assert!(delta.patch.contains("+first tool"));
    assert!(!delta.patch.contains("later edit"));
    assert!(!delta.patch.contains("next tool"));
}
