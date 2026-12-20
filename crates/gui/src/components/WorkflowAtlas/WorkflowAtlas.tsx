import { useCallback, useEffect, useMemo, useState } from "react";
import type { JsonValue, PipelineSummary, PipelineWorkflow, RouteConfig } from "../../bindings";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { useShellHeader } from "../../hooks/useShellHeader";
import { useSteps } from "../../hooks/useStep";
import { isWorkflowEntity } from "../../stores/panels";
import { useProjectScopeGeneration } from "../../stores/projectSelection";
import { useSelectedProjectEntitySelection } from "../../stores/uiSelectors";
import { useUIStore } from "../../stores/uiStore";
import {
  factoryScopeExists,
  factoryScopeOf,
  filterByFactory,
  isNoFactoryScope,
  type FactoryFilterValue,
} from "../../utils/workflowFactory";
import { Button } from "../atoms/Button";
import { FactoryFilter } from "../FactoryFilter";
import { draftFactoryName } from "../WorkflowPanel/workflowFields";
import { KanbanBoard } from "../KanbanBoard";
import { Dropdown } from "../molecules/Dropdown";
import { SearchInput } from "../molecules/SearchInput";
import { SegmentedControl, type SegmentedOption } from "../molecules/SegmentedControl";
import { factoryEntries, type FlowViewOptions } from "./adapter/buildMachineFlow";
import { FactoriesPage } from "./FactoriesPage";
import type { PanZoomTransform } from "./hooks/usePanZoom";
import { KindLegend } from "./KindLegend";
import { RunConsole } from "./RunConsole";
import { ScopedMachineGraph } from "./ScopedMachineGraph";
import "./WorkflowAtlas.css";

export type AtlasView = "flow" | "board";

const VIEW_OPTIONS: ReadonlyArray<SegmentedOption<AtlasView>> = [
  { value: "flow", label: "Flow" },
  { value: "board", label: "Board" },
];

type ScopedIds = Record<string, string[]>;

const withId = (ids: ScopedIds, scope: string, id: string): ScopedIds => {
  const current = ids[scope] ?? [];
  return current.includes(id) ? ids : { ...ids, [scope]: [...current, id] };
};

function useRouteConfigs(graphWorkflows: readonly PipelineWorkflow[], flowView: FlowViewOptions | undefined) {
  const routeStepIds = useMemo(
    () =>
      graphWorkflows
        .filter((wf) => !flowView || flowView.expanded.has(wf.id))
        .flatMap((wf) => wf.workflow_steps.filter((s) => s.step_type === "route").map((s) => s.id)),
    [graphWorkflows, flowView],
  );
  const routeSteps = useSteps(routeStepIds);
  const key = JSON.stringify(
    routeSteps.map((s) => (s?.step_type === "route" ? ((s.config as RouteConfig | null)?.route_config ?? null) : null)),
  );
  return useMemo(() => {
    const configs = JSON.parse(key) as (JsonValue | null)[];
    return new Map(routeStepIds.map((id, i) => [id, configs[i] ?? null]));
  }, [key, routeStepIds]);
}

function AtlasHeader({
  scopeLabel, pageTitle, showBoard, showFlow, onRootPage, query, setQuery,
  rootWorkflow, summary, factoryFilter, view, setView, closeScope, openFactory, onPickWorkflow,
}: {
  scopeLabel: string | null;
  pageTitle: string;
  showBoard: boolean;
  showFlow: boolean;
  onRootPage: boolean;
  query: string;
  setQuery: (text: string) => void;
  rootWorkflow: PipelineWorkflow | undefined;
  summary: PipelineSummary | null;
  factoryFilter: FactoryFilterValue;
  view: AtlasView;
  setView: (v: AtlasView) => void;
  closeScope: () => void;
  openFactory: (scope: FactoryFilterValue) => void;
  onPickWorkflow: (id: string) => void;
}) {
  return (
    <header className="uv-head">
      <div className="uv-name">
        {scopeLabel && (
          <nav className="crumb uv-crumb" aria-label="Breadcrumb">
            <button type="button" className="uv-crumb-back" onClick={closeScope}>Factories</button>
            <span aria-hidden="true">/</span>
            <span className="uv-crumb-current" aria-current="page">{scopeLabel}</span>
          </nav>
        )}
        <h1>{pageTitle}</h1>
      </div>
      <div className="uv-controls">
        <div className="uv-search">
          {!showBoard && (
            <SearchInput
              value={query}
              onChange={setQuery}
              placeholder={showFlow ? "Find a step or workflow…" : "Find a factory or workflow…"}
            />
          )}
        </div>
        {showFlow && rootWorkflow && summary && (
          <Dropdown
            aria-label="Starting workflow"
            searchPlaceholder="Search workflows…"
            value={rootWorkflow.id}
            options={[
              { value: "", label: "Choose a workflow" },
              ...summary.workflows.map((wf) => ({ value: wf.id, label: wf.name || "Unnamed workflow" })),
            ]}
            onChange={onPickWorkflow}
          />
        )}
        {summary && !onRootPage && (
          <FactoryFilter id="atlas-factory-filter" workflows={summary.workflows} value={factoryFilter} onChange={openFactory} />
        )}
        {factoryFilter !== null && (
          <SegmentedControl<AtlasView> ariaLabel="Workflow view" options={VIEW_OPTIONS} value={view} onChange={setView} />
        )}
      </div>
    </header>
  );
}

function useAtlasScopeState(summary: PipelineSummary | null, projectGeneration: number) {
  const [view, setView] = useState<AtlasView>("flow");
  const factoryFilter = useUIStore((s) => s.project.factoryName);
  const setFactoryFilter = useUIStore((s) => s.setFactoryName);
  const lastFactory = useUIStore((s) => s.project.lastFactoryName);
  const [pickedWorkflow, setPickedWorkflow] = useState<{ project: number; id: string } | null>(null);
  const rootWorkflow =
    factoryFilter === null && pickedWorkflow?.project === projectGeneration
      ? summary?.workflows.find((wf) => wf.id === pickedWorkflow.id)
      : undefined;
  const scopeKey = JSON.stringify([projectGeneration, factoryFilter, rootWorkflow?.id]);
  const [extras, setExtras] = useState<ScopedIds>({});
  const [expanded, setExpanded] = useState<ScopedIds>({});
  const [queries, setQueries] = useState<Record<string, string>>({});
  const cameras = useMemo(() => new Map<string, { current: PanZoomTransform | null }>(), [projectGeneration]);
  const graphCamera = useMemo(() => {
    const saved = cameras.get(scopeKey) ?? { current: null };
    cameras.set(scopeKey, saved);
    return saved;
  }, [cameras, scopeKey]);

  const showSteps = useCallback((wfId: string) => {
    setExtras((c) => withId(c, scopeKey, wfId));
    setExpanded((c) => withId(c, scopeKey, wfId));
  }, [scopeKey]);
  const toggleSteps = useCallback((wfId: string) => {
    setExpanded((c) => {
      const ids = c[scopeKey] ?? [];
      return ids.includes(wfId) ? { ...c, [scopeKey]: ids.filter((id) => id !== wfId) } : withId(c, scopeKey, wfId);
    });
  }, [scopeKey]);

  return {
    view, setView, factoryFilter, setFactoryFilter, lastFactory,
    pickedWorkflow, setPickedWorkflow, rootWorkflow, scopeKey,
    extras, expanded, query: queries[scopeKey] ?? "",
    setQuery: (text: string) => { setQueries((c) => ({ ...c, [scopeKey]: text })); },
    graphCamera, showSteps, toggleSteps,
  };
}

export function WorkflowAtlas() {
  const projectGeneration = useProjectScopeGeneration();
  const { summary, isLoading, error } = usePipelineSummary();
  const st = useAtlasScopeState(summary, projectGeneration);
  const entitySelection = useSelectedProjectEntitySelection();
  const openWorkflowDraft = useUIStore((s) => s.openWorkflowDraft);
  const draftFactory = draftFactoryName(st.factoryFilter);

  const headerActions = useMemo(() => (
    <Button size="sm" variant="primary" data-testid="atlas-new-workflow" onClick={() => { openWorkflowDraft(draftFactory); }}>
      New workflow
    </Button>
  ), [openWorkflowDraft, draftFactory]);
  useShellHeader(headerActions);

  const onRootPage = summary !== null && st.factoryFilter === null && !st.rootWorkflow;
  const showBoard = st.view === "board" && st.factoryFilter !== null;
  const showFlow = !showBoard && (st.factoryFilter !== null || Boolean(st.rootWorkflow));
  const openFactory = (scope: FactoryFilterValue) => { st.setPickedWorkflow(null); st.setFactoryFilter(scope); };

  const factoryWorkflows = useMemo(
    () => (summary && st.factoryFilter !== null ? filterByFactory(summary.workflows, st.factoryFilter) : null),
    [summary, st.factoryFilter],
  );
  const scopedSummary = useMemo(
    () => (summary && factoryWorkflows ? { ...summary, workflows: factoryWorkflows } : summary),
    [summary, factoryWorkflows],
  );
  const extraIds = st.extras[st.scopeKey];
  const graphWorkflows = useMemo(() => {
    if (!showFlow || !summary) return [];
    const starting = st.rootWorkflow ? [st.rootWorkflow] : (factoryWorkflows ?? []);
    const ids = new Set([...starting.map((wf) => wf.id), ...(extraIds ?? [])]);
    return summary.workflows.filter((wf) => ids.has(wf.id));
  }, [showFlow, summary, st.rootWorkflow, factoryWorkflows, extraIds]);

  const expandedIds = st.expanded[st.scopeKey];
  const flowView = useMemo<FlowViewOptions | undefined>(
    () =>
      summary && factoryWorkflows
        ? { expanded: new Set(expandedIds ?? []), entries: factoryEntries(factoryWorkflows, summary.workflows) }
        : undefined,
    [summary, factoryWorkflows, expandedIds],
  );
  const routeConfigs = useRouteConfigs(graphWorkflows, flowView);

  useEffect(() => {
    if (st.factoryFilter !== null && summary && !factoryScopeExists(summary.workflows, st.factoryFilter)) {
      st.setFactoryFilter(null);
    }
  }, [st, summary]);

  useEffect(() => {
    if (!isWorkflowEntity(entitySelection) || !entitySelection.workflowId) return;
    const workflows = showFlow ? graphWorkflows : scopedSummary?.workflows;
    if (!workflows || workflows.some((wf) => wf.id === entitySelection.workflowId)) return;

    const selected = summary?.workflows.find((wf) => wf.id === entitySelection.workflowId);
    if (selected && st.factoryFilter !== null) st.setFactoryFilter(factoryScopeOf(selected.factory_name));
    else useUIStore.getState().close();
  }, [entitySelection, showFlow, graphWorkflows, scopedSummary, summary, st]);

  const readySummary = isLoading || error ? null : summary;
  const factoryLabel = st.factoryFilter === null ? null : isNoFactoryScope(st.factoryFilter) ? "No Factory" : st.factoryFilter;
  const scopeLabel = factoryLabel ?? (st.rootWorkflow ? st.rootWorkflow.name || "Unnamed workflow" : null);
  const pageTitle = onRootPage || !scopeLabel ? "Workflow factories" : scopeLabel;

  return (
    <main className="uv-main">
      <AtlasHeader
        scopeLabel={scopeLabel} pageTitle={pageTitle} showBoard={showBoard} showFlow={showFlow}
        onRootPage={onRootPage} query={st.query} setQuery={st.setQuery} rootWorkflow={st.rootWorkflow}
        summary={summary} factoryFilter={st.factoryFilter} view={st.view} setView={st.setView}
        closeScope={() => { if (st.factoryFilter !== null) st.setFactoryFilter(null); else st.setPickedWorkflow(null); }}
        openFactory={openFactory}
        onPickWorkflow={(id) => { st.setPickedWorkflow(id ? { project: projectGeneration, id } : null); }}
      />
      <div className="uv-canvas">
        {isLoading && <div className="uv-loading"><div className="sp" />Loading workflows…</div>}
        {error && <div className="uv-empty">{error}</div>}
        {onRootPage && readySummary && (
          <FactoriesPage
            summary={readySummary} query={st.query} recentFactory={st.lastFactory}
            onOpenFactory={openFactory}
            onOpenWorkflow={(id) => { st.setPickedWorkflow({ project: projectGeneration, id }); }}
          />
        )}
        {showFlow && readySummary && graphWorkflows.length === 0 && <div className="uv-empty">No workflows to draw</div>}
        {showFlow && readySummary && graphWorkflows.length > 0 && (
          <ScopedMachineGraph
            key={st.scopeKey} cameraSnapshot={st.graphCamera} summary={readySummary}
            routeConfigs={routeConfigs} workflows={graphWorkflows} scope={st.scopeKey}
            query={st.query} onOpen={st.showSteps}
            {...(flowView !== undefined ? { flowView, onToggle: st.toggleSteps } : {})}
          />
        )}
        {showBoard && st.factoryFilter !== null && (
          <div className="uv-kanban" data-no-pan><KanbanBoard factoryName={st.factoryFilter} /></div>
        )}
        {!onRootPage && <RunConsole summary={scopedSummary} factoryName={st.factoryFilter} />}
      </div>
      {showFlow && <KindLegend />}
    </main>
  );
}
