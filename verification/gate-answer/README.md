# A gate's answer in the next step's prompt

Why the operator's answer to VTB-2652 was reported as blank, and the checks that
reproduce it. Run from any directory:

```sh
python3 verification/gate-answer/check.py                  # model and controls. Python 3, npm
python3 verification/gate-answer/check.py --sacrum [SEED]  # answers through a Sacrum release. Docker
```

`scripts/validate.sh tla` runs the first one.

## Cause

Sacrum stored the answer. The prompt of the `FollowUp` step asked for it at a
path that prompts do not have:

```liquid
Operator answer: {{ previous_output.summary }}
```

Route rules and handoffs read `previous_output`. Prompts read
`execution.previous_output`. Liquid renders a missing path as empty text and
Sacrum reports nothing, so the step was told that the operator said nothing.

## Trace

Read on 2026-12-31 with GraphQL queries and `vtb` read commands. Times are UTC.

| Stage | Record | Observed |
| --- | --- | --- |
| Draft | execution `d1f6f5f0-ab81-4b21-ad3e-7e49452951fa`, 07:35:19.619 | `summary` starts "Operator requested that the epic continue" |
| Output | the same execution, completed 07:35:23.142 | The same text |
| Artifact | `v2_confirmation`, `5e874474-7500-4c1d-9152-aa38d8374cad`, 07:35:23.145 | The same text |
| Transition | `ConfirmDelivery` to `FollowUp`, in the same run | One new execution, no handoff |
| Liquid context | Not stored for `llm_inference` | Rebuilt by `--sacrum`: the answer is at `execution.previous_output.summary` and `steps.ConfirmDelivery.output.summary` |
| **Prompt** | execution `85718e92-5e95-4500-a4ba-7cb8b3430fbe`, created 07:35:23.324 | **First divergence: `Operator answer: ` and nothing after it** |
| Report | `v2_followup`, `7cd30ad3-c515-47d7-9ceb-458aa924109c` | "The operator answer was blank", which is what its prompt said |

The answer asked for a follow-up verification ticket. The report created none.

## Manual checks

None was recorded as passed. The answer says "Do not mark those checks passed",
`v2_final` lists them as "not run in automation" with the result
`needs_followup`, and `v2_followup` has the outcome `recorded`, not `confirmed`,
and says that they remain open. They are headless enrollment, credential
rotation, A/B/A account switching, GUI reinstall without duplicates, and older
Sacrum compatibility.

## Other runs

All tickets of the workflow, on 2026-12-30 and 2026-12-31:

| Step | Reads | Prompts with a blank answer |
| --- | --- | --- |
| `FollowUp` | `previous_output.summary` | 8 of 8 |
| `ResolvePendingDecisions` | `previous_output.resolution` | 2 of 2 |

Every gate before them had a non-empty answer. In the first
`ResolvePendingDecisions` run the operator had decided, the decision stayed
pending, and the question was asked again.

## Owner and fix

1. The author of the workflow "E2E Implementation v2 • Ticket". `FollowUp` must
   read `execution.previous_output.summary`, and `ResolvePendingDecisions` must
   read `execution.previous_output.resolution`. This ticket is an investigation,
   so the live workflow still has both faults.
2. Sacrum, in `WorkflowStep` validation and `PromptRenderer`. A prompt or
   question whose root is not one of the six namespaces can never have a value.
   Refuse it when the step is saved.
3. Vertebrae documentation. `docs/agent-context` writes `previous_output` for both
   contexts in `output-schemas.md` and `wait_children.md`.

The operator should also decide whether the eight reports need another look, since
they were written without the answers.

## Model

| Action | Production, in Sacrum's `lib/sacrum/orchestrator` |
| --- | --- |
| Check | `HumanInput.append_completion_multi`: `lock_gate`, `ensure_awaiting_response` and `validate` |
| Commit | `complete_locked` stores the output and queues the run in that transaction |
| Dispatch | `ExecutionHistory`, `PromptContext.build` and `PromptRenderer.render` for the next step |

- `PromptCarriesAnswer`: the next step is asked with the answer that was recorded.
- `ResolvedOnce`: of all deliveries, at most one is accepted.
- `BlankNeverRecorded`: an empty answer is refused.
- `AnswerArrives`: if any delivery has an answer, the next step is asked once. This assumes that enabled steps are eventually taken.

Three deliveries each carry an empty, a one-line or a two-line answer. The model
assumes one gate visit, a database that applies a transaction whole, and no
crash or stopped run.

| Control | Must violate | Shortest run |
| --- | --- | --- |
| `Reference = "bare"`, the fault | `PromptCarriesAnswer` | Check, Commit, Dispatch |
| `Validates = FALSE` | `BlankNeverRecorded` | Check, Commit |
| `Locks = FALSE` | `ResolvedOnce` | Check, Check, Commit, Commit |

## Production checks

`--sacrum` runs `render.exs` inside a release without network or database. The
answers in `fixture.json`, 500 generated ones and the empty one go through the
production validator, history, context and renderer. The expected prompt is built
in Python by joining strings. Generated answers mix line breaks, quotes,
backslashes, Unicode and Liquid syntax. The seed is 2715 unless given. The bare
path is reported, not required to fail, so that Sacrum can start refusing it.
The shortest answer it loses is `"x"`.

`human_input_gate.feature` covers the whole path with a real Sacrum and daemon. Its
two "The next step is asked" scenarios compare the recorded answer with the stored
prompt and with the text that the provider received. One of them has an empty
answer refused and then submits the draft twice at once.

## Results

On 2026-12-31 with `ghcr.io/camonz/sacrum:master`, digest `1b7bdfcf40cc`, revision
`951c21f6`:

| Check | Result |
| --- | --- |
| `check.py` | 592 states, no violation. Each control violates its property |
| `check.py --sacrum`, seeds 2715 and 1 | Qualified paths lose no answer. The bare path loses all 470 and all 469 |
| `human_input_gate.feature` | 11 of 11 scenarios pass |
| The same with the bare path in the fixture's prompt | Only the two new scenarios fail, with the stored prompt `Operator answer: \nReport it.` |

```sh
VTB_ACCEPTANCE_FEATURE_GLOB='/app/crates/daemon-acceptance/tests/features/{human_input_gate.feature}' python3 scripts/acceptance.py daemon
```

## Not verified

- Which Sacrum revision served the incident. The stored prompts show its behaviour.
- The Liquid context at that moment, which Sacrum does not keep for `llm_inference`.
- The corrected workflow in a live run.
