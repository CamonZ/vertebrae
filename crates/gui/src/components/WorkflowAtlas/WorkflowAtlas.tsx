/* ──────────────────────────────────────────────────────────────────
   Workflow Atlas — the canonical workflow-topology surface.

   The root lists factories (`FactoriesPage`); nothing is laid out there.

   FLOW view  — one canvas per factory (`ScopedMachineGraph`): each workflow
                is a station, in handoff order from where the factory's work
                starts ("Starts here") on the left. Opening a station (or a
                stub naming a workflow outside the factory) shows its steps
                in place; the list beside the canvas shows and hides them.
                A single workflow opened from the root draws its steps.
                Follow run traces a TaskRun's recorded attempts, showing the
                steps of each workflow it passes through.
   BOARD view — the factory's Kanban board (`KanbanBoard`).
   ────────────────────────────────────────────────────────────────── */
import { useCallback, useEffect, useMemo, useState } from "react";
import { FactoriesPage } from "./FactoriesPage";
import { ScopedMachineGraph } from "./ScopedMachineGraph";
import type { PanZoomTransform } from "./hooks/usePanZoom";
import { useProjectScopeGeneration } from "../../stores/projectSelection";
import { Dropdown } from "../molecules/Dropdown";
import { SearchInput } from "../molecules/SearchInput";
import {
  SegmentedControl,
  type SegmentedOption,
} from "../molecules/SegmentedControl";
import { FactoryFilter } from "../FactoryFilter";
import { KanbanBoard } from "../KanbanBoard";
import {
  factoryScopeExists,
  filterByFactory,
  isNoFactoryScope,
  type FactoryFilterValue,
} from "../../utils/workflowFactory";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { useSteps } from "../../hooks/useStep";
import type { JsonValue, RouteConfig } from "../../bindings";
import {
  useEntityPanelStore,
  useSelectedProjectEntitySelection,
} from "../../stores/entityPanelStore";
import { KindLegend } from "./KindLegend";
import { RunConsole } from "./RunConsole";
import {
  factoryEntries,
  type FlowViewOptions,
} from "./adapter/buildMachineFlow";
import { useFactoryFilterStore } from "../../stores/factoryFilterStore";
import "./WorkflowAtlas.css";
import { useShellHeader } from "../../hooks/useShellHeader";

export type AtlasView = "flow" | "board";

const VIEW_OPTIONS: ReadonlyArray<SegmentedOption<AtlasView>> = [
  { value: "flow", label: "Flow" },
  { value: "board", label: "Board" },
];

/** Per-scope id lists (canvas workflows, expanded workflows). */
type ScopedIds = Record<string, string[]>;

const withId = (ids: ScopedIds, scope: string, id: string): ScopedIds => {
  const current = ids[scope] ?? [];
  return current.includes(id) ? ids : { ...ids, [scope]: [...current, id] };
};

export function WorkflowAtlas() {
  useShellHeader("Atlas");
  const projectGeneration = useProjectScopeGeneration();
  const { summary, isLoading, error } = usePipelineSummary();

  const [view, setView] = useState<AtlasView>("flow");
  const factoryFilter = useFactoryFilterStore((state) => state.factoryName);
  const setFactoryFilter = useFactoryFilterStore(
    (state) => state.setFactoryName
  );
  const lastFactory = useFactoryFilterStore((state) => state.lastFactoryName);
  const [pickedWorkflow, setPickedWorkflow] = useState<{
    project: number;
    id: string;
  } | null>(null);
  const rootWorkflow =
    factoryFilter === null && pickedWorkflow?.project === projectGeneration
      ? summary?.workflows.find((workflow) => workflow.id === pickedWorkflow.id)
      : undefined;
  const scopeKey = JSON.stringify([
    projectGeneration,
    factoryFilter,
    rootWorkflow?.id,
  ]);
  // Per scope: workflows from outside brought onto the canvas, and the
  // workflows drawn at step level.
  const [extras, setExtras] = useState<ScopedIds>({});
  const [expanded, setExpanded] = useState<ScopedIds>({});
  const showSteps = useCallback(
    (workflowId: string) => {
      setExtras((current) => withId(current, scopeKey, workflowId));
      setExpanded((current) => withId(current, scopeKey, workflowId));
    },
    [scopeKey]
  );
  const toggleSteps = useCallback(
    (workflowId: string) =>
      setExpanded((current) => {
        const ids = current[scopeKey] ?? [];
        return ids.includes(workflowId)
          ? { ...current, [scopeKey]: ids.filter((id) => id !== workflowId) }
          : withId(current, scopeKey, workflowId);
      }),
    [scopeKey]
  );
  const cameras = useMemo(
    () => new Map<string, { current: PanZoomTransform | null }>(),
    [projectGeneration]
  );
  // Factory search and step search have separate meanings. Restore each
  // scope's query on return instead of applying one scope's text to another.
  const [queries, setQueries] = useState<Record<string, string>>({});
  const query = queries[scopeKey] ?? "";
  const setQuery = (text: string) =>
    setQueries((current) => ({ ...current, [scopeKey]: text }));
  const entitySelection = useSelectedProjectEntitySelection();

  // The root lists factories; views only apply inside one, or to a single
  // workflow opened from the root (always drawn at step level).
  const onRootPage =
    summary !== null && factoryFilter === null && !rootWorkflow;
  const showBoard = view === "board" && factoryFilter !== null;
  const showFlow = !showBoard && (factoryFilter !== null || !!rootWorkflow);
  const openRootWorkflow = (id: string) =>
    setPickedWorkflow({ project: projectGeneration, id });
  // Entering a factory closes any single workflow, so leaving it returns to
  // the factories page rather than to that workflow.
  const openFactory = (scope: FactoryFilterValue) => {
    setPickedWorkflow(null);
    setFactoryFilter(scope);
  };

  const factoryWorkflows = useMemo(
    () =>
      summary && factoryFilter !== null
        ? filterByFactory(summary.workflows, factoryFilter)
        : null,
    [summary, factoryFilter]
  );
  const scopedSummary = useMemo(
    () =>
      summary && factoryWorkflows
        ? { ...summary, workflows: factoryWorkflows }
        : summary,
    [summary, factoryWorkflows]
  );
  // The canvas: the starting workflow or the factory's workflows, plus any
  // brought on from outside, in project order.
  const extraIds = extras[scopeKey];
  const graphWorkflows = useMemo(() => {
    if (!showFlow || !summary) return [];
    const starting = rootWorkflow ? [rootWorkflow] : (factoryWorkflows ?? []);
    const ids = new Set([...starting.map((wf) => wf.id), ...(extraIds ?? [])]);
    return summary.workflows.filter((workflow) => ids.has(workflow.id));
  }, [showFlow, summary, rootWorkflow, factoryWorkflows, extraIds]);
  // A factory draws stations; a single workflow draws its steps.
  const expandedIds = expanded[scopeKey];
  const flowView = useMemo<FlowViewOptions | undefined>(
    () =>
      summary && factoryWorkflows
        ? {
            expanded: new Set(expandedIds ?? []),
            entries: factoryEntries(factoryWorkflows, summary.workflows),
          }
        : undefined,
    [summary, factoryWorkflows, expandedIds]
  );
  const graphCamera = useMemo(() => {
    const saved = cameras.get(scopeKey) ?? { current: null };
    cameras.set(scopeKey, saved);
    return saved;
  }, [cameras, scopeKey]);

  // If a realtime update removes the selected factory from the project, return
  // to the factories page instead of leaving a value with no option.
  useEffect(() => {
    if (
      factoryFilter !== null &&
      summary &&
      !factoryScopeExists(summary.workflows, factoryFilter)
    ) {
      setFactoryFilter(null);
    }
  }, [factoryFilter, setFactoryFilter, summary]);

  // Route configs label the edges leaving route steps with their decisions.
  // PipelineSummary carries no step config, so read the route steps drawn at
  // step level through the shared per-step cache (realtime updates refresh it).
  const routeStepIds = useMemo(
    () =>
      graphWorkflows
        .filter((wf) => !flowView || flowView.expanded.has(wf.id))
        .flatMap((workflow) =>
          workflow.workflow_steps
            .filter((step) => step.step_type === "route")
            .map((step) => step.id)
        ),
    [graphWorkflows, flowView]
  );
  const routeSteps = useSteps(routeStepIds);
  const routeConfigsKey = JSON.stringify(
    routeSteps.map((step) =>
      step?.step_type === "route"
        ? ((step.config as RouteConfig | null)?.route_config ?? null)
        : null
    )
  );
  const routeConfigs = useMemo(() => {
    const configs = JSON.parse(routeConfigsKey) as (JsonValue | null)[];
    return new Map(routeStepIds.map((id, index) => [id, configs[index]]));
  }, [routeConfigsKey, routeStepIds]);

  // A selection from another factory should not remain open beside a scoped
  // canvas. The global host owns the panel, so close through the shared store.
  useEffect(() => {
    if (!entitySelection || entitySelection.type === "task") return;
    const workflows = showFlow ? graphWorkflows : scopedSummary?.workflows;
    if (!workflows) return;
    const workflowId = entitySelection.workflowId;
    if (
      workflowId &&
      !workflows.some((workflow) => workflow.id === workflowId)
    ) {
      useEntityPanelStore.getState().close();
    }
  }, [entitySelection, showFlow, graphWorkflows, scopedSummary]);

  const readySummary = isLoading || error ? null : summary;
  const factoryLabel =
    factoryFilter === null
      ? null
      : isNoFactoryScope(factoryFilter)
        ? "No Factory"
        : factoryFilter;
  const scopeLabel =
    factoryLabel ??
    (rootWorkflow ? rootWorkflow.name || "Unnamed workflow" : null);
  const pageTitle =
    onRootPage || !scopeLabel ? "Workflow factories" : scopeLabel;
  const closeScope = () =>
    factoryFilter !== null ? setFactoryFilter(null) : setPickedWorkflow(null);

  return (
    <main className="uv-main">
      <header className="uv-head">
        <div className="uv-name">
          {scopeLabel && (
            <nav className="crumb uv-crumb" aria-label="Breadcrumb">
              <button
                type="button"
                className="uv-crumb-back"
                onClick={closeScope}
              >
                Factories
              </button>
              <span aria-hidden="true">/</span>
              <span className="uv-crumb-current" aria-current="page">
                {scopeLabel}
              </span>
            </nav>
          )}
          <h1>{pageTitle}</h1>
        </div>
        <div className="uv-controls">
          {/* This box highlights matches on the canvas; finding and opening a
              workflow, factory or task goes through ⌘K ("/" opens it scoped
              to workflows here). The board's search button opens ⌘K too. */}
          <div className="uv-search">
            {!showBoard && (
              <SearchInput
                value={query}
                onChange={setQuery}
                placeholder={
                  showFlow
                    ? "Find a step or workflow…"
                    : "Find a factory or workflow…"
                }
              />
            )}
          </div>
          {/* Before a canvas is open, the factories page offers this choice. */}
          {showFlow && rootWorkflow && summary && (
            <Dropdown
              aria-label="Starting workflow"
              searchPlaceholder="Search workflows…"
              value={rootWorkflow.id}
              options={[
                { value: "", label: "Choose a workflow" },
                ...summary.workflows.map((workflow) => ({
                  value: workflow.id,
                  label: workflow.name || "Unnamed workflow",
                })),
              ]}
              onChange={(id) =>
                setPickedWorkflow(
                  id ? { project: projectGeneration, id } : null
                )
              }
            />
          )}
          {/* The factories page is itself the factory picker; the dropdown
              waits for the workflows its options come from. */}
          {summary && !onRootPage && (
            <FactoryFilter
              id="atlas-factory-filter"
              workflows={summary?.workflows ?? []}
              value={factoryFilter}
              onChange={openFactory}
            />
          )}
          {factoryFilter !== null && (
            <SegmentedControl<AtlasView>
              ariaLabel="Workflow view"
              options={VIEW_OPTIONS}
              value={view}
              onChange={setView}
            />
          )}
        </div>
      </header>

      <div className="uv-canvas">
        {isLoading && (
          <div className="uv-loading">
            <div className="sp" />
            Loading workflows…
          </div>
        )}

        {error && <div className="uv-empty">{error}</div>}

        {onRootPage && readySummary && (
          <FactoriesPage
            summary={readySummary}
            query={query}
            recentFactory={lastFactory}
            onOpenFactory={openFactory}
            onOpenWorkflow={openRootWorkflow}
          />
        )}

        {showFlow && readySummary && graphWorkflows.length === 0 && (
          <div className="uv-empty">No workflows to draw</div>
        )}

        {showFlow && readySummary && graphWorkflows.length > 0 && (
          <ScopedMachineGraph
            key={scopeKey}
            cameraSnapshot={graphCamera}
            summary={readySummary}
            routeConfigs={routeConfigs}
            workflows={graphWorkflows}
            scope={scopeKey}
            query={query}
            onOpen={showSteps}
            flowView={flowView}
            onToggle={flowView ? toggleSteps : undefined}
          />
        )}

        {showBoard && (
          <div className="uv-kanban" data-no-pan>
            <KanbanBoard factoryName={factoryFilter} />
          </div>
        )}

        {/* Run Console — docked over the canvas so it persists across view
            changes. Reads the live task list; its surfaces carry `data-no-pan`
            so dragging them never pans the world. */}
        {!onRootPage && (
          <RunConsole summary={scopedSummary} factoryName={factoryFilter} />
        )}
      </div>

      {showFlow && <KindLegend />}

      {/* The global entity host renders the one workflow/step inspector. */}
    </main>
  );
}
