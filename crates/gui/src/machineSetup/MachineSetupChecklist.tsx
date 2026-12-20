import { useState, type ReactNode } from "react";
import { Icon } from "../components/atoms/Icon";
import { Spinner } from "../components/Spinner";
import { AgentsFix } from "./AgentsFix";
import { AssetsFix } from "./AssetsFix";
import { BackendFix } from "./BackendFix";
import { DaemonFix } from "./DaemonFix";
import { focusRow, ROW_ORDER, rowState, type RowKey, type RowState } from "./machineChecklist";
import { ROW_TITLES, rowSummary } from "./rowSummary";
import { ToolsFix } from "./ToolsFix";
import { useLocalRuntimes, useMachineSetup, type Activity, type MachineSetup } from "./useMachineSetup";

const STATE_LABELS: Record<RowState, string> = {
  checking: "Checking",
  waiting: "Waiting",
  missing: "Needs setup",
  working: "Working",
  ready: "Ready",
  error: "Failed",
};

const STATE_TONES: Record<RowState, string> = {
  checking: "text-[var(--color-fg-mute)]",
  waiting: "text-[var(--color-fg-mute)]",
  missing: "text-[var(--color-warn)]",
  working: "text-[var(--color-accent)]",
  ready: "text-[var(--color-ok)]",
  error: "text-[var(--color-err)]",
};

function rowActivity(setup: MachineSetup, row: RowKey): Activity {
  switch (row) {
    case "tools": return setup.tools.activity;
    case "agents": return setup.agents.activity;
    case "daemon": return setup.daemon.activity;
    case "assets": return setup.assets.activity;
    case "backend": {
      const { localActivity, connectActivity } = setup.backend;
      return localActivity.status === "idle" ? connectActivity : localActivity;
    }
  }
}

function visibleState(probeState: RowState, activity: Activity): RowState {
  if (activity.status === "working") return "working";
  if (activity.status === "failed") return "error";

  return probeState;
}

function StateMark({ state }: { state: RowState }) {
  if (state === "checking" || state === "working") return <Spinner className="h-3.5 w-3.5" />;

  if (state === "ready") {
    return (
      <Icon size="sm">
        <path d="m5 12 4 4L19 6" />
      </Icon>
    );
  }

  if (state === "waiting") return <span aria-hidden className="block h-2 w-2 rounded-full border border-current" />;

  return <span aria-hidden className="block h-2 w-2 rounded-full bg-current" />;
}

function ChecklistRow({ row, state, focused, summary, children }: {
  row: RowKey; state: RowState; focused: boolean; summary: string | null; children: ReactNode;
}) {
  const [expanded, setExpanded] = useState<boolean | null>(null);
  const open = expanded ?? (focused || state === "working" || state === "error");
  const bodyId = `machine-row-${row}-body`;

  return (
    <li className="border-b border-[var(--color-line)] last:border-b-0" data-testid={`machine-row-${row}`} data-state={state}>
      <button
        type="button"
        className="grid w-full grid-cols-[1.25rem_11rem_minmax(0,1fr)_6rem_1rem] items-center gap-3 py-3 text-left"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => { setExpanded(!open); }}
      >
        <span className={`flex h-5 w-5 items-center justify-center ${STATE_TONES[state]}`}>
          <StateMark state={state} />
        </span>
        <span className="text-content font-medium text-[var(--color-fg)]">{ROW_TITLES[row]}</span>
        <span className="truncate text-content text-[var(--color-fg-soft)]" title={summary ?? undefined}>{summary}</span>
        <span className={`text-right text-secondary ${STATE_TONES[state]}`} data-testid={`machine-row-${row}-state`}>
          {STATE_LABELS[state]}
        </span>
        <Icon size="sm" className={`text-[var(--color-fg-mute)] transition-transform ${open ? "rotate-90" : ""}`}>
          <path d="m9 6 6 6-6 6" />
        </Icon>
      </button>

      {open && (
        <div id={bodyId} className="pb-5 pl-8">
          {children}
        </div>
      )}
    </li>
  );
}

export function MachineSetupChecklist() {
  const setup = useMachineSetup();
  const runtimes = useLocalRuntimes();
  const focus = focusRow(setup.snapshot);

  const fixes: Record<RowKey, ReactNode> = {
    tools: <ToolsFix probe={setup.snapshot.tools} tools={setup.tools} />,
    agents: <AgentsFix probe={setup.snapshot.agents} agents={setup.agents} />,
    backend: <BackendFix probe={setup.snapshot.backend} runtimes={runtimes} backend={setup.backend} />,
    daemon: <DaemonFix snapshot={setup.snapshot} daemon={setup.daemon} />,
    assets: <AssetsFix probe={setup.snapshot.assets} assets={setup.assets} />,
  };

  return (
    <ul className="border-y border-[var(--color-line)]" aria-label="Machine setup" data-testid="machine-setup-checklist">
      {ROW_ORDER.map((row) => (
        <ChecklistRow
          key={row}
          row={row}
          focused={row === focus}
          state={visibleState(rowState(setup.snapshot, row), rowActivity(setup, row))}
          summary={rowSummary(setup.snapshot, row, runtimes)}
        >
          {fixes[row]}
        </ChecklistRow>
      ))}
    </ul>
  );
}
