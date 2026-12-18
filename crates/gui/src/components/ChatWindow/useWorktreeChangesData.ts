import { useCallback, useEffect, useMemo, useState } from "react";
import { useUIStore } from "../../stores/uiStore";
import { useVertebraeModel } from "../settings/vertebraeModel/useVertebraeModel";
import { useWalkSteps } from "./workspace/hunkWalk/useHunkWalk";
import { useComparisonScores } from "./workspace/comparisonScores";
import { useOpenLocalFile } from "../../hooks/useOpenLocalFile";
import type {
  ComparisonEndpoint,
  ComparisonRequest,
  ComparisonSnapshot,
  FileStatus,
  WorktreeChange,
} from "../../bindings";
import { usePierreDiffOptions } from "../../hooks/useCodeAppearance";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import { preloadDiffRenderer } from "../thread/toolChange/useWorktreeDelta";
import {
  isDirty,
  releaseCleanDocuments,
  useDocumentStore,
} from "./workspace/documentStore";
import { useWorktreeWatch } from "./workspace/useWorktreeWatch";
import { useChangesCursor, useChangesView } from "../../stores/uiSelectors";
import {
  loadChangeSides,
  loadChangedSymbols,
  sharedChangedSymbols,
} from "./workspace/changeContents";
import {
  isCommittedOnly,
  scoreTargetFor,
  useShownComparison,
} from "./workspace/changesQuery";
import { useWorktreePr } from "../../hooks/useWorktreePr";
import { linkedPullRequest, publishedPrRead } from "../../query/githubPrView";
import { useComparisonChoices } from "./workspace/useComparisonChoices";
import { useViewedPaths } from "./workspace/useViewedPaths";
import {
  useWorktreeChangesLoad,
  type ChangesRefresh,
  type LoadState,
} from "./workspace/useWorktreeChangesLoad";
import type { StoryTicket } from "./workspace/reviewStory/useStoryWalk";

export const NO_PATHS: readonly string[] = [];
const NO_FILES: readonly WorktreeChange[] = [];

export function lookupRecord<T>(
  record: Record<string, T> | undefined,
  key: string
): T | undefined {
  if (!record || !Object.prototype.hasOwnProperty.call(record, key)) return undefined;
  return record[key];
}

function useSymbolGraphRequest(
  worktreePath: string,
  comparison: ComparisonSnapshot | null,
  comparisonFiles: readonly WorktreeChange[] | null
) {
  return useMemo(() => {
    if (!comparison || !comparisonFiles) return undefined;
    // Reuse graph results until an endpoint or its working-tree patch changes.
    const patches = comparison.working_tree
      ? comparisonFiles.map(({ path, old_path, patch, marker }) => [
          path,
          old_path,
          patch,
          marker,
        ])
      : null;
    const key = JSON.stringify([worktreePath, comparison, patches]);
    return {
      key,
      load: () =>
        sharedChangedSymbols(key, () =>
          loadChangedSymbols(worktreePath, comparison, comparisonFiles)
        ),
    };
  }, [worktreePath, comparison, comparisonFiles]);
}

function useWorktreeDocuments(worktreePath: string) {
  const order = useDocumentStore(
    (store) => lookupRecord(store.workspaces, worktreePath)?.order ?? NO_PATHS
  );
  const activeDocument = useDocumentStore(
    (store) => lookupRecord(store.workspaces, worktreePath)?.active ?? null
  );
  const dirtyKey = useDocumentStore((store) => {
    const workspace = lookupRecord(store.workspaces, worktreePath);
    if (!workspace) return "";
    return workspace.order
      .filter((path) => isDirty(lookupRecord(workspace.documents, path)))
      .join("\n");
  });
  const dirty = useMemo(() => new Set(dirtyKey.split("\n")), [dirtyKey]);
  useEffect(() => () => { releaseCleanDocuments(worktreePath); }, [worktreePath]);
  return { order, activeDocument, dirty };
}

function deriveReadyData(state: LoadState) {
  if (state.status !== "ready") {
    return { comparison: null, comparisonFiles: null, files: NO_FILES, parsedPatches: null };
  }
  return {
    comparison: state.data.comparison,
    comparisonFiles: state.data.files,
    files: state.data.files,
    parsedPatches: state.parsed,
  };
}

export interface WorktreeChangesDataParams {
  sessionId: string;
  worktreePath: string;
  prBranch: string | null;
  storyTicket: StoryTicket | null;
  associatedTaskId: string | null;
  onChangesLoaded: ((snapshot: WorktreeSnapshot) => void) | undefined;
}

function derivePrMeta(shown: ReturnType<typeof useShownComparison>) {
  const shownPr = shown.view === "pr" ? shown.prNumber : null;
  const prSource =
    shown.prNumber === null ? null : { number: shown.prNumber, shown: shownPr !== null };
  return { shownPr, prSource };
}

function useScoringConfig(
  shownQuery: ReturnType<typeof useShownComparison>["query"],
  comparison: ComparisonSnapshot | null,
  associatedTaskId: string | null,
  storyTicket: StoryTicket | null
) {
  const { snapshot: scoringModel } = useVertebraeModel();
  const directory =
    scoringModel?.status.state === "ready" ? scoringModel.status.directory : null;
  const scoreTaskId = associatedTaskId ?? storyTicket?.ticketId ?? null;
  const scoreTarget = useMemo(
    () => scoreTargetFor(shownQuery, comparison, scoreTaskId),
    [shownQuery, comparison, scoreTaskId]
  );
  return { directory, scoreTarget };
}

export function useWorktreeChangesData({
  sessionId,
  worktreePath,
  prBranch,
  storyTicket,
  associatedTaskId,
  onChangesLoaded,
}: WorktreeChangesDataParams) {
  const worktreePr = useWorktreePr(prBranch ? worktreePath : null, prBranch);
  const changesKey = useMemo(() => ({ sessionId, worktreePath }), [sessionId, worktreePath]);
  const { base, target, activePath, reviewOpen, source, walk } = useChangesView(changesKey);
  const [lineCursor, setLineCursor] = useChangesCursor(changesKey);
  const saveChanges = useUIStore((state) => state.saveChanges);
  const saveView = useCallback(
    (patch: Parameters<typeof saveChanges>[2]) => {
      saveChanges(sessionId, worktreePath, patch);
    },
    [saveChanges, sessionId, worktreePath]
  );
  const setBase = (nextBase: ComparisonEndpoint | null) => { saveView({ base: nextBase }); };
  const setActivePath = useCallback(
    (nextActivePath: string | null) => { saveView({ activePath: nextActivePath }); },
    [saveView]
  );

  const preferredDiffOptions = usePierreDiffOptions();
  const [diffStyle, setDiffStyle] = useState(preferredDiffOptions.diffStyle);
  const wholeBranch = base?.kind !== "head";
  const comparisonRequest = useMemo<ComparisonRequest>(
    () => ({ base, target, merge_base: wholeBranch }),
    [base, target, wholeBranch]
  );

  const linkedPr = linkedPullRequest(worktreePr.association);
  const shown = useShownComparison(
    source,
    linkedPr && publishedPrRead(linkedPr, worktreePr.reviewThreads),
    prBranch,
    comparisonRequest
  );
  const { shownPr, prSource } = derivePrMeta(shown);
  const queryKey = JSON.stringify([worktreePath, shown.query]);

  const [refresh, setRefresh] = useState<ChangesRefresh>({ count: 0, background: false });
  const [treeToken, setTreeToken] = useState(0);
  const reload = (background: boolean) => {
    setRefresh((value) => ({ count: value.count + 1, background }));
  };
  const refreshAll = useCallback(() => {
    setRefresh((value) => ({ count: value.count + 1, background: true }));
    setTreeToken((value) => value + 1);
  }, []);

  const { state, generation, baseBranch } = useWorktreeChangesLoad(
    worktreePath,
    shown.query,
    refresh,
    onChangesLoaded
  );
  const { comparison, comparisonFiles, files, parsedPatches } = deriveReadyData(state);
  const historical = isCommittedOnly(shown.query, comparison);

  useEffect(preloadDiffRenderer, []);
  const comparisonChoices = useComparisonChoices(worktreePath, refresh.count);
  const loadSides = useMemo(
    () =>
      comparison
        ? (change: WorktreeChange, semantic: boolean) =>
            loadChangeSides(worktreePath, comparison, change, semantic)
        : undefined,
    [worktreePath, comparison]
  );
  const symbolGraphRequest = useSymbolGraphRequest(worktreePath, comparison, comparisonFiles);
  const watchError = useWorktreeWatch(worktreePath, refreshAll);
  const { order, activeDocument, dirty } = useWorktreeDocuments(worktreePath);

  const statuses = useMemo(
    () => new Map<string, FileStatus>(files.map((file) => [file.path, file.status])),
    [files]
  );
  const hunksByFile = useMemo(
    () =>
      files.map((_, index) =>
        (parsedPatches?.at(index)?.files ?? []).flatMap((diff) => diff.hunks)
      ),
    [files, parsedPatches]
  );
  const { viewedPaths, setViewed } = useViewedPaths(queryKey, statuses);
  const selectedFile = files.find((file) => file.path === activePath) ?? files.at(0);
  const external = useOpenLocalFile(worktreePath, selectedFile?.path ?? "", null, null);
  const { directory, scoreTarget } = useScoringConfig(
    shown.query,
    comparison,
    associatedTaskId,
    storyTicket
  );

  return {
    worktreePr, changesKey, base, target, activePath, reviewOpen, walk,
    lineCursor, setLineCursor, saveView, setBase, setActivePath,
    diffStyle, setDiffStyle, linkedPr, shown, shownPr, prSource, queryKey,
    treeToken, reload, refreshAll, state, generation, baseBranch,
    comparison, files, parsedPatches, historical, comparisonChoices,
    loadSides, symbolGraphRequest, watchError, order, activeDocument, dirty,
    statuses, hunksByFile, viewedPaths, setViewed, selectedFile, external,
    directory, scoreTarget,
  };
}

export function useWorktreeWalkAndScores(params: {
  worktreePath: string;
  files: readonly WorktreeChange[];
  parsedPatches: LoadState extends never ? never : ReturnType<typeof deriveReadyData>["parsedPatches"];
  walk: boolean;
  directory: string | null;
  showingChanges: boolean;
  comparison: ComparisonSnapshot | null;
  scoreTarget: ReturnType<typeof scoreTargetFor>;
  activePath: string | null;
}) {
  const steps = useWalkSteps(
    params.files,
    params.walk || (params.directory && params.showingChanges) ? params.parsedPatches : null
  );
  const scores = useComparisonScores({
    target: params.scoreTarget,
    root: params.worktreePath,
    directory: params.directory,
    comparison: params.showingChanges ? params.comparison : null,
    files: params.files,
    activePath: params.activePath,
  });
  return { steps, scores };
}
