# Reporting to a branch's review

Purpose: open the review of a branch from a workflow step, ask for its story, and know what fails how.
Use this when: a step opens a review, starts or updates its story, or reports code scores to it.

A project has one review per branch. Scripts and the app use the same records,
so a report shows on an open review page at once. Every function takes one
options map; an unknown option is `invalid`.

## `vtb::reviews::open(options)`

Returns the branch's review and makes it if there is none, checking the branch
out if it is nowhere.

| Option | Meaning |
| --- | --- |
| `worktree` | The checkout whose branch to review; relative to the step's working directory, which is the default. |
| `branch` | The branch to review instead. One that is only on a remote is fetched first. |
| `base` | The ref a new review compares with; the default branch when absent. An existing review keeps its own. |
| `story` | `true` starts a story if there is none, and does not wait for it. |

It returns `#{ id, branch, worktree, base, revision, story }`. `worktree` is
`()` when the branch could not be checked out. `story` is
`#{ status, stale: #{ new, changed, gone } }` with `status` one of `none`,
`writing`, `ready` or `failed`; `stale` counts the chunks the story is behind
by, all 0 while it is current.

`revision` is the branch as it was at the call, uncommitted work included. Keep
it and pass it to `report`, which [Review findings](host-review-findings.md)
covers with `findings` and `resolve`.

## `vtb::reviews::update_story(options)`

Takes `review` and `mode`: `"fit"` brings the story up to date, `"rewrite"`
writes it again. Returns `()` once that has begun, or at once when a story is
being written.

## Errors

| Kind | When |
| --- | --- |
| `invalid` | A missing or unknown option or finding field, a repeated key, lines outside the file, or a directory with no branch of this project. The message names the finding. |
| `not_found` | No such review, revision, branch or finding in this project. |
| `unavailable` | The worktree is gone, the branch could not be fetched or checked out, or the database cannot be opened. |

Cancelling the step raises `cancelled`; a change already begun still finishes.

## Example: report code scores

`omitted` and `complete` both have to say that nothing is missing before the
report may withdraw findings.

```rhai
let review = vtb::reviews::open(#{ story: true });
let scored = vtb::code::score(#{ base: review.base, min_confidence: 0.7, limit: 200 });

let result = vtb::reviews::report(#{
    review: review.id,
    revision: review.revision,
    source: "code-scores",
    complete: scored.complete && scored.omitted == 0,
    findings: scored.findings.map(|f| #{
        key: f.key,
        kind: "design",
        severity: if f.signal.band == "strong" { "medium" } else { "low" },
        title: f.signal.label,
        problem: f.meaning,
        suggested_fix: f.guidance,
        path: if f.lines == () { () } else { f.path },
        lines: f.lines,
    }),
});

#{ review: review.id, opened: result.created.len(), reopened: result.reopened.len() }
```

## Related
[Scoring a worktree's changes](host-code-score.md) · [Limits and cancellation](limits.md)
