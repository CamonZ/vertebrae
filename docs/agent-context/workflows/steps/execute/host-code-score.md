# Scoring a worktree's changes

Purpose: score a ticket worktree's units the way the GUI does and return the signals that fire as heuristic review findings.
Use this when: a self-review or review step wants quick signals about a branch, or a `vtb::code::score` call raised `unavailable`.

`score` takes the options [Splitting a worktree's changes](host-code.md) lists,
including `min_confidence` and `limit`.

## `vtb::code::score(options)`

Scores the units against the ticket's `code-scores` artifact, the one the GUI
reads and writes. Units whose key the artifact already holds are not scored
again; only the rest go to the local scorer, at background priority so a
person waiting in the GUI goes first. When every unit is scored, the artifact
is replaced. Otherwise it is kept and the result has `complete: false`.

It returns `#{ ticket, complete, preamble, findings, omitted }`. `omitted`
counts the findings past `limit`. Each finding is
`#{ key, path, kind, lines, unit_key, signal, meaning, verify, guidance }`, plus
`hunk` for a hunk, where `signal` is `#{ id, head, label, confidence, band }`
and `band` is `moderate` or `strong`. `key` names the finding by its signal,
file and function, such as `aposd_fn/<signal>:src/lib.rs:Store > open`. It has
no line number, so it stays the same when code above the function moves; use it
to [report findings to a review](host-reviews.md). Functions of the same name
in one file are numbered in order. `lines` is `()` for a file the branch
deletes or empties. `unit_key` is the scored unit's `key`,
the same one `split_changes` returns and the `code-scores` artifact stores its
scores under. It changes when the unit's scored input does, so key cached
per-unit work by it. Findings are ordered by band, then by the importance
of the hunk they overlap, then by confidence. No probabilities beyond the
signal's confidence and no file contents are returned.

Findings are heuristics. Put `preamble` in front of them when you hand them to
an agent, check each one against the surrounding code with its `verify`
questions, and drop it when the code does not bear it out. `guidance` says how
to fix a real one; it is not a mandatory edit.

The artifact is replaced as a whole. When a GUI run and a workflow run score
the same ticket at once, the run that finishes last wins. Units the winner did
not score are scored again next time.

## Errors

`score` is `unavailable` when it cannot score at all. Nothing is submitted, the
artifact is unchanged and no findings are returned. The message names the
cause:

- The local scorer is not installed. Enable the local scorer component in the
  Vertebrae app's install flow. The daemon only runs the copy the app installs
  in its data directory's `bin`.
- No code-scoring model is installed. Download it from the Vertebrae app.
- The running scorer speaks another protocol version or scores with another
  model. Update the app so the daemon and scorer match.

`split_changes` keeps working in every one of these cases. A scorer that
cannot be reached for some units gives an incomplete run, not an error.
Cancelling the step hangs up on the scorer, which cancels the job, and the call
raises `cancelled`.
