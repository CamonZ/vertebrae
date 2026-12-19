import type { Level } from "../../bindings";
import { IdChip } from "../shared/HearthPrimitives";
import { LevelMark } from "../shared/LevelMark";
import { Text } from "../atoms/Text";

interface DependenciesSummaryProps {
  parentId: string | null;
  dependsOnIds: string[];
  dependentIds: string[];
  onTaskSelect?: ((taskId: string) => void) | undefined;
  getTaskLevel?: ((taskId: string) => Level | null) | undefined;
}

const ICONS = {
  parent: "M5 10l7-7m0 0l7 7m-7-7v18",
  blockedBy:
    "M18.364 18.364A9 9 0 005.636 5.636m12.728 12.728A9 9 0 015.636 5.636m12.728 12.728L5.636 5.636",
  blocking: "M13 7l5 5m0 0l-5 5m5-5H6",
} as const;

function TaskLink({
  taskId,
  level,
  onClick,
}: {
  taskId: string;
  level: Level | null;
  onClick?: ((taskId: string) => void) | undefined;
}) {
  return (
    <span
      role="button"
      tabIndex={0}
      onClick={() => onClick?.(taskId)}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onClick?.(taskId);
        }
      }}
      data-testid="dependencies-summary-link"
      className="inline-flex items-center gap-1.5 rounded-[var(--radius-sm)] px-2 py-0.5 transition-colors cursor-pointer"
    >
      <LevelMark level={level} className="h-3.5 w-3.5" />
      <IdChip
        id={taskId}
        kind="task"
        level={level}
        testId="dependencies-summary-task-id"
      />
    </span>
  );
}

function RelationRow({
  label,
  iconPath,
  taskIds,
  onTaskSelect,
  getTaskLevel,
}: {
  label: string;
  iconPath: string;
  taskIds: string[];
  onTaskSelect?: ((taskId: string) => void) | undefined;
  getTaskLevel?: ((taskId: string) => Level | null) | undefined;
}) {
  if (taskIds.length === 0) return null;

  return (
    <div className="flex items-start gap-2 py-1.5">
      <span className="mt-0.5 flex-shrink-0 text-[var(--color-fg-mute)]">
        <svg className="h-3.5 w-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d={iconPath} />
        </svg>
      </span>
      <div className="min-w-0">
        <Text variant="eyebrow" color="tertiary">
          {label}
        </Text>
        <div className="mt-1 flex flex-wrap gap-1.5">
          {taskIds.map((id) => (
            <TaskLink
              key={id}
              taskId={id}
              level={getTaskLevel?.(id) ?? null}
              onClick={onTaskSelect}
            />
          ))}
        </div>
      </div>
    </div>
  );
}

export function DependenciesSummary({
  parentId,
  dependsOnIds,
  dependentIds,
  onTaskSelect,
  getTaskLevel,
}: DependenciesSummaryProps) {
  if (parentId === null && dependsOnIds.length === 0 && dependentIds.length === 0) {
    return (
      <div className="px-4 py-3">
        <p className="text-content text-[var(--color-fg-mute)] italic">
          No dependencies
        </p>
      </div>
    );
  }

  return (
    <div className="space-y-1 px-4 py-3" data-testid="dependencies-summary">
      {parentId && (
        <RelationRow
          label="Parent"
          iconPath={ICONS.parent}
          taskIds={[parentId]}
          onTaskSelect={onTaskSelect}
          getTaskLevel={getTaskLevel}
        />
      )}
      <RelationRow
        label="Blocked by"
        iconPath={ICONS.blockedBy}
        taskIds={dependsOnIds}
        onTaskSelect={onTaskSelect}
        getTaskLevel={getTaskLevel}
      />
      <RelationRow
        label="Blocking"
        iconPath={ICONS.blocking}
        taskIds={dependentIds}
        onTaskSelect={onTaskSelect}
        getTaskLevel={getTaskLevel}
      />
    </div>
  );
}
