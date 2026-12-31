import type { QueryClient } from "@tanstack/react-query";
import type {
  Artifact,
  ArtifactChangeType,
  ArtifactChangedEvent,
  ProjectScope,
} from "../bindings";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";
import { retainedProject } from "./retainedProject";
import { removeArtifactFromQueryCache } from "./serverCache";

export const ARTIFACT_CHANGE_COALESCE_MS = 50;
const MAX_PENDING_ARTIFACTS = 256;

const NON_PRESENTATION_LOGICAL_NAMES = new Set(["code-scores"]);
const NON_PRESENTATION_FILENAMES = new Set(["code-scores.json"]);

export interface CoalescedArtifactChange {
  scope: ProjectScope;
  artifactId: string;
  changeType: ArtifactChangeType;
  fileChanged: boolean;
  taskIds: string[];
  filename: string | null;
  logicalName: string | null;
  presentation: string | null;
}

export interface ArtifactChangeBatcher {
  push: (event: ArtifactChangedEvent) => void;
  flush: () => void;
  dispose: () => void;
}

interface PendingArtifactChange {
  scope: ProjectScope;
  artifactId: string;
  changeType: ArtifactChangeType;
  fileChanged: boolean;
  taskIds: Set<string>;
  filename: string | null;
  logicalName: string | null;
  presentation: string | null;
}

type PresentationHints = Pick<
  CoalescedArtifactChange,
  "filename" | "logicalName" | "presentation"
>;

function artifactListKeys(client: QueryClient, scope: ProjectScope | null) {
  const keys = queryKeys.artifacts;
  const taskLists = client.getQueryCache().findAll({
    queryKey: keys.tasks(scope),
  });

  const sortedTaskKeys = taskLists
    .slice()
    .sort((a, b) =>
      String(a.queryKey.at(-1)).localeCompare(String(b.queryKey.at(-1)))
    )
    .map((query) => query.queryKey);

  return [keys.project(scope), keys.presentations(scope), ...sortedTaskKeys];
}

export function findCachedArtifact(
  client: QueryClient,
  scope: ProjectScope | null,
  artifactId: string,
  skipInvalidated = true
): Artifact | undefined {
  for (const key of artifactListKeys(client, scope)) {
    const source = client.getQueryState<Artifact[]>(key);
    if (skipInvalidated && source?.isInvalidated) continue;

    const artifact = source?.data?.find((item) => item.id === artifactId);
    if (artifact) return artifact;
  }

  return undefined;
}

export function cachedArtifactsForId(
  client: QueryClient,
  scope: ProjectScope | null,
  artifactId: string
): Artifact[] {
  const found = client
    .getQueriesData<Artifact | null>({
      queryKey: queryKeys.artifacts.inspectors(scope, artifactId),
    })
    .flatMap(([, inspector]) => inspector ?? []);

  for (const key of artifactListKeys(client, scope)) {
    const source = client.getQueryState<Artifact[]>(key);
    const match = source?.data?.find((item) => item.id === artifactId);
    if (match) found.push(match);
  }

  return found;
}

function hasRenderedPresentation(artifact: Artifact): boolean {
  const presentation = artifact.metadata?.presentation;
  return presentation != null && presentation !== "raw";
}

function isNonPresentationHints(hints: PresentationHints): boolean {
  return (
    hints.presentation === "raw" ||
    (hints.logicalName != null &&
      NON_PRESENTATION_LOGICAL_NAMES.has(hints.logicalName)) ||
    (hints.filename != null && NON_PRESENTATION_FILENAMES.has(hints.filename))
  );
}

function artifactHints(artifact: Artifact): PresentationHints {
  return {
    filename: artifact.filename,
    logicalName: artifact.logical_name ?? null,
    presentation: artifact.metadata?.presentation ?? null,
  };
}

export function shouldInvalidateArtifactPresentations(
  change: PresentationHints,
  cached: readonly Artifact[]
): boolean {
  if (change.presentation != null && change.presentation !== "raw") {
    return true;
  }

  if (cached.some(hasRenderedPresentation)) {
    return true;
  }

  if (isNonPresentationHints(change)) {
    return false;
  }

  return !cached.some((artifact) =>
    isNonPresentationHints(artifactHints(artifact))
  );
}

function nonEmpty(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

function mergeChangeType(
  current: ArtifactChangeType,
  incoming: ArtifactChangeType
): ArtifactChangeType {
  if (incoming === "Deleted") return "Deleted";
  if (current === "Deleted") {
    return incoming === "Created" ? "Created" : "Deleted";
  }
  return current === "Created" || incoming === "Created"
    ? "Created"
    : "Updated";
}

function eventHints(event: ArtifactChangedEvent): PresentationHints {
  return {
    filename: nonEmpty(event.filename) ?? nonEmpty(event.artifact?.filename),
    logicalName:
      nonEmpty(event.logical_name) ?? nonEmpty(event.artifact?.logical_name),
    presentation:
      nonEmpty(event.presentation) ??
      nonEmpty(event.artifact?.metadata?.presentation),
  };
}

function createPending(event: ArtifactChangedEvent): PendingArtifactChange {
  const hints = eventHints(event);
  const taskIds = new Set<string>();
  if (event.task_id) taskIds.add(event.task_id);

  return {
    scope: event.scope,
    artifactId: event.artifact_id,
    changeType: event.change_type,
    fileChanged: event.task_id == null,
    taskIds,
    filename: hints.filename,
    logicalName: hints.logicalName,
    presentation: hints.presentation,
  };
}

function mergePending(
  current: PendingArtifactChange,
  event: ArtifactChangedEvent
): void {
  const hints = eventHints(event);

  current.changeType = mergeChangeType(current.changeType, event.change_type);
  current.fileChanged = current.fileChanged || event.task_id == null;

  if (event.task_id) current.taskIds.add(event.task_id);
  if (hints.filename) current.filename = hints.filename;
  if (hints.logicalName) current.logicalName = hints.logicalName;
  if (hints.presentation) current.presentation = hints.presentation;
}

function snapshotPending(
  pending: PendingArtifactChange
): CoalescedArtifactChange {
  return {
    scope: pending.scope,
    artifactId: pending.artifactId,
    changeType: pending.changeType,
    fileChanged: pending.fileChanged,
    taskIds: Array.from(pending.taskIds),
    filename: pending.filename,
    logicalName: pending.logicalName,
    presentation: pending.presentation,
  };
}

export function createArtifactChangeBatcher(
  apply: (changes: readonly CoalescedArtifactChange[]) => void,
  delayMs = ARTIFACT_CHANGE_COALESCE_MS
): ArtifactChangeBatcher {
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const pending = new Map<string, PendingArtifactChange>();

  const flush = () => {
    clearTimeout(timer);
    timer = undefined;

    if (disposed || pending.size === 0) return;

    const batch = Array.from(pending.values(), snapshotPending);
    pending.clear();
    apply(batch);
  };

  return {
    flush,

    dispose() {
      disposed = true;
      clearTimeout(timer);
      timer = undefined;
      pending.clear();
    },

    push(event: ArtifactChangedEvent) {
      if (disposed) return;

      const key = JSON.stringify([
        event.scope.connection_id,
        event.scope.project_id,
        event.artifact_id,
      ]);
      const existing = pending.get(key);

      if (existing) {
        mergePending(existing, event);
      } else {
        if (pending.size >= MAX_PENDING_ARTIFACTS) flush();
        pending.set(key, createPending(event));
      }

      timer ??= setTimeout(flush, delayMs);
    },
  };
}

function invalidateKeyOnce(
  seen: Set<string>,
  queryKey: readonly unknown[],
  exact: boolean
): void {
  const token = JSON.stringify([exact, queryKey]);
  if (seen.has(token)) return;
  seen.add(token);
  void queryClient.invalidateQueries({ queryKey, exact });
}

function invalidateArtifactLists(
  change: CoalescedArtifactChange,
  seen: Set<string>
): void {
  const keys = queryKeys.artifacts;
  const { scope, artifactId, fileChanged, taskIds } = change;

  if (fileChanged) {
    invalidateKeyOnce(seen, keys.project(scope), true);

    for (const [taskKey, artifacts] of queryClient.getQueriesData<Artifact[]>({
      queryKey: keys.tasks(scope),
    })) {
      if (artifacts?.some((artifact) => artifact.id === artifactId)) {
        invalidateKeyOnce(seen, taskKey, true);
      }
    }
  }

  for (const taskId of taskIds) {
    invalidateKeyOnce(seen, keys.task(scope, taskId), true);
  }
}

function applyDeletion(change: CoalescedArtifactChange): void {
  if (change.fileChanged || change.taskIds.length === 0) {
    removeArtifactFromQueryCache(change.artifactId, null, change.scope);
    return;
  }

  for (const taskId of change.taskIds) {
    removeArtifactFromQueryCache(change.artifactId, taskId, change.scope);
  }
}

export function applyArtifactChanges(
  changes: readonly CoalescedArtifactChange[]
): void {
  const invalidatedKeys = new Set<string>();

  for (const change of changes) {
    const scope = retainedProject({ scope: change.scope });
    if (!scope) continue;

    const cached = cachedArtifactsForId(queryClient, scope, change.artifactId);

    if (shouldInvalidateArtifactPresentations(change, cached)) {
      invalidateKeyOnce(
        invalidatedKeys,
        queryKeys.artifacts.presentations(scope),
        false
      );
    }

    invalidateKeyOnce(
      invalidatedKeys,
      queryKeys.artifacts.inspectors(scope, change.artifactId),
      false
    );

    invalidateKeyOnce(invalidatedKeys, queryKeys.artifacts.runs(scope), false);

    if (change.changeType === "Deleted") {
      applyDeletion({ ...change, scope });
    } else {
      invalidateArtifactLists({ ...change, scope }, invalidatedKeys);
    }
  }
}
