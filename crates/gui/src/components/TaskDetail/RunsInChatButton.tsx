import { useUIStore } from "../../stores/uiStore";
import { useCallback, useState } from "react";
import type { ProjectScope } from "../../bindings";
import { useSubtreeExecutionSummary } from "../../hooks/useSubtreeExecutionSummary";
import { openRunInChat, resolveTaskRunTarget } from "../../utils/openRunInChat";

interface RunsInChatButtonProps {
  taskId: string;
  scope?: ProjectScope | null;
}

function pluralize(count: number, singular: string, plural: string): string {
  return count === 1 ? singular : plural;
}

function formatOpenError(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

export function RunsInChatButton({ taskId, scope }: RunsInChatButtonProps) {
  const closeEntityPanel = useUIStore((state) => state.close);
  const { summary } = useSubtreeExecutionSummary(taskId, scope);
  const [error, setError] = useState<string | null>(null);

  const runs = summary?.total_runs ?? 0;
  const attempts = summary?.total_executions ?? 0;
  const latestRun = summary?.latest_run ?? null;

  const handleOpen = useCallback(async () => {
    setError(null);

    try {
      const target = await resolveTaskRunTarget(taskId, latestRun, scope);
      if (!target) {
        setError("No runs to open yet.");
        return;
      }

      closeEntityPanel();
      openRunInChat(target);
    } catch (cause) {
      setError(formatOpenError(cause));
    }
  }, [closeEntityPanel, latestRun, scope, taskId]);

  if (runs === 0) return null;

  return (
    <div className="t-traces-slot">
      <button
        type="button"
        className="t-traces"
        onClick={() => void handleOpen()}
        data-testid="task-detail-runs-in-chat"
      >
        <span>
          Open in chat · <em>{runs}</em> subtree {pluralize(runs, "run", "runs")} ·{" "}
          {attempts} {pluralize(attempts, "execution", "executions")}
        </span>
        <span className="arr" aria-hidden>
          →
        </span>
      </button>
      {error && (
        <p role="alert" className="mt-1 text-secondary text-[var(--color-err)]">
          {error}
        </p>
      )}
    </div>
  );
}
