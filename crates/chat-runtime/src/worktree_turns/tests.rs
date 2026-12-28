use hegel::generators as gs;

use super::*;

struct Asked {
    kind: Kind,
    path: PathBuf,
    hold: Result<WorktreeHold, Place>,
}

impl Asked {
    fn holds(&self) -> bool {
        self.hold.is_ok()
    }
}

/// Whatever comes, goes and gives up: an edit has its worktree to itself, only
/// who must waits, and nobody passes an edit that came before.
#[hegel::test]
fn an_edit_never_shares_its_worktree_and_nobody_waits_for_nothing(tc: hegel::TestCase) {
    let turns = WorktreeTurns::default();
    let mut asked: Vec<Asked> = Vec::new();

    for _ in 0..tc.draw(gs::integers::<usize>().max_value(30)) {
        if asked.is_empty() || tc.draw(gs::booleans()) {
            let kind = tc.draw(gs::sampled_from(&[Kind::Chat, Kind::Edit][..]));
            let path = PathBuf::from(tc.draw(gs::sampled_from(&["/a", "/b"][..])));
            let hold = turns.ask(&path, kind);
            asked.push(Asked { kind, path, hold });
        } else {
            let over = tc.draw(gs::integers::<usize>().max_value(asked.len() - 1));
            drop(asked.remove(over));
        }
        for one in &mut asked {
            if let Err(place) = &mut one.hold {
                if let Ok(hold) = place.hold.try_recv() {
                    one.hold = Ok(hold);
                }
            }
        }

        for path in ["/a", "/b"].map(Path::new) {
            let here: Vec<_> = asked.iter().filter(|one| one.path == path).collect();
            let holding: Vec<_> = here.iter().filter(|one| one.holds()).collect();
            if holding.iter().any(|one| one.kind == Kind::Edit) {
                assert_eq!(holding.len(), 1);
            }
            let Some(first) = here.iter().position(|one| !one.holds()) else {
                continue;
            };
            assert!(here[first..].iter().all(|one| !one.holds()));
            assert!(
                holding.iter().any(|held| held.kind == Kind::Edit)
                    || (here[first].kind == Kind::Edit && !holding.is_empty())
            );
        }
    }

    drop(asked);
    assert!(turns.lock().is_empty());
}

#[tokio::test]
async fn a_chat_that_moves_to_another_worktree_keeps_edits_out_of_both() {
    let turns = WorktreeTurns::default();
    let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let [here, there] = dirs.each_ref().map(tempfile::TempDir::path);
    let chat = ChatTurns::new(turns.clone(), here.to_str());

    chat.begin(&mut || panic!("nobody else is here")).await;
    assert!(turns.try_edit(here).is_none());
    drop(turns.try_edit(there).unwrap());

    chat.work_in(Some(there.to_owned()));
    assert!(turns.try_edit(there).is_none());
    chat.end();
    drop(turns.try_edit(here).unwrap());
    let edit = turns.try_edit(there).unwrap();

    let mut waited = false;
    {
        let mut waits = || waited = true;
        let next = chat.begin(&mut waits);
        tokio::pin!(next);
        assert!(futures::poll!(&mut next).is_pending());
        drop(edit);
        next.await;
    }
    assert!(waited);
    assert!(turns.try_edit(here).is_none());
}

#[test]
fn a_directory_in_a_worktree_is_that_worktree() {
    let dir = tempfile::tempdir().unwrap();
    git2::Repository::init(dir.path()).unwrap();
    let inner = dir.path().join("crates/a");
    std::fs::create_dir_all(&inner).unwrap();
    let turns = WorktreeTurns::default();

    let edit = turns.try_edit(&inner).unwrap();

    assert!(turns.try_edit(dir.path()).is_none());
    drop(edit);
}
