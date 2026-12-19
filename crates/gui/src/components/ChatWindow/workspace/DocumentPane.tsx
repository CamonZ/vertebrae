import { CHANGES_COMMANDS } from "../chatShortcuts";
import { OpenInExternalEditor } from "./OpenInExternalEditor";
import type { DiffPreferences } from "../../../utils/codeAppearance";
import { lazy, Suspense, useEffect, type ReactNode } from "react";
import type { WorktreeChange } from "../../../bindings";
import {
  currentText,
  isDirty,
  loadBaseline,
  overwriteDocument,
  reloadDocument,
  setDraft,
  setView,
  useDocumentStore,
  type Body,
} from "./documentStore";
import type { FileReveal } from "./sourceRoute";

type Doc = ReturnType<typeof useDocumentStore.getState>["workspaces"][string]["documents"][string];

function resolveDocumentMode(change: WorktreeChange | undefined, document: Doc | undefined) {
  const diffable = change != null && change.marker == null;
  const deleted = change?.status === "deleted" && document?.disk.kind === "missing";
  const view = deleted ? ("diff" as const) : diffable ? document?.view : ("file" as const);
  return { diffable, deleted, view };
}

const DocumentEditor = lazy(() => import("./DocumentEditor"));

export interface DocumentPaneProps {
  worktreePath: string;
  path: string;
  /** The file's entry in the changes list, when it has one. */
  change: WorktreeChange | undefined;
  baselineCommit: string | null;
  /** Bumped whenever the changes list reloads, so baselines are re-read. */
  changesGeneration: number;
  onSave: (path: string) => void;
  onSaved: () => void;
  diffStyle?: DiffPreferences["diffStyle"];
  /** Lines to select, and scroll to unless already `scrolled`, in the file view. */
  reveal?: (FileReveal & { scrolled: boolean }) | null;
  onRevealed?: () => void;
  /** Called on every edit of the document. */
  onEdited?: () => void;
  onFileView?: () => void;
  focusCursor?: (cursor: HTMLElement) => void;
}

function lookup<T>(record: Record<string, T>, key: string): T | undefined {
  return Object.prototype.hasOwnProperty.call(record, key) ? record[key] : undefined;
}

function unavailable(body: Body, side: string): string | null {
  switch (body.kind) {
    case "binary":
      return `Binary ${side} — not shown`;
    case "too_large":
      return `${side} exceeds the 2 MiB edit limit — not shown`;
    case "unreadable":
    case "error":
      return body.message;
    case "text":
    case "loading":
    case "missing":
      return null;
  }
}

function renderDiffBody(
  document: Doc,
  path: string,
  deleted: boolean,
  text: string | null,
  diffStyle: DiffPreferences["diffStyle"] | undefined,
  edit: (next: string) => void,
): ReactNode {
  const baseline = document.baseline?.body ?? { kind: "loading" as const };
  const problem = unavailable(baseline, "baseline");
  if (baseline.kind === "loading") return <p role="status">Loading baseline…</p>;
  if (problem) return <p className="changes-file-fallback">{problem}</p>;
  if (deleted && baseline.kind !== "text") {
    return <p className="changes-file-fallback">This file is deleted and has no baseline contents.</p>;
  }
  return (
    <Suspense fallback={<p role="status">Loading editor…</p>}>
      <DocumentEditor
        key={`diff:${String(document.seed)}`}
        path={path}
        view="diff"
        {...(diffStyle ? { diffStyle } : {})}
        contents={deleted ? null : text}
        baseline={baseline.kind === "text" ? baseline.contents : null}
        onChange={edit}
      />
    </Suspense>
  );
}

function renderDocumentBody(
  document: Doc,
  props: {
    worktreePath: string;
    path: string;
    deleted: boolean;
    view: "diff" | "file" | undefined;
    baselineCommit: string | null;
    dirty: boolean;
    text: string | null;
    diffStyle: DiffPreferences["diffStyle"] | undefined;
    reveal: (FileReveal & { scrolled: boolean }) | null | undefined;
    onRevealed: (() => void) | undefined;
    focusCursor: ((cursor: HTMLElement) => void) | undefined;
    edit: (next: string) => void;
  },
): ReactNode {
  const diskProblem = unavailable(document.disk, "file");
  if (document.disk.kind === "loading") return <p role="status">Loading file…</p>;
  if (diskProblem) return <p className="changes-file-fallback">{diskProblem}</p>;
  if (document.disk.kind === "missing" && !props.deleted) {
    return <p className="changes-file-fallback">This file no longer exists.</p>;
  }
  if (props.view === "diff" && props.baselineCommit) {
    return renderDiffBody(document, props.path, props.deleted, props.text, props.diffStyle, props.edit);
  }
  return (
    <Suspense fallback={<p role="status">Loading editor…</p>}>
      <DocumentEditor
        key={`file:${String(document.seed)}`}
        path={props.path}
        view="file"
        contents={props.text}
        displayedText={props.text}
        dirty={props.dirty}
        {...(props.focusCursor ? { focusCursor: props.focusCursor } : {})}
        discussionSource={{ checkout: props.worktreePath, turn: null }}
        baseline={null}
        {...(props.reveal !== undefined ? { reveal: props.reveal } : {})}
        {...(props.onRevealed ? { onRevealed: props.onRevealed } : {})}
        onChange={props.edit}
      />
    </Suspense>
  );
}

function ConflictBanner({
  conflict,
  worktreePath,
  path,
  onSaved,
}: {
  conflict: NonNullable<Doc["conflict"]>;
  worktreePath: string;
  path: string;
  onSaved: () => void;
}) {
  return (
    <div role="alert" className="document-conflict">
      <span>
        {conflict.revision
          ? "This file changed on disk after it was opened. Your unsaved edits are kept."
          : "This file was removed or is no longer text on disk. Your unsaved edits are kept."}
      </span>
      <button type="button" onClick={() => void reloadDocument(worktreePath, path)}>
        Discard edits and reload
      </button>
      {conflict.revision && (
        <button
          type="button"
          onClick={() => void overwriteDocument(worktreePath, path).then((saved) => { if (saved) onSaved(); })}
        >
          Overwrite with my edits
        </button>
      )}
    </div>
  );
}

function ViewToggle({
  view,
  worktreePath,
  path,
  onFileView,
}: {
  view: "diff" | "file" | undefined;
  worktreePath: string;
  path: string;
  onFileView?: () => void;
}) {
  return (
    <div role="group" aria-label="Document view" className="document-views workspace-tabs">
      <button
        type="button"
        aria-pressed={view === "diff"}
        title={CHANGES_COMMANDS.diff}
        onClick={() => { setView(worktreePath, path, "diff"); }}
      >
        Diff
      </button>
      <button
        type="button"
        aria-pressed={view === "file"}
        title={CHANGES_COMMANDS.file}
        onClick={() => { onFileView?.(); setView(worktreePath, path, "file"); }}
      >
        File
      </button>
    </div>
  );
}

const OPENABLE_KINDS = new Set<Body["kind"]>(["text", "binary", "too_large"]);

function DocumentToolbar({
  worktreePath, path, document, dirty, diffable, deleted, view, revealLine, onSave, onFileView,
}: {
  worktreePath: string;
  path: string;
  document: Doc;
  dirty: boolean;
  diffable: boolean;
  deleted: boolean;
  view: "diff" | "file" | undefined;
  revealLine: number | undefined;
  onSave: (path: string) => void;
  onFileView?: () => void;
}) {
  const saveDisabled = !dirty || document.saving || document.conflict != null;
  return (
    <div className="document-toolbar">
      <OpenInExternalEditor
        root={worktreePath}
        path={path}
        {...(revealLine !== undefined ? { line: revealLine } : {})}
        available={OPENABLE_KINDS.has(document.disk.kind)}
      />
      <span className="document-path" title={path}>{path}</span>
      {dirty && <span className="document-dirty" role="status">Unsaved</span>}
      {diffable && !deleted && (
        <ViewToggle view={view} worktreePath={worktreePath} path={path} {...(onFileView ? { onFileView } : {})} />
      )}
      <button
        type="button"
        className="document-save"
        disabled={saveDisabled}
        title="Save (⌘S / Ctrl+S)"
        onClick={() => { onSave(path); }}
      >
        {document.saving ? "Saving…" : "Save"}
      </button>
    </div>
  );
}

/** One open worktree file, as complete contents or as an editable diff. */
export function DocumentPane({
  worktreePath, path, change, baselineCommit, changesGeneration,
  onSave, onSaved, diffStyle, reveal, onRevealed, onEdited, onFileView, focusCursor,
}: DocumentPaneProps) {
  const edit = (next: string) => { setDraft(worktreePath, path, next); onEdited?.(); };
  const document = useDocumentStore((state) => {
    const ws = lookup(state.workspaces, worktreePath);
    return ws ? lookup(ws.documents, path) : undefined;
  });
  const { diffable, deleted, view } = resolveDocumentMode(change, document);
  const sourcePath = change?.old_path ?? path;
  const baselineKey = `${String(baselineCommit)}:${sourcePath}:${String(changesGeneration)}`;

  useEffect(() => {
    if (view === "diff" && baselineCommit) void loadBaseline(worktreePath, path, sourcePath, baselineCommit, baselineKey);
  }, [view, worktreePath, path, sourcePath, baselineCommit, baselineKey]);

  if (!document) return null;
  const dirty = isDirty(document);
  const text = currentText(document);

  return (
    <section aria-label={`Document ${path}`} data-changes-path={path} className="flex min-h-0 flex-1 flex-col gap-2">
      <DocumentToolbar
        worktreePath={worktreePath} path={path} document={document} dirty={dirty}
        diffable={diffable} deleted={deleted} view={view} revealLine={reveal?.line}
        onSave={onSave} {...(onFileView ? { onFileView } : {})}
      />
      {document.saveError && <p role="alert">{document.saveError}</p>}
      {document.conflict && (
        <ConflictBanner conflict={document.conflict} worktreePath={worktreePath} path={path} onSaved={onSaved} />
      )}
      <div className="document-body">
        {renderDocumentBody(document, {
          worktreePath, path, deleted, view, baselineCommit, dirty, text, diffStyle, reveal, onRevealed, focusCursor, edit,
        })}
      </div>
    </section>
  );
}
