import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { SelectionDiscussionActionsContext } from "./selectionDiscussionState";
import {
  activate,
  closeDocument,
  discardDraft,
  documentOf,
  isDirty,
  openDocument,
  releaseCleanDocuments,
  saveDocument,
  saveDocuments,
  useDocumentStore,
  workspaceIn,
} from "./workspace/documentStore";
import { revealOf, type FileReveal, type WorkingSource } from "./workspace/sourceRoute";
import { useFileStatuses } from "./workspace/useFileStatuses";
import { useWorktreeWatch } from "./workspace/useWorktreeWatch";

function useOpenDocuments(worktreePath: string) {
  const { order, active, documents } = useDocumentStore((store) => workspaceIn(store, worktreePath));
  const dirtyKey = order.filter((path) => isDirty(documents[path])).join("\n");
  const dirty = useMemo(() => new Set(dirtyKey.split("\n")), [dirtyKey]);
  useEffect(() => () => { releaseCleanDocuments(worktreePath); }, [worktreePath]);

  return { order, active, dirty };
}

/** A file being opened takes the keyboard, unless the user has moved on. */
function useFileCursorRequest() {
  const sectionRef = useRef<HTMLElement>(null);
  const [request, setRequest] = useState<{
    path: string;
    focus: (cursor: HTMLElement) => void;
  } | null>(null);

  const ask = useCallback((path: string) => {
    const origin = document.activeElement;
    let pending = true;
    setRequest({
      path,
      focus(cursor) {
        if (!pending) return;
        pending = false;
        const active = cursor.ownerDocument.activeElement;
        if (active === origin || active === sectionRef.current || active === cursor.ownerDocument.body)
          cursor.focus({ preventScroll: true });
      },
    });
  }, []);

  return { sectionRef, request, ask };
}

/** The documents of a checkout, its tree's marks, and what opens and closes them. */
export function useWorktreeFiles(
  worktreePath: string,
  source: WorkingSource | null,
  turnShown: boolean,
  dismissTurn: () => void
) {
  const { order, active, dirty } = useOpenDocuments(worktreePath);
  const cursor = useFileCursorRequest();
  const [refreshToken, setRefreshToken] = useState(0);
  const refresh = useCallback(() => { setRefreshToken((value) => value + 1); }, []);
  const statuses = useFileStatuses(worktreePath, refreshToken);
  const watchError = useWorktreeWatch(worktreePath, refresh);
  const filesChanged = useContext(SelectionDiscussionActionsContext)?.filesChanged;
  useEffect(() => { filesChanged?.(); }, [filesChanged, refreshToken]);

  // References open beside a collapsed tree.
  const [treeOpen, setTreeOpen] = useState(source === null && !turnShown);
  const [reveal, setReveal] = useState<(FileReveal & { scrolled: boolean }) | null>(null);
  const [closing, setClosing] = useState<string | null>(null);
  const [closeBusy, setCloseBusy] = useState(false);

  useEffect(() => {
    if (turnShown) setTreeOpen(false);
  }, [turnShown]);
  useEffect(() => {
    if (!source) return;
    const lines = revealOf(source);
    setTreeOpen(false);
    openDocument(worktreePath, source.path);
    setReveal(lines && { ...lines, scrolled: false });
  }, [source, worktreePath]);

  const open = (path: string) => {
    dismissTurn();
    setReveal(null);
    cursor.ask(path);
    openDocument(worktreePath, path);
  };
  const save = (path: string) => {
    void saveDocument(worktreePath, path).then((saved) => {
      if (saved) refresh();
    });
  };
  const requestClose = (path: string) => {
    if (isDirty(documentOf(worktreePath, path))) setClosing(path);
    else closeDocument(worktreePath, path);
  };
  const discardClosing = () => {
    if (closing) {
      discardDraft(worktreePath, closing);
      closeDocument(worktreePath, closing);
    }
    setClosing(null);
  };
  const saveClosing = async () => {
    if (!closing) return;
    setCloseBusy(true);
    try {
      const failed = await saveDocuments(worktreePath, [closing]);
      if (failed.length === 0) {
        closeDocument(worktreePath, closing);
        refresh();
      } else if (documentOf(worktreePath, closing)) {
        // It stays open on the error or conflict it shows.
        activate(worktreePath, closing);
      }
    } finally {
      setCloseBusy(false);
      setClosing(null);
    }
  };

  return {
    sectionRef: cursor.sectionRef,
    order,
    active,
    dirty,
    statuses,
    watchError,
    refresh,
    refreshToken,
    treeOpen,
    setTreeOpen,
    open,
    save,
    requestClose,
    focusCursor: cursor.request?.path === active ? cursor.request.focus : undefined,
    reveal: reveal?.path === active ? reveal : null,
    revealed: () => { setReveal((current) => current && { ...current, scrolled: true }); },
    clearReveal: () => { setReveal(null); },
    closing: { path: closing, busy: closeBusy, cancel: () => { setClosing(null); }, discard: discardClosing, save: saveClosing },
  };
}
