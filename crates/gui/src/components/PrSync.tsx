import type { Task } from "../bindings";
import { useQuery } from "@tanstack/react-query";
import { useShallow } from "zustand/react/shallow";
import { readRecord } from "../hooks/useChatAssociation";
import { cachedTasksById } from "../query/cachedTasks";
import { useBranchPr } from "../query/githubPrQueries";
import { projectIdLookupByPath, savedProjectsOptions } from "../query/savedProjects";
import { retainedProjectScopes } from "../query/retainedProject";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { chatBranchOf, chatPrLinkOf } from "../stores/prLinks";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { isTaskDone } from "../utils/runState";

function Watch({ worktreePath, branch }: { worktreePath: string; branch: string }) {
  useBranchPr(worktreePath, branch);
  return null;
}

export function PrSync() {
  const scope = useSelectedProjectScope();
  const id = scope?.connection_id ?? null;
  useQuery({ ...savedProjectsOptions(id), enabled: !!id });
  const chats = useChatStore(useShallow((s) => Object.values(s.sessions).filter((c) => !!chatBranchOf(c))));
  if (!scope) return null;
  const owner = projectIdLookupByPath(scope.connection_id, retainedProjectScopes(scope.connection_id));
  const branches = new Map<string, React.ReactNode>();
  for (const chat of chats) {
    const target = watchedBranch(chat);
    if (!target) continue;
    const { at, ticket } = target;
    const project = chat.projectPath ? owner(chat.projectPath) : scope.project_id;
    const task = project && cachedTasksById({ ...scope, project_id: project }).get(ticket);
    if (task && finished(task)) continue;
    const key = JSON.stringify(at);
    branches.set(key, <Watch key={key} {...at} />);
  }
  return <>{[...branches.values()]}</>;
}

function watchedBranch(chat: ChatSession) {
  const at = chatBranchOf(chat);
  const ticket = readRecord(chat.association).ticketId;
  return at && ticket && chatPrLinkOf(chat)?.pr !== null ? { at, ticket } : null;
}

function finished(task: Task) {
  return task.archived || isTaskDone(task, task.run_controls?.active_run ?? null);
}
