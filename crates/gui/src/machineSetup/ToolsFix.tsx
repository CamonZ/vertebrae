import type { ComponentStatus, InstallationStatus } from "../bindings";
import { TOOL_ORDER, type Probe, type ToolKey } from "./machineChecklist";
import { FixError } from "./FixParts";
import { parentDirectory, TOOL_NAMES } from "./rowSummary";
import type { MachineSetup } from "./useMachineSetup";

const TOOL_PURPOSE: Record<ToolKey, string> = {
  cli: "Manages tickets, workflows and runs from the terminal.",
  daemon: "Runs workflow steps and agents in the background.",
  gate: "Asks you before Claude uses a tool in chat.",
  scorer: "Scores code for the tools that need it.",
};

function availability(component: ComponentStatus, installing: boolean) {
  if (component.needs_refresh && component.installed_at_symlink) return "Other version";
  if (component.installed_at_symlink) return "Installed";
  if (component.on_path) return "On PATH";

  return installing ? "Installing…" : "Not installed";
}

function ToolLine({ tool, component, installing }: { tool: ToolKey; component: ComponentStatus; installing: boolean }) {
  return (
    <li className="grid grid-cols-[8rem_minmax(0,1fr)_6rem] items-baseline gap-3 py-1.5" data-testid={`machine-tool-${tool}`}>
      <span className="font-mono text-content text-[var(--color-fg)]">{TOOL_NAMES[tool]}</span>
      <span className="text-content text-[var(--color-fg-soft)]">{TOOL_PURPOSE[tool]}</span>
      <span className="text-right text-secondary text-[var(--color-fg-mute)]">{availability(component, installing)}</span>
    </li>
  );
}

export function ToolsFix({ probe, tools }: { probe: Probe<InstallationStatus>; tools: MachineSetup["tools"] }) {
  if (probe.status === "pending") return null;
  if (probe.status === "error") return <FixError message={probe.message} retryLabel="Check again" onRetry={tools.retry} />;

  const status = probe.data;
  const installing = tools.activity.status === "working";

  return (
    <div className="space-y-3">
      <ul aria-label="Command-line tools">
        {TOOL_ORDER.map((tool) => <ToolLine key={tool} tool={tool} component={status[tool]} installing={installing} />)}
      </ul>

      {tools.activity.status === "failed" && <FixError message={tools.activity.message} retryLabel="Try again" onRetry={tools.install} />}

      <p className="text-secondary text-[var(--color-fg-mute)]">
        Vertebrae installs these in <span className="font-mono">{parentDirectory(status.cli.symlink_path)}</span> and keeps them up to date.
      </p>
    </div>
  );
}
