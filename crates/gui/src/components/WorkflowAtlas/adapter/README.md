# Atlas machine-flow adapter

## Factory flow and step canvas

The Atlas canvas is `ScopedMachineGraph` → `useAtlasMachineFlow` →
`AtlasMachineScene`. `WorkflowAtlas` chooses the workflows it draws: the
selected factory's workflows, or a single workflow opened from the factories
page. The factories page (`FactoriesPage`, the Atlas root) lays nothing out
and reads no route configs; layout starts only once one of those is chosen.

Both draw every step of every workflow at once. Inside a factory each workflow
is a region of steps, and nothing expands or collapses. The canvas mounts once
every route config it needs has settled, so it is laid out once; until then,
and while the layout runs, it says so.

`factoryEntries` marks the workflows fed from outside the factory, or not fed
from inside it (else the first by display order), and each gets a
"Starts here" endpoint. `handoffOrder` puts those entries first and orders
the rest to keep handoffs pointing back to a minimum (a greedy feedback-arc
heuristic), so workflows that only receive work sit last; the layout reads the
handoffs that still point back as return rails. Handoffs aggregate to one rail
per ordered pair of drawn parts;
their conditions travel on the transition (`conditions`) and appear only on
hover or selection. So do the conditions of a rail looping back to the same or
an earlier step of its workflow, so they never ride the long return lane. A single workflow opened
from the root passes no `entries`, so it has no "Starts here" endpoint.

A handoff to or from a workflow off the canvas ends at a short labelled stub
(`topology endpoint`) naming that workflow. `destinations` maps each stub to its
workflow. Opening one (click, Enter or Space) leaves the canvas for that
workflow's factory, or its own step graph when it has no factory, and selects
it there. In the list beside the canvas (`WorkflowIndex`), a workflow frames its
region and a step opens its inspector. `WorkflowAtlas` keeps the search and
camera per project/factory/starting-workflow scope, so they survive Board. Only a handoff
to a workflow missing from the project is diagnosed and omitted. In the step
canvas, inbound stubs lead the spec, because the layout reads spec order as
model order.

`TaskRunMotion` draws TaskRun motion: a realtime `task_run_step_changed` move
sends one card along the rail that carries it (`railForMove`: the exact step
connection, else a handoff between the two workflows). Frames run only while a
card travels, travel is capped and skipped off-screen, and reduced motion
shows the card at its destination. Follow run (`FollowRun`) replaces it with
one marker that steps through a chosen TaskRun's recorded attempts. An
attempt on a step outside the canvas leaves the canvas alone and is reported as
"Step not on the canvas".

## Building the canvas

`buildMachineFlow(scopedSummary, routeConfigs, scopeKey, context?, entries?)` is a pure,
additive adapter. The caller scopes the summary; it supplies only already
loaded configs. `useAtlasMachineFlow` stabilizes its spec and uses the shipped
`useLaidOutFlow` compiler/worker/cache lifecycle. It is the only Graph renderer
(the legacy ELK Graph, its morph, its build-time rollback toggle and the
phase-column Map were removed). Board and Run Console retain their hosts.
Searches and cameras are retained per canvas scope; project generation
retires old scenes. Pending topology hides prior geometry; worker errors show
the shared row fallback with an explicit warning and Retry layout action. A
retry remounts the shared hook; the adapter does not introduce another worker
or layout client.

Each backend step maps to a registered neutral topology part, including separate
stop and finish forms. Each workflow is a region containing its steps and a
labelled neutral `topology endpoint`. Workflow-level transitions leave that
endpoint because their runtime source step is unknown. Empty workflows retain
both region and endpoint. The shared endpoint has a plain connector drawing and
no observed status, network boundary or hop semantics. `selections` maps
part/region IDs to the existing
`AtlasSelection` inspector contract; `transitions` maps individual rail IDs to
backend step, decision and workflow-transition identities.

Ordered adjacent steps retain the existing **inferred sequential** connection.
A declared transition marks that connection explicit. Configured decisions
replace the adjacency link to their destination and each keep a separate rail,
even when several share a target. Rule ports derive from rule IDs; the default
uses the shared default port. Remaining declared transitions, including loops,
are preserved; a route's summary-only and inferred connections receive explicitly
named synthetic ports using destination step names (collision suffixes keep
ports unique); rail IDs remain based on backend step IDs. Non-route session
labels reuse the same `transitionSessionLabels` derivation as
`buildAtlasModel`, including declared jumps beyond ordered adjacency.
A finish has no runtime output port: unusual outgoing ordering/declared links
use a separately labelled logical ordering endpoint mapped to that step, only
when at least one valid outgoing rail exists.

Missing configs stay neutral and show only summary transitions and inferred
order. Unknown step types use the existing neutral process fallback. Missing
intra-workflow targets are diagnosed and omitted as rails (their source
parts/decision ports remain); workflows outside the scope end at stubs when a
`context` is given and are diagnosed and omitted otherwise. Workflow handoff targets fall
back from a missing explicit step to a valid initial step, then first ordered
step, then the empty workflow endpoint; missing references are diagnosed.
Malformed duplicate rule IDs retain distinct ports/rails using positional
suffixes with diagnostics. Unlike valid rule IDs, those malformed identities
cannot promise stability under reorder.

`counts` is a separate live projection. The structural key contains scope and
the entire generated spec (names, geometry props, port order, labels and
topology). Hover and selection are not adapter inputs. Count-only and unrelated
backend-field changes preserve the hook's spec identity and issue no new layout
requests. Pass a new registry identity when registry geometry changes, as
required by `useLaidOutFlow`; do not mutate a registry in place. The adapter adds
no geometric cache or router. Final recompilation uses shared `layoutFrom`,
including label positions, jumps and corner radii, rather than copying points.

The independent inventory fixture tests the full compiler/layout/recompile and
shared drawing boundaries. Hook tests observe the real shared client and verify
request stability/invalidation; metamorphic tests protect decision identity and
adversarial backend-ID encoding. jsdom exercises the client's documented
non-browser fallback; it does not claim native webview/worker smoke coverage.

`AtlasMachineScene` adds the optional live presentation boundary to `FlowScene`.
Pass the current adapter result and its compiled arrangement; the host continues
to own the shared layout hook and viewport. `useAtlasPresentation` is also
available for hosts that need to pass `interaction` and `presentation` directly
to `FlowDiagram`. Neither bridge starts a layout or owns a camera. The scoped Graph host owns the camera. It opens at the
top of the graph, fitted to its width up to one column; choosing a workflow frames that workflow
the same way, and Fit shows the whole graph. The camera resets only on geometry
changes or explicit fit/retry. Counts, selection, inspector hover, focus and
workflow search decorate the existing scene without compile/layout requests.
Search dims nonmatching workflow members and rails; an active trace takes
precedence, preserving inspector and keyboard interaction.

The global entity panel store owns inspector selection and inspector edge hover.
Scene hover and keyboard focus are local, with the most recently entered channel
taking precedence. A mouse click may focus a part; later pointer entries still
replace that trace. Leaving a pointer target restores focus/selection tracing; removed
IDs are retired on the next render and do not resurrect on reintroduction.
Out-of-scope selections remain owned by the global inspector but decorate no
entities in this scene. Region selection includes its members; part traces
include incident rails and immediate neighbours only. Inspector edge emphasis
supersedes the trace and accepts individual machine rail IDs, backend handoff IDs
and the shipped inspector's `X_`, `B_` and `L_` edge IDs. Legacy inspector rows
that aggregate several decisions emphasize that set; individual machine IDs
still address one parallel rail.

Atlas adapter parts are neutral, unchanged, have no change notes and compile at
scale 1 in every arrangement. The title-gap count slot is restricted to neutral
full-scale parts without change notes; other flows keep their note/name slot
and still expose counts in the accessible name. Tests enforce this Atlas
invariant. Region `liveHeader: true` reserves both label lines structurally in
`regionLabels`; its name/count anchors are shared with the renderer and the
layout cache keys include the option. Omitted options retain embedded geometry.

Workflow totals appear in headers and step totals below the part title, using
only the adapter's observed parked/active values. Headers have their own click/Enter/Space
activation and visible focus target. Counts and emphasis are static under both
motion preferences. Dashed conditional rails and arrow direction are opt-in
presentation; original embedded wires keep their defaults. Emphasis changes only
CSS on the existing wire path, retaining route points, jumps, corner radii,
labels and endpoint identity. No second rail or catalogue lead is drawn.

## Live work on steps

`useAtlasWork` (called by `ScopedMachineGraph`) puts each task's active
TaskRun on its current step part, by the run's published status: `executing`
and `stopping` work, `queued` waits for a slot, `waiting` waits on a gate or
children. It joins the step execution's `started_at` (the attempt's entry
time), harness session-log times (activity) and `task_run_step_changed`
arrivals; the pure join is `atlasWork.ts`. The scene receives it as
`presentation.work`, and `FlowDiagram` draws `WorkingPart` in place of the
still and the title-gap count: the step's mechanism at work with the
seismograph (inference) or the conveyor (execute, structured), the magazine
for several runs, and a status line under the part ("working 12m",
"2 working · 1 queued · oldest 5m", "1 waiting · 47m"). Gates, waits, routes
and run ends only say how long. It moves only while a run is working or a
card rides in, and never under reduced motion; a step with work never plays
its hover preview. Failed runs per step are not reported yet:
`AtlasWorkInput.failed` is the slot to wire once the pipeline summary carries
them.

## Part drawings and frames

Each Atlas machine part draws one mechanism in a fixed frame shape
(`PART_FRAME` in `MachineDiagram/parts/frames.tsx`): the inference step a
lens in a capsule, the structured step sliders in a tab, the execute step a
gear train in the box, the route step a turnout in a point frame, the human
gate an airlock in a shield, wait children docking bays in a notch, the run
end a clasp in a chamfer (stop) and a landing pad with no frame (finish), the
workflow station a tally strip in a barrel and the factory station a
honeycomb in an arch. A frame keeps the port contract: W edge on the in port,
E edge on the out ports, top edge straight through any N port, the whole
outline inside the part's declared box. Kind, ports, props, verbs, scenarios
and the compiled spec are the catalogue part's, so the adapter, the registry
and every layout are unaffected by the drawing. The workflow station's lamp
row draws no type mark (catalogue v2.6): a step's type reads from its lamp's
hue and its label.

## Layout

The canvas lays out through the composite entry
(`MachineDiagram/flow/composite.ts`), which draws every workflow as a snake.
Steps follow step order from left to right up to `MAX_ROW_WIDTH`, continue on
the row below from right to left, and so on (`snake.ts`). Workflows stack down
a page up to `MAX_PAGE_HEIGHT`, then continue at the top of the next page to
the right (`snakePages.ts`). A workflow taller than a page splits into columns
side by side in its own frame, each read from the top. The maximum counts the
workflows; the handoff lanes and gaps between them come on top. Both limits are fixed, so resizing the
window never rearranges a graph. Right-to-left rows draw the
mirrored part with upright text (`LevelLayout.directions`). Every workflow
starts a new row at the left edge of its page, and workflows are always further apart than
rows. Entry endpoints and inbound stubs sit above the workflow they lead to,
other stubs below the one they leave.

Rails that do not join neighbouring steps run in the channels between rows,
between parts and along the edges (`snakeChannels.ts`); handoffs run between
workflows, down the spine left of each column and across the top of the pages,
which keeps the right side clear. `lanes.ts` orders the rails that share a channel to cross as little as
possible. Layouts
are memoized and persisted in IndexedDB (`layoutStore.ts`); there is no
background warm-up, so a layout starts only when a canvas is chosen.
Factory graphs open with summary transitions while route details load. On a
cache miss the worker sends the placed snake with every rail, then adds label
positions and crossing jumps to those same paths. A failed or timed-out second
pass leaves the first drawing interactive. Only completed layouts are stored.
The cache key includes a digest of the flow sources, so unrelated builds reuse
the finished drawing.
