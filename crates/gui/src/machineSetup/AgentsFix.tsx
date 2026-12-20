import type { ReactNode } from "react";
import type { LocalChatHarnessCatalog, LocalChatHarnessInfo } from "../bindings";
import { Button } from "../components/atoms/Button";
import { agentHarnesses, type Probe } from "./machineChecklist";
import { FixError, FixFooter } from "./FixParts";
import type { MachineSetup } from "./useMachineSetup";

const INSTALL_HINTS: Partial<Record<LocalChatHarnessInfo["harness"], ReactNode>> = {
  claude: <>Install Claude Code, then sign in by running <code className="font-mono">claude</code> in a terminal.</>,
  codex: <>Install the Codex CLI, then sign in with <code className="font-mono">codex login</code>.</>,
};

function AgentLine({ info }: { info: LocalChatHarnessInfo }) {
  return (
    <li className="grid grid-cols-[8rem_minmax(0,1fr)_6rem] items-baseline gap-3 py-1.5" data-testid={`machine-agent-${info.harness}`}>
      <span className="text-content text-[var(--color-fg)]">{info.label}</span>
      <span className="min-w-0 text-content text-[var(--color-fg-soft)]">
        {info.available ? "Ready for chats and workflow steps." : INSTALL_HINTS[info.harness]}
        {!info.available && info.unavailable_reason && (
          <span className="block break-words text-secondary text-[var(--color-fg-mute)]">{info.unavailable_reason}</span>
        )}
      </span>
      <span className="text-right text-secondary text-[var(--color-fg-mute)]">{info.available ? "Found" : "Not found"}</span>
    </li>
  );
}

export function AgentsFix({ probe, agents }: { probe: Probe<LocalChatHarnessCatalog>; agents: MachineSetup["agents"] }) {
  if (probe.status === "pending") return null;
  if (probe.status === "error") return <FixError message={probe.message} retryLabel="Check again" onRetry={agents.recheck} />;

  return (
    <div className="space-y-3">
      <ul aria-label="Agent harnesses">
        {agentHarnesses(probe.data).map((info) => <AgentLine key={info.harness} info={info} />)}
      </ul>

      <FixFooter note="Vertebrae needs at least one agent to run chats. A newly installed agent may need a restart to be found.">
        <Button size="sm" loading={agents.activity.status === "working"} onClick={agents.recheck}>Check again</Button>
      </FixFooter>
    </div>
  );
}
