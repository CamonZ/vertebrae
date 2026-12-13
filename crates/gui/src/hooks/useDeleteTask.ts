import {
  getSelectedProjectScope,
  getConnectionGeneration,
  sameProjectScope,
  useSelectedProjectScope,
} from "../stores/projectSelection";
import { useState, useCallback } from "react";
import { commands, type ProjectScope } from "../bindings";
import { removeTaskFromQueryCache } from "../query";

interface UseDeleteTaskOptions {
  onDeleted?: () => void;
  scope?: ProjectScope | null;
}

export function useDeleteTask(
  taskId: string | null | undefined,
  options: UseDeleteTaskOptions = {}
) {
  const selectedScope = useSelectedProjectScope();
  const hasExplicitScope = options.scope !== undefined;
  const scope = hasExplicitScope ? (options.scope ?? null) : selectedScope;
  const { onDeleted } = options;
  const [isDeleteDialogOpen, setIsDeleteDialogOpen] = useState(false);
  const [cascade, setCascade] = useState(false);
  const [isDeleting, setIsDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const openDeleteDialog = useCallback(() => {
    setIsDeleteDialogOpen(true);
    setDeleteError(null);
    setCascade(false);
  }, []);

  const closeDeleteDialog = useCallback(() => {
    setIsDeleteDialogOpen(false);
    setDeleteError(null);
  }, []);

  const confirmDelete = useCallback(async () => {
    if (!taskId || !scope) return;

    const connection = getConnectionGeneration();
    setIsDeleting(true);
    setDeleteError(null);

    try {
      const result = await commands.deleteTask(scope, taskId, cascade);
      if (result.status === "ok") {
        if (connection !== getConnectionGeneration()) return;
        removeTaskFromQueryCache(taskId, scope);
        if (!hasExplicitScope && !sameProjectScope(scope, getSelectedProjectScope()))
          return;
        setIsDeleteDialogOpen(false);
        onDeleted?.();
      } else {
        setDeleteError(result.error.message);
      }
    } catch (err) {
      setDeleteError(
        err instanceof Error ? err.message : "Failed to delete task"
      );
    } finally {
      setIsDeleting(false);
    }
  }, [hasExplicitScope, scope, taskId, cascade, onDeleted]);

  return {
    isDeleteDialogOpen,
    openDeleteDialog,
    closeDeleteDialog,
    cascade,
    setCascade,
    isDeleting,
    deleteError,
    confirmDelete,
  };
}
