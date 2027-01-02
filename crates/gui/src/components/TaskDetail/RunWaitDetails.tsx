import type { BlockingTask, ResolvedPlacement, RunWait, StartBlocker, Task, TaskPlacement } from "../../bindings";
import { useNow } from "../../hooks/useWorktreePr";
import { formatAgo } from "../../utils/formatRelative";
import { IdentityBadge } from "../shared/EntityId";
import { locationName, locationObstacles, reportAges, requestedLabel, resolvedLabel, waitsForLocation } from "./placement";
import { needsOperator, waitReason } from "./runWait";

const AGE_REFRESH_MS = 15_000;

function Fact({ label, children }: { label: string; children: string }) {
  return (
    <>
      <dt className="text-[var(--color-fg-mute)]">{label}</dt>
      <dd className="min-w-0 break-words text-[var(--color-fg-soft)]">{children}</dd>
    </>
  );
}

interface TaskLinks {
  allTasks: readonly Task[];
  onTaskSelect?: ((taskId: string) => void) | undefined;
}

function BlockingTaskLink({ task, allTasks, onTaskSelect }: TaskLinks & { task: BlockingTask }) {
  const known = allTasks.find(({ id }) => id === task.id);

  return (
    <li>
      <button
        type="button"
        onClick={() => onTaskSelect?.(task.id)}
        className="flex w-full min-w-0 cursor-pointer items-center gap-2 rounded-[var(--radius-md)] px-2 py-1 text-left hover:bg-[var(--color-bg-2)]"
      >
        <IdentityBadge id={task.id} taskKey={task.key ?? known?.key} kind="task" level={known?.level ?? null} copyable={false} />
        <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">
          {task.title ?? known?.title ?? "Unknown task"}
        </span>
      </button>
    </li>
  );
}

/** The blocking tasks are listed right below, so only their number is told here. */
function blockedHeadline(placement: TaskPlacement, blocker: StartBlocker): string {
  if (blocker.category !== "dependency" || blocker.tasks.length === 0) return waitReason(placement, blocker);

  const count = blocker.tasks.length;
  return count === 1 ? "Waits for another task to complete" : `Waits for ${String(count)} other tasks to complete`;
}

function headline(placement: TaskPlacement, wait: RunWait): string {
  switch (wait.kind) {
    case "none":
      return "";
    case "queued":
      return "Queued. Sacrum reports nothing in its way.";
    case "unexplained":
      return "Queued. This Sacrum does not say what it waits for.";
    case "blocked":
      return blockedHeadline(placement, wait.blocker);
  }
}

function Recovery({ blocker, now }: { blocker: StartBlocker; now: Date }) {
  return (
    <>
      <p className="text-[var(--color-fg)]">
        <span className="text-[var(--color-fg-mute)]">What to do: </span>
        {blocker.next_action}.
      </p>
      <p className="text-[var(--color-fg-mute)]">
        Started waiting {formatAgo(blocker.since, now)}.{" "}
        {blocker.automatic_retry
          ? "Sacrum checks again by itself."
          : "Sacrum checks again once an assignment changes or the task is run again."}
      </p>
    </>
  );
}

/** What keeps the locations from taking the run, when it waits for one. */
function Obstacles({ placement, now }: { placement: TaskPlacement; now: Date }) {
  const obstacles = waitsForLocation(placement) ? locationObstacles(placement) : "";
  if (!obstacles) return null;

  return (
    <div>
      <p className="text-[var(--color-warn)]">{obstacles}</p>
      <p className="text-[var(--color-fg-mute)]">{reportAges(placement, now)}</p>
    </div>
  );
}

/** The locations that are easily taken for one another. */
function Places({ placement, expected }: { placement: TaskPlacement; expected: ResolvedPlacement | null }) {
  const runsAt = placement.active_run?.runs_at;

  return (
    <dl className="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-3 gap-y-0.5">
      <Fact label="Requested">{requestedLabel(placement)}</Fact>
      <Fact label="Workspace">{resolvedLabel(placement) ?? "Not assigned yet"}</Fact>
      {expected && <Fact label="Has to start at">{locationName(expected)}</Fact>}
      <Fact label="Running at">{runsAt ? locationName(runsAt) : "Nowhere yet"}</Fact>
    </dl>
  );
}

interface RunWaitDetailsProps extends TaskLinks {
  placement: TaskPlacement;
  wait: RunWait;
}

/** What a run that cannot start waits for, and what its operator can do. It changes nothing itself. */
export function RunWaitDetails({ placement, wait, ...links }: RunWaitDetailsProps) {
  const now = new Date(useNow(AGE_REFRESH_MS));
  const blocker = wait.kind === "blocked" ? wait.blocker : null;
  const color = blocker && needsOperator(blocker) ? "text-[var(--color-warn)]" : "text-[var(--color-fg)]";

  return (
    <section aria-label="Why the run waits" className="space-y-2 px-2 pt-1 text-secondary" data-testid="run-wait">
      <p role="status" className={`text-content ${color}`}>{headline(placement, wait)}</p>

      {blocker && blocker.tasks.length > 0 && (
        <ul className="-mx-2 space-y-0.5" aria-label="Waits for">
          {blocker.tasks.map((task) => <BlockingTaskLink key={task.id} task={task} {...links} />)}
        </ul>
      )}
      <Obstacles placement={placement} now={now} />
      <Places placement={placement} expected={blocker?.expected ?? null} />
      {blocker && <Recovery blocker={blocker} now={now} />}
    </section>
  );
}
