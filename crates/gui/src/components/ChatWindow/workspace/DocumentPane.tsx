import { OpenInExternalEditor } from "./OpenInExternalEditor";
import { lazy, Suspense, type ReactNode } from "react";
import {
  currentText,
  isDirty,
  overwriteDocument,
  reloadDocument,
  setDraft,
  useDocumentStore,
  type Body,
} from "./documentStore";
import type { FileReveal } from "./sourceRoute";

type Doc = ReturnType<typeof useDocumentStore.getState>["workspaces"][string]["documents"][string];

const DocumentEditor = lazy(() => import("./DocumentEditor"));

export interface DocumentPaneProps {
  worktreePath: string;
  path: string;
  onSave: (path: string) => void;
  onSaved: () => void;
  /** Lines to select, and scroll to unless already `scrolled`. */
  reveal?: (FileReveal & { scrolled: boolean }) | null;
  onRevealed?: () => void;
  /** Called on every edit of the document. */
  onEdited?: () => void;
  focusCursor?: (cursor: HTMLElement) => void;
}

function lookup<T>(record: Record<string, T>, key: string): T | undefined {
  return Object.prototype.hasOwnProperty.call(record, key) ? record[key] : undefined;
}

function unavailable(body: Body): string | null {
  switch (body.kind) {
    case "binary":
      return "Binary file — not shown";
    case "too_large":
      return "This file exceeds the 2 MiB edit limit — not shown";
    case "unreadable":
    case "error":
      return body.message;
    case "text":
    case "loading":
    case "missing":
      return null;
  }
}

function renderDocumentBody(
  document: Doc,
  props: {
    worktreePath: string;
    path: string;
    dirty: boolean;
    text: string | null;
    reveal: (FileReveal & { scrolled: boolean }) | null | undefined;
    onRevealed: (() => void) | undefined;
    focusCursor: ((cursor: HTMLElement) => void) | undefined;
    edit: (next: string) => void;
  },
): ReactNode {
  const diskProblem = unavailable(document.disk);
  if (document.disk.kind === "loading") return <p role="status">Loading file…</p>;
  if (diskProblem) return <p className="changes-file-fallback">{diskProblem}</p>;
  if (document.disk.kind === "missing") {
    return <p className="changes-file-fallback">This file no longer exists.</p>;
  }
  return (
    <Suspense fallback={<p role="status">Loading editor…</p>}>
      <DocumentEditor
        key={document.seed}
        path={props.path}
        contents={props.text}
        displayedText={props.text}
        dirty={props.dirty}
        {...(props.focusCursor ? { focusCursor: props.focusCursor } : {})}
        discussionSource={{ checkout: props.worktreePath, turn: null }}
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

const OPENABLE_KINDS = new Set<Body["kind"]>(["text", "binary", "too_large"]);

function DocumentToolbar({
  worktreePath, path, document, dirty, revealLine, onSave,
}: {
  worktreePath: string;
  path: string;
  document: Doc;
  dirty: boolean;
  revealLine: number | undefined;
  onSave: (path: string) => void;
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

/** One open worktree file, with its complete contents. */
export function DocumentPane({
  worktreePath, path, onSave, onSaved, reveal, onRevealed, onEdited, focusCursor,
}: DocumentPaneProps) {
  const edit = (next: string) => { setDraft(worktreePath, path, next); onEdited?.(); };
  const document = useDocumentStore((state) => {
    const ws = lookup(state.workspaces, worktreePath);
    return ws ? lookup(ws.documents, path) : undefined;
  });
  if (!document) return null;
  const dirty = isDirty(document);
  const text = currentText(document);

  return (
    <section aria-label={`Document ${path}`} data-changes-path={path} className="flex min-h-0 flex-1 flex-col gap-2">
      <DocumentToolbar
        worktreePath={worktreePath} path={path} document={document} dirty={dirty}
        revealLine={reveal?.line} onSave={onSave}
      />
      {document.saveError && <p role="alert">{document.saveError}</p>}
      {document.conflict && (
        <ConflictBanner conflict={document.conflict} worktreePath={worktreePath} path={path} onSaved={onSaved} />
      )}
      <div className="document-body">
        {renderDocumentBody(document, {
          worktreePath, path, dirty, text, reveal, onRevealed, focusCursor, edit,
        })}
      </div>
    </section>
  );
}
