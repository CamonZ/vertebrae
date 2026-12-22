import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { Button } from "../components/atoms/Button";
import { EmptyState } from "../components/molecules/EmptyState";
import { PaletteSearchButton } from "../components/molecules/PaletteSearchButton";
import { ScopeChip } from "../components/molecules/ScopeChip";
import { LiveCount } from "../components/shared/LiveCount";
import { TaskSummaryContext } from "../components/TaskSummary/taskSummaryContext";
import { useHeldSections } from "../hooks/useHeldSections";
import { useShellHeader } from "../hooks/useShellHeader";
import { useOtherChatsNeedingYou } from "../hooks/useTaskChats";
import { useTaskSummaries, type TaskSummaries } from "../hooks/useTaskSummaries";
import { performTaskAction } from "../utils/performTaskAction";
import { attentionSections, type AttentionSection, type AttentionSectionKey } from "../utils/taskSummary";
import { AttentionRow } from "./AttentionRow";
import "./attention.css";

const SECTION_LABELS: Readonly<Record<AttentionSectionKey, string>> = {
  "needs-you": "Needs you",
  "your-turn": "Your turn",
  running: "Running",
};

const EXPLANATION = "A task shows up here when its workflow asks a question, its run fails, or its chat needs your answer.";

type Scope = AttentionSectionKey | "all";

function SectionList({ section, tasks }: { section: AttentionSection; tasks: TaskSummaries["tasks"] }) {
  const { key, taskIds } = section;
  if (taskIds.length === 0) return null;

  return (
    <section aria-labelledby={`attention-${key}`} data-testid={`attention-section-${key}`}>
      <h2 id={`attention-${key}`} className="attention-heading">
        {SECTION_LABELS[key]}
      </h2>
      <ul role="list">
        {taskIds.map((taskId) => {
          const task = tasks.get(taskId);
          return task && <AttentionRow key={taskId} task={task} />;
        })}
      </ul>
    </section>
  );
}

function Notice({ message, onRetry }: { message: string; onRetry: () => void }) {
  return (
    <div role="alert" className="attention-notice">
      <span>{message}</span>
      <Button size="sm" onClick={onRetry}>
        Try again
      </Button>
    </div>
  );
}

function OtherChats({ sessionIds }: { sessionIds: readonly string[] }) {
  const [sessionId] = sessionIds;
  if (!sessionId) return null;

  const count = sessionIds.length;
  return (
    <Button
      size="sm"
      data-testid="attention-other-chats"
      onClick={() => void performTaskAction({ kind: "open-chat", sessionId })}
    >
      {count === 1 ? "1 chat without a task needs you" : `${String(count)} chats without a task need you`}
    </Button>
  );
}

function NothingToShow({ scope }: { scope: Scope }) {
  const navigate = useNavigate();
  const isRunningScope = scope === "running";

  return (
    <EmptyState
      title={isRunningScope ? "Nothing is running" : "No task needs you"}
      description={isRunningScope ? "Runs appear here while a workflow or a chat works on a task." : EXPLANATION}
      action={
        <Button size="sm" onClick={() => void navigate("/tasks")}>
          Browse tasks ⌘2
        </Button>
      }
    />
  );
}

function AttentionList({ data, sections, scope }: { data: TaskSummaries; sections: AttentionSection[]; scope: Scope }) {
  const shown = sections.filter(({ key }) => scope === "all" || key === scope);
  const isEmpty = shown.every(({ taskIds }) => taskIds.length === 0);
  const needsNothing = sections.every(({ key, taskIds }) => key !== "needs-you" || taskIds.length === 0);
  const isComplete = !data.isLoading && !data.error && !data.runsUnavailable;

  if (isEmpty && data.isLoading) {
    return (
      <p role="status" className="attention-quiet">
        Checking what needs you…
      </p>
    );
  }
  if (isEmpty) return isComplete ? <NothingToShow scope={scope} /> : null;

  return (
    <>
      {scope === "all" && needsNothing && isComplete && <p className="attention-quiet">No task needs you right now.</p>}
      {shown.map((section) => (
        <SectionList key={section.key} section={section} tasks={data.tasks} />
      ))}
    </>
  );
}

export function AttentionPage() {
  const data = useTaskSummaries();
  const [scope, setScope] = useState<Scope>("all");

  const current = useMemo(() => attentionSections(data.summaries.values()), [data.summaries]);
  const { sections, changes, showChanges, region } = useHeldSections(current);

  const otherChats = useOtherChatsNeedingYou(data.tasks);

  const running = current.find(({ key }) => key === "running")?.taskIds.length ?? 0;
  const headerActions = useMemo(() => <LiveCount running={running} className="text-meta" />, [running]);
  useShellHeader(headerActions);

  return (
    <TaskSummaryContext.Provider value={data}>
      <div className="tasks-v2 attention-page flex min-h-0 flex-1">
        <div className="list-col">
          <h1 className="sr-only">Attention</h1>

          <div className="list-head">
            <div className="scope-row">
              <div className="scope-primary" role="group" aria-label="Filter by what needs you">
                <ScopeChip active={scope === "all"} label="All" onClick={() => { setScope("all"); }} />
                {current.map(({ key, taskIds }) => (
                  <ScopeChip
                    key={key}
                    active={scope === key}
                    count={taskIds.length}
                    label={SECTION_LABELS[key]}
                    onClick={() => { setScope(scope === key ? "all" : key); }}
                  />
                ))}
              </div>
              <div className="scope-secondary" aria-live="polite">
                {!data.isLoading && <OtherChats sessionIds={otherChats} />}
                {changes > 0 && (
                  <Button size="sm" data-testid="attention-show-changes" onClick={showChanges}>
                    {`Show ${String(changes)} ${changes === 1 ? "change" : "changes"}`}
                  </Button>
                )}
              </div>
            </div>
            <PaletteSearchButton label="Search tasks" />
          </div>

          {data.error && <Notice message="Tasks could not be loaded." onRetry={data.retry} />}
          {!data.error && data.runsUnavailable && (
            <Notice message="Some runs could not be checked, so failed runs may be missing." onRetry={data.retry} />
          )}

          <div className="list" data-testid="attention-list" {...region}>
            <AttentionList data={data} sections={[...sections]} scope={scope} />
          </div>
        </div>
      </div>
    </TaskSummaryContext.Provider>
  );
}
