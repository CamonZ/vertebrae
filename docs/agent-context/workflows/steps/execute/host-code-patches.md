# Hunk patches and hints

Purpose: hand an agent the text of a branch's hunks, bounded, with the classifier hints the GUI gives a review story.
Use this when: a review or story step needs hunk diffs or hints without shelling out to `git diff` or re-parsing patches.

`vtb::code::split_changes` takes the options in
[Splitting a worktree's changes](host-code.md), including `include_patches`
and `max_patch_bytes`.

By default a split returns no file contents or hunk text. With
`include_patches: true`, every hunk unit also has:

- `patch`: the hunk as the GUI's walk cuts it, from its `@@` header through
  its rows (a new file's piece is its own one-hunk patch), cut to at most
  `max_patch_bytes` bytes without splitting a UTF-8 character.
- `cut_short`: `true` when `patch` is shorter than the hunk.
- `hints`: the classifier hints the GUI gives a review story for this hunk,
  such as `hunk_doing=plumbing, s5_2_shared_global_state`, read from the
  ticket's `code-scores` artifact for the units this split cut; `()` when the
  split has no ticket, the artifact is missing or from another model, or none
  of the hunk's units fire.

Other unit kinds never carry these keys, so read them only from units whose
`kind` is `hunk`. Run `vtb::code::score` first for hints that cover every
unit; a split never scores. Reading the artifact is the only extra request
`include_patches` makes.

```rhai
let split = vtb::code::split_changes(#{ include_patches: true, max_patch_bytes: 4000 });

split.files.map(|file| #{
    path: file.path,
    hunks: file.units
        .filter(|unit| unit.kind == "hunk")
        .map(|unit| #{ hunk: unit.hunk, patch: unit.patch, cut_short: unit.cut_short, hints: unit.hints }),
})
```

## Related

[Splitting a worktree's changes](host-code.md) · [Scoring a worktree's changes](host-code-score.md) ·
[JSON and text helpers](json-text.md)
