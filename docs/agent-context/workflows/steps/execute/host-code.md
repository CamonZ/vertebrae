# Splitting a worktree's changes

Purpose: give a workflow the same view of a ticket worktree's changes that the GUI's Changes view has, without shelling out or an LLM step.
Use this when: a self-review, story or review step needs the units a branch changes, or quick heuristic signals about them before deciding what to look at closely.

`split_changes` and `score` take one options map and read the worktree's
whole branch: the working tree, uncommitted edits included, against its merge
base with the default branch.

| Option | Meaning |
| --- | --- |
| `worktree` | The worktree root; relative to the step's working directory, which is the default. It must be a git worktree root. |
| `ticket` | The ticket's full ID or 8-character short ID. Defaults to the ticket a `vertebrae-<short id>` worktree directory names. |
| `base` | A ref to read the branch against instead of the default branch. |
| `paths` | Repository-relative paths or directories to keep, such as `["crates/daemon"]`; every path when absent. A path matches itself and everything under it. |
| `min_confidence` | `score` only: the lowest signal confidence returned, 0 to 1. Defaults to 0.5, where signals fire. |
| `limit` | `score` only: the most findings returned, 1 to 200. Defaults to 20. |
| `include_patches` | `split_changes` only: `true` adds each hunk's patch text and classifier hints. Defaults to `false`. |
| `max_patch_bytes` | `split_changes` only, with `include_patches: true`: the most bytes of each hunk's patch returned, 1 to 65536. Defaults to 8000. |

Any other key, a worktree that does not exist or is not a worktree root, a path
that is absolute or has empty, `.` or `..` segments, an out-of-range number,
and `max_patch_bytes` without `include_patches: true` are `invalid`.

## `vtb::code::split_changes(options)`

Returns `#{ base, target, working_tree, files }`. Each file is
`#{ path, old_path, status, units }`, where `status` is `added`, `modified`,
`deleted` or `renamed`. A file that could not be cut has no units and an
`error`. Each unit is `#{ kind, lines: #{ start, end }, key, declarations }`
with `kind` one of `hunk`, `diff`, `block`, `function` or `file`. A hunk also
has `hunk`, its walk identity `path#newStart:oldStart`, and `fingerprint`, the
hash of its content that the GUI's hunk walk re-anchors on, and `declarations`
names the declarations it touches, such as `function modified run`. Other
units have no `fingerprint`.

Hunk keys depend on the ticket's title, so a split resolves the ticket the
same way `score` does. Without one it uses an empty title, as the GUI does when
no ticket is selected. It needs neither the scorer nor the model.

With `include_patches: true` hunk units also carry their byte-bounded patch
text and classifier hints; see [Hunk patches and hints](host-code-patches.md).

## `vtb::code::fnv1a64(text)`

Returns `text`'s 64-bit FNV-1a digest as 16 lowercase hex digits, hashed over
UTF-16 code units exactly as the GUI hashes, so a digest made in a script
matches one made in the GUI. A hunk's `fingerprint` is
`vtb::code::fnv1a64(path + "\n" + changed)`, where `changed` joins its added
and deleted lines with `\n`, each one prefixed with `+` or `-`; context lines
are left out. Read `fingerprint` from `split_changes` instead of rebuilding it
from a diff. Anything but a string is `invalid`. It is a local identity, not a
security hash.

## Scoring

[Scoring a worktree's changes](host-code-score.md) covers `vtb::code::score`:
what it returns, the shared `code-scores` artifact, how to hand findings to an
agent, and when it is `unavailable`.

## Example: self-review the branch's riskiest changes

```rhai
let review = #{ findings: [], note: () };

try {
    let scored = vtb::code::score(#{ min_confidence: 0.7, limit: 10 });
    review.findings = scored.findings;
    review.note = scored.preamble;
} catch (error) {
    if error.kind != "unavailable" { throw error; }
    review.note = `Scoring skipped: ${error.message}`;
}

review.units = vtb::code::split_changes(#{}).files
    .map(|file| #{ path: file.path, hunks: file.units.filter(|unit| unit.kind == "hunk").len() });

review
```
