import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { commands, type PipelineSummary } from "../../bindings";
import { paneAttributes } from "../../panes/paneAttributes";
import { onRowsKeyDown, openingRow } from "../../panes/rows";
import { useGlassPanel } from "../../hooks/useGlassPanel";
import { useTaskLocation } from "../../hooks/useTaskLocation";
import { useActiveTaskRunsForTasks } from "../../hooks/useTaskRuns";
import { useSelectedProjectTaskId } from "../../stores/uiSelectors";
import { useUIStore } from "../../stores/uiStore";
import { taskLocationWorkflowLabel } from "../../utils/taskLocation";
import { filterByFactory, type FactoryFilterValue } from "../../utils/workflowFactory";
import { CloseIcon, IconButton, PlayIcon, StopIcon } from "../panels";
import { Glyph, IdChip } from "../shared/HearthPrimitives";
import { useRunConsoleTasks } from "./hooks/useRunConsoleTasks";
import { kindClass } from "./inspector/selection";
import { miniPipeline, runtimeSince, splitRunConsole, type RunConsoleRow } from "./runConsoleData";
import "./RunConsole.css";

const RUN_ALL_HEAD = 6;
const TICK_MS = 1000;
const MIN_WIDTH = 300;
const MAX_WIDTH = 620;
const DEFAULT_WIDTH = 354;
const RESIZE_STEP = 16;
const WIDTH_STORAGE_KEY = "atlas.runConsole.width";

type ConsoleTab = "ready" | "running";

const SEARCH_ICON = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
    <circle cx="11" cy="11" r="7" />
    <line x1="21" y1="21" x2="16.5" y2="16.5" />
  </svg>
);

const BOLT_ICON = (
  <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor">
    <path d="M13 2L3 14h8l-1 8 10-12h-8z" />
  </svg>
);

function useResizableWidth(panelRef: React.RefObject<HTMLDivElement | null>) {
  const [panelWidth, setPanelWidth] = useState<number>(() => {
    if (typeof window === "undefined") return DEFAULT_WIDTH;
    const stored = parseInt(localStorage.getItem(WIDTH_STORAGE_KEY) ?? "", 10);
    return Number.isNaN(stored) ? DEFAULT_WIDTH : Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, stored));
  });
  const [isResizing, setIsResizing] = useState(false);

  useEffect(() => {
    if (typeof window !== "undefined") localStorage.setItem(WIDTH_STORAGE_KEY, String(panelWidth));
  }, [panelWidth]);

  useEffect(() => {
    if (!isResizing) return;
    const onMove = (e: MouseEvent) => {
      const left = panelRef.current?.getBoundingClientRect().left ?? 0;
      setPanelWidth(Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, e.clientX - left)));
    };
    const onUp = () => { setIsResizing(false); };
    document.addEventListener("mousemove", onMove);
    document.addEventListener("mouseup", onUp);
    document.body.style.userSelect = "none";
    document.body.style.cursor = "ew-resize";
    return () => {
      document.removeEventListener("mousemove", onMove);
      document.removeEventListener("mouseup", onUp);
      document.body.style.userSelect = "";
      document.body.style.cursor = "";
    };
  }, [isResizing, panelRef]);

  return { panelWidth, setPanelWidth, isResizing, setIsResizing };
}

function Row({
  row, tab, summary, selected, now, onRun, onStop, onSelect,
}: {
  row: RunConsoleRow;
  tab: ConsoleTab;
  summary: PipelineSummary | null;
  selected: boolean;
  now: number;
  onRun: (taskId: string) => void;
  onStop: (taskId: string) => void;
  onSelect: (taskId: string) => void;
}) {
  const { task } = row;
  const location = useTaskLocation(task);
  const isRunning = tab === "running";
  const segments = useMemo(() => miniPipeline(task, summary, isRunning), [task, summary, isRunning]);
  const meta = isRunning
    ? runtimeSince(row.startedAt, now)
    : location.status !== "unassigned"
      ? taskLocationWorkflowLabel(location)
      : null;

  return (
    <div {...openingRow(task.id)} tabIndex={0} aria-current={selected} className={"rc-row" + (selected ? " sel" : "")} onClick={() => { onSelect(task.id); }} data-testid="rc-row">
      <div className="rc-main">
        <div className="rc-top">
          <Glyph level={task.level} accent={isRunning} />
          <IdChip id={task.id} taskKey={task.key} kind="task" level={task.level} testId="rc-row-id" />
          {meta && <span className="rc-meta">{meta}</span>}
        </div>
        <div className="rc-title">{task.title}</div>
        {segments.length > 0 && (
          <div className="rc-pipe" data-testid="rc-pipe">
            {segments.map((seg, i) => <span key={i} className={`rc-seg ${kindClass(seg.kind)} ${seg.state}`} />)}
          </div>
        )}
      </div>
      <button
        className={isRunning ? "rc-act stop" : "rc-act run"}
        title={isRunning ? "Stop run" : "Run this task"}
        aria-label={isRunning ? "Stop run" : "Run task"}
        onClick={(e) => {
          e.stopPropagation();
          if (isRunning) onStop(task.id);
          else onRun(task.id);
        }}
      >
        {isRunning ? <StopIcon /> : <PlayIcon />}
      </button>
    </div>
  );
}

export interface RunConsoleProps {
  summary: PipelineSummary | null;
  factoryName?: FactoryFilterValue;
}

export function RunConsole({ summary, factoryName = null }: RunConsoleProps) {
  const { tasks } = useRunConsoleTasks();
  const scopedTasks = useMemo(() => {
    if (factoryName === null || !summary) return tasks;
    const wfIds = new Set(filterByFactory(summary.workflows, factoryName).map((wf) => wf.id));
    return tasks.filter((t) => t.workflow_id != null && wfIds.has(t.workflow_id));
  }, [factoryName, summary, tasks]);
  const { activeRunsByTaskId } = useActiveTaskRunsForTasks(scopedTasks.map((t) => t.id));

  const [open, setOpen] = useState(false);
  const [tab, setTab] = useState<ConsoleTab>("ready");
  const [query, setQuery] = useState("");
  const openTask = useUIStore((s) => s.openTask);
  const selectedTaskId = useSelectedProjectTaskId();
  const [now, setNow] = useState(() => Date.now());
  const panelRef = useRef<HTMLDivElement>(null);
  const { panelWidth, setPanelWidth, isResizing, setIsResizing } = useResizableWidth(panelRef);
  const { focusProps } = useGlassPanel({ id: "run-console", isOpen: open, onClose: () => { setOpen(false); } });

  useEffect(() => {
    if (!open) return;
    const id = setInterval(() => { setNow(Date.now()); }, TICK_MS);
    return () => { clearInterval(id); };
  }, [open]);

  const { running, ready } = useMemo(() => splitRunConsole(scopedTasks, activeRunsByTaskId), [activeRunsByTaskId, scopedTasks]);
  const q = query.trim().toLowerCase();
  const matches = useCallback((row: RunConsoleRow) => {
    if (!q) return true;
    const t = row.task;
    return (
      t.title.toLowerCase().includes(q) ||
      t.id.toLowerCase().includes(q) ||
      (t.key?.toLowerCase().includes(q) ?? false) ||
      (t.tags ?? []).some((g) => g.toLowerCase().includes(q))
    );
  }, [q]);

  const runningRows = useMemo(() => running.filter(matches), [running, matches]);
  const readyRows = useMemo(() => ready.filter(matches), [ready, matches]);
  const list = tab === "running" ? runningRows : readyRows;

  const onRun = useCallback((taskId: string) => {
    setTab("running");
    void commands.runWorkflow(taskId, null);
  }, []);
  const onStop = useCallback((taskId: string) => {
    void commands.stopRun({ task_run_id: null, task_id: taskId });
  }, []);
  const onRunAll = useCallback(() => {
    const head = readyRows.slice(0, RUN_ALL_HEAD);
    if (head.length === 0) return;
    setTab("running");
    void Promise.all(head.map((r) => commands.runWorkflow(r.task.id, null)));
  }, [readyRows]);

  if (!open) {
    return (
      <button
        className="rc-fab" data-no-pan onClick={() => { setOpen(true); }}
        title="Open run controls" aria-label="Open run console" data-testid="run-console-fab"
      >
        <span className="rc-fab-ico">{BOLT_ICON}</span>
        <span className="rc-fab-label">Runs</span>
        {running.length > 0 && <span className="rc-fab-count"><span className="pulse" />{running.length}</span>}
      </button>
    );
  }

  return (
    <div {...paneAttributes("run-console")} onKeyDown={onRowsKeyDown} ref={panelRef} className="rc" style={{ width: `${String(panelWidth)}px` }} data-no-pan data-testid="run-console" {...focusProps}>
      <div className="rc-hd">
        <div className="rc-hd-top">
          <span className="rc-eyebrow"><span className="ember" />Run console</span>
          <IconButton onClick={() => { setOpen(false); }} ariaLabel="Collapse run console" title="Collapse"><CloseIcon /></IconButton>
        </div>
        <div className="rc-tabs" role="tablist">
          {(["ready", "running"] as const).map((t) => (
            <button key={t} role="tab" aria-selected={tab === t} className={"rc-tab" + (tab === t ? " on" : "")} onClick={() => { setTab(t); }}>
              {t === "ready" ? "Ready" : "Running"}<span className="n">{t === "ready" ? ready.length : running.length}</span>
            </button>
          ))}
        </div>
        <div className="rc-search">
          {SEARCH_ICON}
          <input value={query} onChange={(e) => { setQuery(e.target.value); }} placeholder="Filter tasks by name, id, tag…" aria-label="Filter tasks" />
        </div>
      </div>
      <div className="rc-list">
        {list.length === 0 ? (
          <div className="rc-empty">{tab === "running" ? "No runs in flight." : "No ready tasks match."}</div>
        ) : (
          list.map((row) => (
            <Row key={row.task.id} row={row} tab={tab} summary={summary} selected={selectedTaskId === row.task.id} now={now} onRun={onRun} onStop={onStop} onSelect={openTask} />
          ))
        )}
      </div>
      <div className="rc-ft">
        <span className="rc-ag"><b>{running.length}</b> running <span className="dot">·</span> <b>{ready.length}</b> ready</span>
        {tab === "ready" && readyRows.length > 0 && <button className="rc-runall" onClick={onRunAll}>{BOLT_ICON}Run all</button>}
      </div>
      <div
        className="rc-resize-handle" role="separator" aria-orientation="vertical" aria-label="Resize run console"
        aria-valuenow={panelWidth} aria-valuemin={MIN_WIDTH} aria-valuemax={MAX_WIDTH} tabIndex={0}
        data-resizing={isResizing || undefined}
        onMouseDown={(e) => { e.preventDefault(); setIsResizing(true); }}
        onKeyDown={(e) => {
          if (e.key === "ArrowRight") setPanelWidth((w) => Math.min(MAX_WIDTH, w + RESIZE_STEP));
          else if (e.key === "ArrowLeft") setPanelWidth((w) => Math.max(MIN_WIDTH, w - RESIZE_STEP));
        }}
      />
    </div>
  );
}
