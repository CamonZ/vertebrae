import { PlainPatch } from "./PlainPatch";
import { lazy, Suspense, useContext, useEffect, useRef, type ReactNode } from "react";
import { ResizableDiffViewport } from "./ResizableDiffViewport";
import { DiffReviewContext } from "./DiffReviewContext";
import { MARKER_TEXT, type ChangedFile, type WorktreeDelta } from "./worktreeDelta";

const LazyPatchFiles = lazy(() => import("./PatchFiles"));

export { PlainPatch } from "./PlainPatch";

function toPatch(path: string, diff: string): string {
  if (diff.startsWith("diff --git") || diff.startsWith("--- ")) return diff;
  return `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n${diff}`;
}

function InlineDiffs({
  patches,
  review,
}: {
  patches: string[];
  review?: { toolUseId: string; toolName?: string };
}): ReactNode {
  const combinedPatch = patches.join("\n");
  return (
    <ResizableDiffViewport virtualized placeholder={(limit) => <PlainPatch patches={patches} limit={limit} />}>
      {(limit) => (
        <Suspense fallback={<PlainPatch patches={patches} limit={limit} />}>
          <LazyPatchFiles patch={combinedPatch} {...(review ? { review } : {})} maxHeight={limit} />
        </Suspense>
      )}
    </ResizableDiffViewport>
  );
}

export function PayloadDiffs({ diffs }: { diffs: { path: string; diff: string }[] }): ReactNode {
  return <InlineDiffs patches={diffs.map((d) => toPatch(d.path, d.diff))} />;
}

export function FileChangeSummary({ file }: { file: ChangedFile }): ReactNode {
  const label = file.oldPath ? `${file.oldPath} → ${file.path}` : file.path;
  return (
    <>
      <span className="font-mono">{label}</span> <span>({file.status})</span>
      {file.additions !== undefined && file.deletions !== undefined ? (
        <span> +{file.additions} −{file.deletions}</span>
      ) : null}
      {file.marker ? <span> — {MARKER_TEXT[file.marker]}</span> : null}
    </>
  );
}

export function ChangeUnavailable(): ReactNode {
  return <div className="evtool-sum" role="status">Recorded change could not be displayed</div>;
}

const ATTRIBUTION_NOTE = "Worktree observation · cause not established";

export function ToolChangeBlock({
  delta,
  toolName,
  toolId,
}: {
  delta: WorktreeDelta;
  toolName?: ReactNode;
  toolId?: string;
}): ReactNode {
  const sectionRef = useRef<HTMLElement>(null);
  const review = useContext(DiffReviewContext);
  const focusId = review?.focus?.commentId;
  const focusNonce = review?.focus?.nonce;
  const placements = review?.placements;
  useEffect(() => {
    if (focusNonce === undefined || !toolId) return;
    const here = placements?.some(
      (p) => p.commentId === focusId && p.surface.kind === "tool_call" && p.surface.toolUseId === toolId
    );
    if (here) sectionRef.current?.scrollIntoView({ block: "center" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusNonce]);
  const n = delta.files.length;
  const hasPatch = delta.patch.trim().length > 0;
  const listed = hasPatch ? delta.files.filter((f) => f.marker) : delta.files;
  const reviewProp = toolId
    ? { toolUseId: toolId, ...(typeof toolName === "string" ? { toolName } : {}) }
    : undefined;
  return (
    <section ref={sectionRef} className="evtool has-body evchange" data-testid="tool-change-block" aria-label="Worktree changes">
      <div className="evtool-hd" title={ATTRIBUTION_NOTE} aria-description={ATTRIBUTION_NOTE}>
        <span className="evtool-dot" />
        <span className="evtool-name">{n} {n === 1 ? "file" : "files"} changed</span>
        {toolName != null ? <span className="evtool-args">recorded around {toolName}</span> : null}
        {delta.aggregate ? <span className="evtool-sum">includes subagent work</span> : null}
        {delta.overlapping ? <span className="evtool-sum">overlaps other calls — approximate</span> : null}
      </div>
      {listed.length > 0 ? (
        <ul className="evchange-files">
          {listed.map((f) => (
            <li key={`${f.oldPath ?? ""}>${f.path}`} data-testid="tool-change-file">
              <FileChangeSummary file={f} />
            </li>
          ))}
        </ul>
      ) : null}
      {hasPatch ? <InlineDiffs patches={[delta.patch]} {...(reviewProp ? { review: reviewProp } : {})} /> : null}
    </section>
  );
}
