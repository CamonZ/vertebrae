import { useMutation } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";
import { commands } from "../../bindings";
import { openBranchReview } from "../../hooks/useReviews";
import { queryClient, unwrapCommand } from "../../query";
import { chatBranchOf } from "../../query/prLinks";
import { queryKeys } from "../../query/queryKeys";
import { scopeForProjectPath } from "../../query/savedProjects";
import { reviewPath } from "../../reviewRoutes";
import { useChatStore } from "../../stores/chatStore";
import {
  getProjectScopeGeneration,
  getSelectedProjectScope,
  requireProjectScope,
} from "../../stores/projectSelection";
import { openProjectById } from "../ProjectSwitcher/projectActivation";

export interface ChatReview {
  branch: string;
  /** Go to the branch's review, making it first when there is none. */
  open: () => void;
  opening: boolean;
  error: string | null;
}

async function reviewOfChat(branch: string, projectPath: string | null) {
  const selected = requireProjectScope(getSelectedProjectScope());
  const scope = projectPath ? await scopeForProjectPath(selected, projectPath) : selected;
  const reviews = await unwrapCommand(commands.listReviews(scope.project_id));
  const existing = reviews.find(({ review }) => review.branch === branch);
  if (existing) return existing.review;

  const { review } = await openBranchReview(scope.project_id, { name: branch, remote: null });
  void queryClient.invalidateQueries({ queryKey: queryKeys.reviews.list(scope) });
  return review;
}

type Sessions = ReturnType<typeof useChatStore.getState>["sessions"];

function sessionOf({ sessions }: { sessions: Sessions }, id: string | null): Sessions[string] | undefined {
  return id === null ? undefined : sessions[id];
}

/** A chat's way to the review of its branch; null for a chat without a branch of its own. */
export function useChatReview(sessionId: string | null): ChatReview | null {
  const navigate = useNavigate();
  const branch = useChatStore((state) => {
    const session = sessionOf(state, sessionId);
    return (session && chatBranchOf(session)?.branch) ?? null;
  });
  const projectPath = useChatStore((state) =>
    sessionOf(state, sessionId)?.projectPath ?? null
  );
  const mutationKey = ["open-chat-review", sessionId];
  const opening = useMutation(
    { mutationKey, mutationFn: (name: string) => reviewOfChat(name, projectPath), networkMode: "always" },
    queryClient
  );
  if (branch === null) return null;

  return {
    branch,
    open: () => {
      // `isPending` is as of the last render: two quick clicks would both pass.
      if (queryClient.isMutating({ mutationKey })) return;
      const generation = getProjectScopeGeneration();
      // Runs only while the chat is still shown.
      opening.mutate(branch, {
        onSuccess: ({ id, project_id }) => {
          if (generation !== getProjectScopeGeneration()) return;
          // The page shows the selected project's reviews only.
          void openProjectById(project_id).then((opened) => {
            if (opened) void navigate(reviewPath(id));
          });
        },
      });
    },
    opening: opening.isPending,
    error: opening.error && `The review of ${branch} could not be opened: ${opening.error.message}`,
  };
}
