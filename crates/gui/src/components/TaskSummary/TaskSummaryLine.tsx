import { CHAT_ATTENTION } from "../../utils/chatAttention";
import { needText, summaryText, whereText } from "../../utils/taskSummary";
import { useTaskSummary } from "./taskSummaryContext";
import "./taskSummary.css";

export function TaskSummaryLine({ taskId, className = "" }: { taskId: string; className?: string }) {
  const { summary, now } = useTaskSummary(taskId);
  if (!summary) return null;

  const { state, runStatus } = summary;
  const { tone } = CHAT_ATTENTION[state];
  const need = needText(summary, now);
  const where = whereText(summary, now);

  return (
    <span
      className={`task-summary ${className}`}
      title={summaryText(summary, now)}
      data-testid="task-summary"
      data-state={state}
      data-run-status={runStatus ?? undefined}
    >
      {tone && <span aria-hidden className="chat-attention-dot" data-tone={tone} />}
      <span className="task-summary-text">
        {need && <span className="task-summary-need">{need}</span>}
        {need && where && " · "}
        {where}
      </span>
    </span>
  );
}
