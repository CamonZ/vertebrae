import { useEffect, useMemo, useState } from "react";
import type { JsonValue, PipelineSummary, PipelineWorkflow, RouteConfig } from "../../bindings";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { useShellHeader } from "../../hooks/useShellHeader";
import { useStepDetails } from "../../hooks/useStep";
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
import { factoryEntries } from "./adapter/buildMachineFlow";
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

function useRouteConfigs(graphWorkflows: readonly PipelineWorkflow[]) {
  const routeStepIds = useMemo(
    () =>
      graphWorkflows.flatMap((wf) => wf.workflow_steps.filter((s) => s.step_type === "route").map((s) => s.id)),
    [graphWorkflows],
  );
  const { steps: routeSteps, isLoading } = useStepDetails(routeStepIds);
  const key = JSON.stringify(
    isLoading ? [] : routeSteps.map((s) => (s?.step_type === "route" ? ((s.config as RouteConfig | null)?.route_config ?? null) : null)),
  );
  const routeConfigs = useMemo(() => {
    const configs = JSON.parse(key) as (JsonValue | null)[];
    return new Map(routeStepIds.map((id, i) => [id, configs[i] ?? null]));
  }, [key, routeStepIds]);

  return { routeConfigs, isLoading };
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
  const [queries, setQueries] = useState<Record<string, string>>({});
  const cameras = useMemo(() => new Map<string, { current: PanZoomTransform | null }>(), [projectGeneration]);
  const graphCamera = useMemo(() => {
    const saved = cameras.get(scopeKey) ?? { current: null };
    cameras.set(scopeKey, saved);
    return saved;
  }, [cameras, scopeKey]);

  return {
    view, setView, factoryFilter, setFactoryFilter, lastFactory,
    pickedWorkflow, setPickedWorkflow, rootWorkflow, scopeKey,
    query: queries[scopeKey] ?? "",
    setQuery: (text: string) => { setQueries((c) => ({ ...c, [scopeKey]: text })); },
    graphCamera,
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
  const openFactory = (scope: FactoryFilterValue) => {
    st.setPickedWorkflow(null);
    useUIStore.getState().openFactory(scope, summary?.workflows ?? []);
  };
  const pickWorkflow = (id: string) => { st.setPickedWorkflow({ project: projectGeneration, id }); };

  const followHandoff = (workflowId: string) => {
    const factory = summary?.workflows.find((wf) => wf.id === workflowId)?.factory_name ?? null;

    openFactory(factory);
    if (factory === null) pickWorkflow(workflowId);

    useUIStore.getState().openWorkflow(workflowId);
  };

  const factoryWorkflows = useMemo(
    () => (summary && st.factoryFilter !== null ? filterByFactory(summary.workflows, st.factoryFilter) : null),
    [summary, st.factoryFilter],
  );
  const scopedSummary = useMemo(
    () => (summary && factoryWorkflows ? { ...summary, workflows: factoryWorkflows } : summary),
    [summary, factoryWorkflows],
  );
  const graphWorkflows = useMemo(() => {
    if (!showFlow || !summary) return [];
    return st.rootWorkflow ? [st.rootWorkflow] : (factoryWorkflows ?? []);
  }, [showFlow, summary, st.rootWorkflow, factoryWorkflows]);

  const entries = useMemo(
    () => (summary && factoryWorkflows ? factoryEntries(factoryWorkflows, summary.workflows) : undefined),
    [summary, factoryWorkflows],
  );
  const { routeConfigs, isLoading: routesLoading } = useRouteConfigs(graphWorkflows);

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
        onPickWorkflow={(id) => { if (id) pickWorkflow(id); else st.setPickedWorkflow(null); }}
      />
      <div className="uv-canvas">
        {isLoading && <div className="uv-loading"><div className="sp" />Loading workflows…</div>}
        {error && <div className="uv-empty">{error}</div>}
        {onRootPage && readySummary && (
          <FactoriesPage
            summary={readySummary} query={st.query} recentFactory={st.lastFactory}
            onOpenFactory={openFactory}
            onOpenWorkflow={pickWorkflow}
          />
        )}
        {showFlow && readySummary && graphWorkflows.length === 0 && <div className="uv-empty">No workflows to draw</div>}
        {showFlow && readySummary && !entries && routesLoading && (
          <div className="uv-loading" role="status">Laying out step graph…</div>
        )}
        {showFlow && readySummary && graphWorkflows.length > 0 && (entries || !routesLoading) && (
          <ScopedMachineGraph
            key={st.scopeKey} cameraSnapshot={st.graphCamera} summary={readySummary}
            routeConfigs={routeConfigs} workflows={graphWorkflows} scope={st.scopeKey}
            query={st.query} onOpen={followHandoff}
            {...(entries !== undefined ? { entries } : {})}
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
