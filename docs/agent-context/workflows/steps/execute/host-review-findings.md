# Review findings

Purpose: report findings to a branch's review from a workflow step, read them back and close them.
Use this when: a review step should leave its findings on the review page, look at what is open, or close what it fixed.

[Reporting to a branch's review](host-reviews.md) opens the review, lists the
errors and has a code scores example.

## `vtb::reviews::report(options)`

Takes `review` (its `id`), `source` (your name for whoever reports, such as
`"code-scores"`), `revision`, `findings`, and `complete` (default `false`). It
is stored as a whole or not at all, and returns the keys of what it did:
`#{ created, updated, reopened, kept_dismissed, withdrawn }`.

`revision` is the one the script read. The branch may have moved since: the
findings are placed on the code as it is now. A replaced revision is kept for
two hours.

| Finding field | Meaning |
| --- | --- |
| `key` | Required. Your own name for the problem, the same on every run. |
| `kind` | Required: `behaviour`, `missing_test`, `design` or `other`. |
| `severity` | Required: `high`, `medium` or `low`. |
| `title`, `problem` | Required text. |
| `suggested_fix`, `evidence` | Optional text. |
| `path`, `lines` | The file and `#{ start, end }` in `revision`. Leave both out, or `()`, for the whole change. |

Reporting a key again updates its finding and never doubles it. A fixed or
withdrawn one opens again. One a person dismissed stays dismissed until its
code changes. With `complete: true`, this source's open findings that are not
in the report are withdrawn; other sources' never are. Say `complete` only when
nothing was left out.

Do not put a line number in a key: code moving above it would make a new
finding. Name the declaration instead.

## `vtb::reviews::findings(options)`

Takes `review`, and optionally `source` and `status` (`open`, `fixed`,
`dismissed` or `withdrawn`) to keep only those. Returns an array, worst first,
of the reported fields plus `source`, `run` (the step execution that last
reported it), `revision`, `status`, `closed_by`, `note` (what was said when it
was fixed or dismissed), `placement` and `line`. `placement` is `in_place`,
`changed`, `gone` or `whole_change`; `line` is where it is now, `()` for the
last two.

## `vtb::reviews::resolve(options)`

Takes `review`, `source`, `key` and an optional `note`, and marks that finding
fixed. One that is closed already stays as it is. Returns `()`.
