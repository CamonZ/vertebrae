import type { Task } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { enclosingEpicId } from "./taskDraft";

export function openTaskDraft(tasks: readonly Task[]) {
  const { project, openDraft } = useUIStore.getState();
  const selectedTaskId = project.selection?.type === "task" ? project.selection.taskId : null;

  openDraft(enclosingEpicId(selectedTaskId, tasks));
}
