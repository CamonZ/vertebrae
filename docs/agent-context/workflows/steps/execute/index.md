# execute

The daemon runs a deterministic Rhai script against the resolved server context
and persists its validated JSON result. Execute has no provider harness.

- [Settings](settings.md): required config, CLI script/schema flags, definition reads, and transition rules.
  Load when: creating or updating execute, version/script/context/output_schema, CLI or GUI authoring support.
- [Context bindings and output](input-output.md): strict rendering, typed bindings, immutable snapshots, and a transformation example.
  Load when: script templates, canonical namespaces, prior output, JSON types, output validation, persistence, or failures.
- [Reading tasks and artifacts](host-reads.md): `vtb::tasks` and `vtb::artifacts` reads, and a child-outcome rollup example.
  Load when: a script reads tasks, children or artifacts, rolls up child results, or uses `read_json`.
- [Creating and updating tasks](host-writes.md): `vtb::tasks::create`, `update`, `archive` and `unarchive`, and a create-children-from-a-plan example.
  Load when: a script creates child tasks, patches task fields or tags, archives tasks, or must not duplicate tasks on rerun.
- [Deleting tasks and artifacts](host-deletes.md): `vtb::tasks::delete` with or without cascade, `vtb::artifacts::delete`, refusals for running work, and a delete-children-with-their-artifacts example.
  Load when: a script deletes tasks or artifacts, cleans up what it created, or a delete is refused.
- [Editing task content and relationships](host-edits.md): sections, checklist items, code refs, parents and dependencies through `vtb::tasks`, and an add-a-checklist-once example.
  Load when: a script adds or edits sections, checks items, adds code refs, reparents tasks, or adds dependencies.
- [Writing artifacts](host-artifact-writes.md): `vtb::artifacts::put`, `put_json` and `delete` on a task or the project, provenance, and a record-progress example.
  Load when: a script publishes, replaces or deletes a named artifact, shares data through the project, or writes the same name as output persistence.
- [Sending notifications](host-notifications.md): `vtb::notifications::send` and `escape`, Markdown messages with `vtb://` task and artifact links, severities and errors, and an announce-a-report example.
  Load when: a script notifies the user, posts to the Activity panel, or links tasks or artifacts in a message.
- [Splitting a worktree's changes](host-code.md): `vtb::code::split_changes`, hunk fingerprints and `vtb::code::fnv1a64`, the options the `vtb::code` functions take, and a self-review example.
  Load when: a script needs a ticket worktree's changed units, hashes hunks or text the way the GUI does, or picks the options for any `vtb::code` call.
- [Hunk patches and hints](host-code-patches.md): `include_patches` on `vtb::code::split_changes`, byte-bounded hunk patches, `cut_short` and classifier hints.
  Load when: a script hands hunk diffs or classifier hints to an agent, or bounds patch text for a prompt.
- [Scoring a worktree's changes](host-code-score.md): `vtb::code::score`, the shared `code-scores` artifact, heuristic findings and the `unavailable` error.
  Load when: a script reviews a ticket worktree with code-score findings, or `score` raises `unavailable`.
- [Reporting to a branch's review](host-reviews.md): `vtb::reviews::open` and `update_story`, errors, and a code scores example.
  Load when: a script opens a review of a branch, starts or updates its story, or `vtb::reviews` raises an error.
- [Review findings](host-review-findings.md): `vtb::reviews::report`, `findings` and `resolve`, finding fields, keys that last, and repeated or complete reports.
  Load when: a script reports, reads or closes findings on a review.
- [Preparing a workspace](host-workspaces.md): `vtb::workspaces::prepare` and `remove`, a worktree and branch per task from the integration branch's current tip, retries, subtasks that share one, and refusals.
  Load when: tasks of a workflow must not share files, a step needs a fresh worktree or its base commit, or a worktree is cleaned up.
- [Regex and time helpers](regex-time.md): bounded regex matching, capture/replacement, supported ISO 8601 timestamps, and millisecond arithmetic.
  Load when: scripts need regex matching, timestamp parsing, formatting, comparison or arithmetic.
- [JSON and text helpers](json-text.md): `vtb::json::validate` against a JSON Schema, `vtb::json::extract` from raw or fenced JSON, and `vtb::text::truncate_bytes`.
  Load when: a script validates a value or an agent's answer against a schema, parses JSON out of prose, or cuts text to a byte budget.
- [Limits and cancellation](limits.md): daemon-wide capacity settings, unbounded evaluation, cancellation, host-call errors, and command execution (`vtb::cmd`) permissions.
  Load when: script limits, overflow, cancellation, isolation, running commands from a script, or provider requirements.
