# Preparing a workspace

Purpose: give a task a worktree and branch of its own, started from what the integration branch is now.
Use this when: tasks that run at the same time must not share files, or a step needs the exact commit its work started from.

Nothing is prepared unless a script asks. Workflows that do not call
`vtb::workspaces` run in the project's directory, which needs no repository.
Both functions take one options map; an unknown option is `invalid`.

## `vtb::workspaces::prepare(options)`

| Option | Meaning |
| --- | --- |
| `task` | The full ID of the task whose workspace to use. The executing task when absent. |

Returns `#{ path, branch, base }` and assigns `path` as the executing task's
worktree, so later steps run there.

- The first call fetches the integration branch and makes a branch and worktree
  at its tip, both named like `vertebrae-1a2b3c4d`, beside the main checkout.
  `base` is that commit. If the fetch fails, nothing is made.
- Every later call, such as a retry, returns the same workspace and `base`. It
  fetches, rebases and resets nothing, and keeps commits and changes. A
  worktree whose directory is gone is checked out again from its branch.
- The integration branch is the one `git config vertebrae.prTarget` names in the
  checkout, else the remote's default branch.

The worktree is the whole repository, also for a project in a part of it.

## Sharing with subtasks

Subtasks that name their parent get its workspace, whoever asks first:

```rhai
vtb::workspaces::prepare(#{ task: vtb::tasks::parent(task.id).id })
```

They work on the same files, so run them one after another or on separate
files. A workspace is on one machine: prepare it in the parent's own workflow
first when subtasks may run at several locations. A subtask elsewhere is then
refused instead of getting another workspace.

## `vtb::workspaces::remove(#{})`

Removes the executing task's own worktree and branch, and clears its worktree.
Does nothing when there is none. It refuses with `invalid`, and keeps
everything, while there are

- changed or untracked files. Ignored files, such as build output, are deleted;
- commits that no remote is known to have. After a squash merge that may be all
  of them, once the remote branch is deleted and pruned.

Subtasks that shared the workspace keep its path as their worktree, and cannot
prepare another until that is cleared. Remove it only when they are done.

## Errors

| Kind | When |
| --- | --- |
| `not_found` | The project has no Git checkout here, or no such task is in it. |
| `invalid` | A worktree is assigned that was not prepared here, the branch or directory belongs to someone else, or removing would lose work. |
| `unavailable` | The integration branch could not be fetched, or Git or the `post-checkout` hook failed. Calling again goes on from there. |

Cancelling the step raises `cancelled`; a change already begun still finishes.

## Example: work in a repository if there is one

```rhai
try {
    vtb::workspaces::prepare(#{})
} catch (error) {
    if error.kind != "not_found" { throw error; }
    #{ path: (), branch: (), base: () }
}
```

## Related
[Creating and updating tasks](host-writes.md) · [Limits and cancellation](limits.md)
