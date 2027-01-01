# GUI acceptance migration: coverage and performance audit

Audit date: 2026-12-28. Compares the 117 scenarios registered in the
[GUI migration audit](vtb://artifact/927d53c3-8c31-4b8b-b29c-41601cf70621) at
`c59a327b` with `94abfc61`, after all migration tickets under VTB-2472 merged.
This is a dated record. [Testing](testing.md) is the maintained guide to which
suite owns what.

## Result

- 76 of the original 117 scenarios remain, 3 below the target of 79. No new
  scenario was added, so 76 is also the total.
- App starts in CI fell from 123 to 81, and GUI scenario time by 29%. In matched
  local runs the net saving, after replacement cost, is about 242 s.
- Every removed scenario has a passing replacement. One replacement is partial
  (row 91), and one *kept* scenario has never run to its end (row 7).

## Counts

| Revision | Scenarios | Change |
|---|---:|---|
| `c59a327b` | 117 | Original register |
| `09ff0ca2` | 108 | 9 removed: 2 by VTB-2486, 6 by VTB-2485, 1 by VTB-2479 |
| `94abfc61` | 76 | 32 removed against the target of 29 |

The 76 are 70 scenarios with their original name and 6 with a new one. Tickets
renamed or merged rows 8, 112 and 113. Commit `91cfcd03` (e6ecb293), which
removed the Changes panel and is not part of this epic, renamed rows 81, 83 and
94. It removed no scenario and no saving is attributed to it.

| Ticket | Owned at `09ff0ca2` | Target | Removed | Left |
|---|---:|---:|---:|---:|
| VTB-2482 realtime | 19 | 10 | 13 | 6 |
| VTB-2480 run logs | 4 | 2 | 2 | 2 |
| VTB-2477 review sync | 3 | 2 | 2 | 1 |
| VTB-2483 workflow editor | 8 | 3 | 3 | 5 |
| VTB-2481 gates | 9 | 4 | 4 | 5 |
| VTB-2484 fleet and projects | 4 | 2 | 2 | 2 |
| VTB-2476 Git anchors | 2 | 2 | 2 | 0 |
| VTB-2509 merged follow-up | 14 | 4 | 4 | 10 |
| **Total** | **63** | **29** | **32** | **31** |

All eight targets are met. VTB-2481 states 10 owned scenarios but lists 9 rows;
its three files held 12, including rows 20, 23 and 26, which it does not own.

Counted once despite two claims:

- Rows 93 and 95 belong to VTB-2477. VTB-2489 only adds model conformance.
- Rows 79, 84, 85 and 91 belong to VTB-2509. VTB-2478 removed assertions only.
- Row 9 is a merge into row 8, which VTB-2484's criteria ask for. The merged
  journey has 20 steps, against 38 in the two it replaces.

VTB-2478, VTB-2487, VTB-2488 and VTB-2489 removed no GUI scenario.

## Measurements

### Full suite in CI

Shards of the Acceptance Tests workflow, which did not change between
these revisions. All GUI shards ran on GitHub-hosted `ubuntu-latest`. The Colima
job (one scenario throughout) is separate and excluded. App starts are counted
from the app's start line in the shard logs.

| Mean per run | `c59a327b` set (5 runs) | `09ff0ca2` set (3 runs) | `94abfc61` set (2 runs) |
|---|---:|---:|---:|
| Scenarios run | 116 | 107 | 75 |
| App starts, the same in every run | 123 | 114 | 81 |
| GUI scenario phase, all shards | 1620 s (1475-1744) | 1476 s (1464-1494) | 1150 s (1125-1175) |
| Slowest GUI shard, suite phase | 262 s (227-296) | 247 s (231-262) | 213 s (197-229) |
| Slowest GUI shard, whole job | 340 s (296-371) | 326 s (305-345) | 286 s (262-310) |
| Daemon scenario phase, all shards | 522 s (445-607) | 410 s (384-434) | 509 s (478-541) |
| Daemon scenarios, expanded | 268 | 289 | 327 |
| GUI and daemon together | 2141 s | 1886 s | 1659 s |

Runs, oldest set first: 52153019053, 52154081481, 52155262346, 52155915157,
52161007523; 52174646515, 52177581308, 52183395523; 52259717144, 52262256148.

What this supports:

- The GUI saving is measured and comes from the changed scenarios. The 62
  scenarios with an unchanged name took 840 s before and 859 s after; all others
  fell from 594 s to 100 s.
- The slowest shard is faster on average, but the ranges touch. Its size also
  depends on shard weights that still describe removed scenarios (VTB-2519,
  VTB-2504).
- The daemon total cannot show the replacement cost: two of its six shards run
  on the home-lab pool, and runs with the same scenarios differ by up to 162 s.
  All 59 added daemon scenarios are replacements or driver checks. Their cost is
  measured below.
- Product code changed between the sets, so this compares revisions, not the
  scenario edits alone. The matched runs below and in each ticket isolate those.

### Matched local runs

The 28 features whose scenario list changed, run from prebuilt bundles of
`c59a327b` and `94abfc61` in one Colima VM (10 CPUs, 14 GB, arm64). Each run used
three concurrent lanes, in the order before, after, after, before.

| | Before, runs 1 and 2 | After, runs 1 and 2 |
|---|---|---|
| Scenarios | 77 (76 passed, 1 skipped a step) | 36 passed |
| App starts | 80, 80 | 38, 38 |
| GUI scenario phase, all lanes | 616.4 s, 605.1 s | 318.1 s, 315.5 s |
| Slowest lane | 208.4 s, 204.2 s | 109.8 s, 108.2 s |
| 12 new daemon features, 59 scenarios | - | 50.5 s, 51.2 s |
| Vitest files listed below | 185 tests: 5.5, 4.5, 4.4 s | 203 tests: 6.0, 5.8, 6.0 s |

GUI time falls by 294 s. The replacements add 51 s of daemon and about 1 s of
Vitest time, so the net saving is about 242 s of summed test time. Builds,
backend startup and seeding are excluded.

The daemon image has no `tauri-driver`, WebKitWebDriver, Xvfb, browser, Bun or
Node, and no WebKit library. All 59 scenarios pass in it, so the driver is
headless.

Commands, with `<bundle>` from `--build-only` and features in
`VTB_ACCEPTANCE_FEATURE_GLOB`:

```bash
python3 scripts/acceptance.py daemon --prebuilt <bundle>  # fleet_lifecycle, human_input_gate, local_api, local_chat, local_chat_titles, project_initialization, realtime_changes, review_anchors, review_discussions, review_sync, run_logs, workflow_editor
python3 scripts/acceptance.py gui --prebuilt <bundle>     # the changed features, split over three clones
CI=1 bunx vitest run --maxWorkers=6 <files>               # the Vitest files named in the register, plus chat/model, query/model and the files that lost tests
```

Failures along the way were environmental: the first `94abfc61` GUI build filled
the VM disk and left a truncated archive, and one daemon repeat was refused
because the previous run's mock files changed the checkout fingerprint. Both
passed after a cleanup. No scenario failed.

### Matched runs recorded by each ticket

Same VM, same features, warm caches. Net is the GUI saving less the added daemon
and Vitest time. Figures come from each ticket's `v2_implementation` artifact.

| Ticket | Pairs | App starts | GUI scenario time | Replacement | Net |
|---|---:|---|---|---|---|
| VTB-2486 | 1 | 6 to 4 | 69.9 to 44.8 s | Vitest, not timed | Not established: one run |
| VTB-2485 | 2 | 8 to 2, derived from scenarios | 34.6-64.1 to 9.6-12.4 s | Vitest, about 7 s | About 30 s, busy host |
| VTB-2479 | 2 | 4 to 3 | 49-52 to 34-37 s (whole phase) | 10.1 s with the driver feature | About 5 s |
| VTB-2478 | 1 to 2 | 4 to 4, sessions | 193 to 236-276 s | 9.5 s with the driver feature | None. Claims no saving |
| VTB-2482 | 2 | 23 to 10 | 92.8 to 40.5 s | 7.8 s | About 44.5 s |
| VTB-2480 | 4 | 4 to 2 | 31.8 to 17.3 s, medians | About 5 s | About 9.5 s |
| VTB-2477 | 3 | 7 to 2 | 26.3 to 12.9 s | 18.1 s | **5 s slower** |
| VTB-2483 | 5 | 11 to 8 | 73 to 63 s, ranges overlap | About 10 s | Break-even |
| VTB-2481 | 3 | 12 to 8 | 89.6 to 67.7 s, medians | 8.6-13 s | 9-13 s |
| VTB-2484 | 4 | 4 to 2 | 18.9 to 10.6 s, medians | 1.9 s plus Vitest | About 6.5 s |
| VTB-2476 | 3 | 7 to 5 | 49.5 to 38.2 s, medians | 1.1 s | About 10 s |
| VTB-2509 | 3 | 17 to 12 | 131.9 to 91.9 s, medians | About 1 s; daemon feature already existed | About 39 s |

These cannot be added up: hosts and load differed, and shared features were
measured by more than one ticket.

Not measured: runner cost in money, flake rate, and the time of each daemon
replacement alone in CI, where the daemon suite records no scenario timings.

## Findings

1. **Row 7 has never passed in full.** In all ten CI runs above,
   `assistant_text_comments.feature` stops at line 55. "And I type" follows a
   `Then`, matches no `Then` step, and is skipped, so its last seven steps never
   run. The runner still exits 0. Unrun: sending a pending comment together with
   a typed follow-up. `assistantTextComments.test.ts` and `SentComments.test.tsx`
   cover formatting and display of that message, not the composer. This predates
   the epic. Owner: VTB-2532, which should reword the step and reject skips.
2. The same fault skipped the unregister part of row 8 until VTB-2484 fixed it,
   so 2 of the 117 original scenarios never passed in full. The daemon suite had no skip
   in any of the ten runs, but its runner accepts them too (VTB-2518).
3. Run 52259717144 first failed on GUI shard 6. Row 17 could not open the app:
   `Session terminated without a reply`. The retry passed. No ticket covers it,
   and the cause is unknown.
4. The Resolve click failed once each during VTB-2479 and VTB-2481 and passed on
   repeats. The cause is unknown (VTB-2511). Rows 2 and 20 depend on it.
5. VTB-2522 and VTB-2535 describe the same defect: a restarted daemon with a
   lost catalog cache recovers only on a reconnect or a request. Row 93 sent that
   request explicitly too, so no coverage was lost.

## Gaps

No removed assertion lacks a check of its rule. These boundaries are no longer
crossed in a real browser, or are outside a model:

| Boundary | What still covers it | Owner |
|---|---|---|
| Recorded patch and its unasked discussion drawn after an app restart (row 91) | Daemon restart, replay and component tests separately, with a mocked diff viewer. Rows 80 and 90 restart the app with a file | VTB-2509, accepted there |
| Route menu, provider dropdown and factory clearing in the webview (rows 59, 111, 116) | Vitest only | VTB-2483, accepted there |
| New Kanban column and open workflow panel updating live (rows 31, 71, 72) | Vitest and daemon events. Other journeys prove delivery to the board and to a step panel | VTB-2482, accepted there |
| Codex gate chat and Claude run streaming (rows 27, 75) | The other provider runs in the browser; both run in the daemon suite | VTB-2481, VTB-2480 |
| Order of stored streaming records | `check_stream` sorts before comparing. The paging scenario checks order | VTB-2520 |
| Model: an event older than a pipeline summary is counted twice until the next read | A test and fixture record the fault. Needs a revision from Sacrum | VTB-2505 |
| Model: gate status after waiting for a busy chat | Read from the code, unverified | VTB-2502 |
| Model: several daemons editing one row, and a crash combined with cache loss | Outside the catalog outbox model. Row 93's daemon scenario covers one cache loss | VTB-2489 |

## Unit and integration tests

A scan of every commit from `c59a327b` to `94abfc61` finds 14 unit tests removed
by migration tickets and one renamed. No integration test, daemon scenario or CLI
scenario was removed.

| Ticket | Removed | Replacement |
|---|---|---|
| VTB-2486 | 2 run grouping examples and 1 property | 2 hierarchy properties and the toggle property, with an independent oracle |
| VTB-2485 | 3 `CommandPalette` examples | ⌘K, Tasks and Board, and palette item properties |
| VTB-2488 | 2 replay and reducer examples; 1 renamed and extended | `StreamFinal` traces and generated property |
| VTB-2487 | 3 cache ordering examples | `overtaken-read`, `background-changes-during-first-read` and `project-switch` schedules |
| VTB-2489 | 3 delivery and recovery examples | Ordering oracle and `outbox_conformance` tests |

The conformance tests run production code, and each model keeps violating traces
that must be rejected. The other test removals in this range belong to commits
outside the epic: `91cfcd03` with the Changes panel, and `d6528020`.

Overlap kept on purpose: fleet dialogs, step order and run streaming run in both
suites, because only the browser shows that the controls and live updates work.
Overlap that looks removable, but was not proven here: rows 23 and 26 against
`HumanInputGate.test.tsx`, row 96 against the setup of every other scenario, and
row 109 against row 110, which opens the same panel.

## Register

Feature lines refer to `c59a327b`. *Kept* rows name what only they check.
*Owner* is the ticket or commit that decided the row; a dash means no ticket
owned it. Names of parameterized tests are shown with their values filled in.

| # | Feature | State | Owner | Coverage now |
|---:|---|---|---|---|
| 1 | `account_project_tasks` L4 | Kept | VTB-2509 | Webview identity across a project switch |
| 2 | `account_project_tasks` L21 | Kept | VTB-2509 | Reply and gate finish while another project is shown |
| 3 | `account_project_tasks` L54 | Kept | VTB-2509 | Live task title after a restart in another project |
| 4 | `artifact_surfaces` L5 | Kept | - | Format rendering |
| 5 | `artifact_surfaces` L30 | Kept | - | Artifact tree |
| 6 | `artifact_surfaces` L44 | Kept | - | Adjacent preview |
| 7 | `assistant_text_comments` L5 | Kept, **incomplete** | VTB-2532 | Its last seven steps never run. See [finding 1](#findings) |
| 8 | `daemons_fleet` L5 | Kept, merged with 9 | VTB-2484 | daemon `fleet_lifecycle` "A pending daemon is registered, renamed, re-issued and unregistered"; Vitest `DaemonsPage` for search and groups; Vitest `DaemonInspector` for confirmation text. The journey keeps the dialogs and page refresh |
| 9 | `daemons_fleet` L36 | **Removed** | VTB-2484 | Rename now runs inside row 8; same daemon scenario |
| 10 | `daemons_fleet` L47 | Kept, trimmed | VTB-2484 | daemon `fleet_lifecycle` "A machine enrolled with a re-issued credential reports live telemetry" and Vitest `DaemonInspector` "shows a daemon's telemetry once it reports" own OS, health and capability values |
| 11 | `entity_detail_panel_exclusivity` L5 | Kept | - | Panel routing |
| 12 | `entity_detail_panel_exclusivity` L29 | Kept | - | Panel routing |
| 13 | `entity_detail_panel_exclusivity` L53 | Kept | - | Panel routing |
| 14 | `entity_detail_panel_exclusivity` L70 | Kept | - | Panel routing |
| 15 | `execute_session_logs` L2 | Kept, trimmed | VTB-2480 | Stored-log checks moved to daemon `run_logs` "An execute step logs its messages and command in order, without output" |
| 16 | `execute_session_logs` L23 | **Removed** | VTB-2480 | daemon `run_logs` "Equal adjacent messages stay separate"; Vitest `runLogRendering` "shows equal messages in order, live and after reopening" |
| 17 | `first_run_install` L10 | Kept | - | Clean-machine install |
| 18 | `flow_arrangements` L7 | Kept | - | Flow player in real chat |
| 19 | `human_input_gate_chat_draft` L17 | **Removed** | VTB-2481 | daemon `human_input_gate` "A gate is answered through its draft without a chat"; Vitest `gateChatJourney` "shows each answer recorded"; CLI wording in `crates/acceptance` `human_input_gate` |
| 20 | `human_input_gate_chat_draft` L44 | Kept | - | Steering turns and escape |
| 21 | `human_input_gate_chat_draft` L90 | Kept, trimmed | VTB-2481 | Start-from-answer check moved to daemon `human_input_gate` "Answers outlive an ended chat and seed its replacement" |
| 22 | `human_input_gate_chat_draft` L115 | Kept | VTB-2481 | Answer form submits in the run pane |
| 23 | `human_input_gate_chat_draft` L136 | Kept | - | Overlap candidate |
| 24 | `human_input_gate_chat_protocol` L17 | Kept | VTB-2481 | Resolve opens a chat with a hidden first turn |
| 25 | `human_input_gate_chat_protocol` L38 | Kept | VTB-2481 | Saved chat is reused after a reload |
| 26 | `human_input_gate_chat_protocol` L65 | Kept | - | Overlap candidate |
| 27 | `human_input_gate_chat_protocol` L81 | **Removed** | VTB-2481 | Codex examples of three `human_input_gate` outlines; Vitest `gateChatJourney` Codex case; Vitest `useGateChat.settings.property` |
| 28 | `human_input_gate_chat_protocol` L102 | **Removed** | VTB-2481 | daemon `human_input_gate` "Stopping the run closes the gate and keeps its answers"; Vitest `gateChatJourney` "closes the gate chat when its run is stopped" |
| 29 | `human_input_gate_chat_review` L17 | Kept | VTB-2481 | Live events move the chat to the next attempt |
| 30 | `human_input_gate_chat_review` L43 | **Removed** | VTB-2481 | daemon `human_input_gate` "A rejected draft returns to the same conversation with its answers"; Vitest `gateChatJourney` "keeps the rejected answers in the same chat for the next attempt" |
| 31 | `kanban_workflow_realtime` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Workflow and step changes reach subscribers"; Vitest `realtimeSurfaces` "add an empty column to the board for a created workflow" |
| 32 | `local_backend_colima` L7 | Kept | - | Platform fixture |
| 33 | `local_backend_podman_identity` L10 | Kept | - | Platform fixture |
| 34 | `local_backend_podman_identity` L16 | Kept | - | Platform fixture |
| 35 | `local_backend_podman_identity` L23 | Kept | - | Platform fixture |
| 36 | `local_backend_podman_setup` L10 | Kept | - | Platform fixture |
| 37 | `local_backend_podman_setup` L19 | Kept | - | Platform fixture |
| 38 | `local_backend_podman_setup` L30 | Kept | - | Platform fixture |
| 39 | `local_backend_podman_storage` L10 | Kept | - | Platform fixture |
| 40 | `local_chat_lifecycle` L6 | Kept | - | Keyboard focus |
| 41 | `local_chat_lifecycle` L15 | Kept | VTB-2479 | Panel reopen, history drawer and deletion |
| 42 | `local_chat_lifecycle` L40 | **Removed** | VTB-2479 | daemon `local_chat_titles`; row 41 makes the same launcher, send and title checks |
| 43 | `local_chat_lifecycle` L48 | **Removed** | VTB-2486 | Vitest `localChatSessionHierarchy.property` against an independent oracle; Vitest `LocalChatMiniPanel.completed.property`; row 45 |
| 44 | `local_chat_lifecycle` L62 | **Removed** | VTB-2486 | Same two properties; row 45 shows child-first order |
| 45 | `local_chat_lifecycle` L80 | Kept | VTB-2486 | Filter toggle and drawn hierarchy |
| 46 | `pipeline_counts_realtime` L5 | Kept | VTB-2482 | Run events move the count on the canvas |
| 47 | `pipeline_step_realtime` L5 | Kept | VTB-2482 | Layout worker redraws the canvas |
| 48 | `pipeline_workflow_realtime` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Workflow and step changes reach subscribers"; Vitest `realtimeSurfaces` "draw a created workflow and then its created step on the pipeline" |
| 49 | `project_chat_plus` L7 | Kept | VTB-2509 | Directory passed at launch after a switch |
| 50 | `project_chat_plus` L38 | Kept | VTB-2509 | Provider picker |
| 51 | `project_creation` L5 | **Removed** | VTB-2484 | daemon `project_initialization` (two scenarios); rows 32 and 36; Vitest `AddProjectPanel` |
| 52 | `project_switcher` L20 | Kept | - | Switcher |
| 53 | `project_switcher` L25 | Kept | - | Switcher |
| 54 | `project_switcher` L31 | Kept | - | Switcher |
| 55 | `project_switcher` L38 | Kept | - | Switcher |
| 56 | `realtime_step_panel_update` L5 | Kept | VTB-2482 | Step events reach an open Atlas panel |
| 57 | `realtime_step_panel_update` L17 | Kept | - | Step detail rendering |
| 58 | `realtime_step_panel_update` L28 | Kept | - | Step detail rendering |
| 59 | `realtime_step_panel_update` L42 | **Removed** | VTB-2483 | daemon `workflow_editor` "Steps keep their harness and follow the order the editor saves"; Vitest `workflowEditorSurfaces` "show the harness of the provider picked" |
| 60 | `realtime_task_create` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; Vitest `realtimeSurfaces` "show a created, retitled and deleted task on the list" |
| 61 | `realtime_task_create_board` L6 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; same Vitest case on the board |
| 62 | `realtime_task_create_pipeline` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; Vitest `realtimeSurfaces` "count a task on its pipeline step until it is deleted, through a title edit" |
| 63 | `realtime_task_delete` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts" and "A task deleted through the local API is gone for every reader"; list case of row 60 |
| 64 | `realtime_task_delete_board` L5 | Kept | VTB-2482 | Task events reach the mounted board |
| 65 | `realtime_task_delete_pipeline` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; pipeline case of row 62 |
| 66 | `realtime_task_panel_update` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; Vitest `realtimeSurfaces` "retitle the open task panel" |
| 67 | `realtime_task_run_update_task_detail` L5 | Kept | VTB-2482 | Run events swap Run and Stop |
| 68 | `realtime_task_update` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; list case of row 60. GUI setup also waits for two live title edits in most scenarios |
| 69 | `realtime_task_update_board` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts"; board case of row 60 |
| 70 | `realtime_task_update_pipeline` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Task changes reach subscribers and pipeline counts", which reads the unchanged count only after the matching event; pipeline case of row 62; Vitest `usePipelineSummary` |
| 71 | `realtime_workflow_panel_steps` L5 | **Removed** | VTB-2482 | daemon `realtime_changes` "Workflow and step changes reach subscribers"; Vitest `realtimeSurfaces` "add, rename and remove a step in the open workflow panel" |
| 72 | `realtime_workflow_panel_steps` L16 | **Removed** | VTB-2482 | Same two tests as row 71 |
| 73 | `run_pane_entry` L6 | Kept | - | Run navigation |
| 74 | `run_pane_session_logs` L7 | Kept | - | Run message |
| 75 | `run_pane_streaming_text` L12 | **Removed** | VTB-2480 | daemon `run_logs` "claude text deltas are delivered but only the final text is stored"; Vitest `runLogRendering` "grows one claude message, then shows it once with its usage" |
| 76 | `run_pane_streaming_text` L41 | Kept, trimmed | VTB-2480 | Storage check moved to the Codex example of the row 75 daemon outline |
| 77 | `selection_discussions_anchors` L3 | **Removed** | VTB-2476 | daemon `review_anchors` "Git anchors follow the selected lines and retain the original snippet" and "Deleting the main conversation releases an anchor in a nested repository" |
| 78 | `selection_discussions_anchors` L8 | **Removed** | VTB-2476 | daemon `review_anchors` "Review anchor creation requires a repository with a first commit" |
| 79 | `selection_discussions_anchors` L11 | **Removed** | VTB-2509 | Row 80 runs the same steps; daemon `review_discussions` "A discussion keeps its position and original snippet through edits and restarts" |
| 80 | `selection_discussions_anchors` L17 | Kept, trimmed | VTB-2478 | Catalog checks moved to daemon `review_discussions` |
| 81 | `selection_discussions_anchors` L27 | Kept, renamed | `e6ecb293` | Changes surface was deleted from the product; tool patch remains |
| 82 | `selection_discussions_anchors` L31 | Kept | VTB-2509 | Cursor visibility and typing focus in a full file |
| 83 | `selection_discussions_inline` L3 | Kept, renamed | `e6ecb293` | Gestures now run in the open file, since the Changes diff was deleted |
| 84 | `selection_discussions_inline` L11 | **Removed** | VTB-2509 | Session and follow-up in row 87, reopening in row 82, draft in row 90; daemon `review_discussions` "A discussion resumes its own conversation after a restart" |
| 85 | `selection_discussions_inline` L19 | **Removed** | VTB-2509 | Vitest `SelectionDiscussionContext` "shows a discussion's Read call as one tool row"; Vitest `localChatLaunch.inheritance.property`; daemon `review_discussions` "A discussion reads files with the main tools but its own model" |
| 86 | `selection_discussions_inline` L27 | Kept | `e6ecb293` | Same assertions, now on a recorded tool patch |
| 87 | `selection_discussions_inline` L35 | Kept | VTB-2509 | Settings survive a reload |
| 88 | `selection_discussions_inline` L46 | Kept | - | Default model after row 87 |
| 89 | `selection_discussions_inline` L49 | Kept | - | Theme layout |
| 90 | `selection_discussions_restore` L3 | Kept, trimmed | VTB-2478 | Catalog checks moved to daemon `review_discussions` |
| 91 | `selection_discussions_restore` L13 | **Removed** | VTB-2509 | daemon `review_discussions` "A tool-patch thread without a conversation accepts its first question after a restart"; Vitest `ChatWindow.diffReview` "restores a discussion that was never asked"; Vitest `toolAnnotations`. **Partial**, see [gaps](#gaps) |
| 92 | `selection_discussions_restore` L20 | Kept, rewritten | VTB-2853 | Links in old replies open the current file and its discussions |
| 93 | `selection_discussions_sync` L3 | **Removed** | VTB-2477 | daemon `review_sync` "Thread changes reach the peer and a lost cache recovers from Sacrum"; Vitest `localServerWs` "delivers review thread saves, deletions and catalog recovery" |
| 94 | `selection_discussions_sync` L6 | Kept, renamed | `e6ecb293` | Two windows; now an open file instead of Changes |
| 95 | `selection_discussions_sync` L13 | **Removed** | VTB-2477 | daemon `review_sync` "Reconnect delivers queued discussions in order and isolates rejections"; Vitest `useLocalChatHistory`; conformance traces in `verification/catalog-outbox` |
| 96 | `smoke` L4 | Kept | - | Startup; overlap candidate |
| 97 | `statechart_artifacts` L3 | Kept | - | Published statechart |
| 98 | `sticky_expanded_chat_navigation` L5 | Kept | - | Navigation |
| 99 | `sticky_expanded_chat_navigation` L21 | Kept | - | Settings shortcut |
| 100 | `stop_orchestrator_via_gui` L7 | Kept | - | Run and Stop buttons |
| 101 | `task_search` L5 | **Removed** | VTB-2485 | Vitest `taskSearch.property` runs every query kind on both surfaces |
| 102 | `task_search` L17 | Kept, extended | VTB-2485 | Tasks launch, live descriptions, Enter opens the task |
| 103 | `task_search` L31 | **Removed** | VTB-2485 | Vitest `taskSearch.property` runs every query kind on both surfaces |
| 104 | `task_search` L43 | **Removed** | VTB-2485 | Vitest `taskSearch.property` runs every query kind on both surfaces |
| 105 | `task_search` L55 | Kept, extended | VTB-2485 | Board launch, live titles, Enter opens the task |
| 106 | `task_search` L73 | **Removed** | VTB-2485 | Vitest `taskSearch.property` runs every query kind on both surfaces |
| 107 | `task_search` L93 | **Removed** | VTB-2485 | Vitest `taskSearch.property` runs every query kind on both surfaces |
| 108 | `task_search` L111 | **Removed** | VTB-2485 | Vitest `taskSearch.property` runs every query kind on both surfaces |
| 109 | `tasks_side_panel_delete` L4 | Kept | - | Overlap candidate |
| 110 | `tasks_side_panel_delete` L12 | Kept | VTB-2482 | Live list, then menu, confirmation and delete |
| 111 | `workflow_factory_name` L4 | **Removed** | VTB-2483 | daemon `workflow_editor` "A workflow's factory is assigned, replaced and cleared"; Vitest `workflowEditorSurfaces` "show the factory, then move the page to No Factory once it is cleared" |
| 112 | `workflow_side_panel` L6 | Kept, renamed and trimmed | VTB-2483 | CLI checks moved to daemon `workflow_editor` |
| 113 | `workflow_side_panel` L22 | Kept, renamed and trimmed | VTB-2483 | CLI check moved to daemon `workflow_editor` |
| 114 | `workflow_side_panel` L36 | Kept | VTB-2483 | Real Alt+arrow keys and focus |
| 115 | `workflow_side_panel` L53 | Kept, trimmed | VTB-2483 | CLI checks moved to daemon `workflow_editor` "Step transitions are added, removed and cleared" |
| 116 | `workflow_side_panel` L74 | **Removed** | VTB-2483 | daemon `workflow_editor` "Removing one route leaves the others"; Vitest `workflowEditorSurfaces` "list an added route and drop it once removed" |
| 117 | `workflow_side_panel` L87 | Kept, trimmed | VTB-2483 | CLI check moved to daemon `workflow_editor` "The assigned task count matches the CLI until the workflow is deleted" |
