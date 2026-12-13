import {
  getConnectionGeneration,
  getSelectedProjectScope,
  sameProjectScope,
} from "../stores/projectSelection";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";
import { useState, useCallback } from "react";
import { commands } from "../bindings";
import { removeTaskFromQueryCache } from "../query";

interface UseDeleteTaskOptions {
  onDeleted?: () => void;
  target?: ProjectTarget;
}

export function useDeleteTask(
  taskId: string | null | undefined,
  options: UseDeleteTaskOptions = {}
) {
  const target = options.target ?? SELECTED_PROJECT_TARGET;
  const { scope } = useProjectQueryTarget(target);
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
        if (
          target.kind === "selected" &&
          !sameProjectScope(scope, getSelectedProjectScope())
        )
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
  }, [target.kind, scope, taskId, cascade, onDeleted]);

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
