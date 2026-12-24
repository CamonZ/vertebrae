import { commands, type AssociationWorktree } from "../../bindings";
import { phaseOf } from "../../chat/chatSession";
import { knownWorkingDir, releaseStandby } from "../../hooks/localChatLaunch";
import { lookupChat, useChatStore, type ChatSession } from "../../stores/chatStore";
import { readRecord } from "../../utils/chatAssociation/state";

export function available(session: ChatSession) {
  const phase = phaseOf(session);
  return ["idle", "closed", "error"].includes(phase.kind) && !phase.turn && !phase.compacting &&
    !phase.command && !phase.delivery && !phase.steering && !(phase.backend && session.queuedMessages?.length);
}

export type Props = { session: ChatSession; closeBackend: () => Promise<boolean> };

export async function inventory(project: string, anchor: string | null, execution: string | null, recording: string | null) {
  try {
    return await commands.chatWorktreeChoices(project, anchor, execution, recording);
  } catch {
    return null;
  }
}

function sameConversation(live: ChatSession | undefined, previous: ChatSession) {
  return live && available(live) && !phaseOf(live).backend && live.association === previous.association &&
    live.projectPath === previous.projectPath && live.providerResumeId === previous.providerResumeId;
}

function applyChoice(session: ChatSession, choice: AssociationWorktree, repositoryRoot: string, fresh: boolean) {
  const store = useChatStore.getState();
  const legacy = session.association;
  releaseStandby(session.id);
  store.setSessionAssociation(session.id, {
    ...(legacy && typeof legacy === "object" && !Array.isArray(legacy) ? legacy : {}),
    ...readRecord(legacy), repositoryRoot, selectedWorktree: true, defaultWorktree: false, awaitingWorktree: null,
    worktreePath: choice.path, branch: choice.branch, freshProvider: fresh,
  });
  if (fresh) store.dispatch(session.id, { domain: "runtime", kind: "resumeId", id: null });
}

async function sessionInventory(session: ChatSession) {
  const record = readRecord(session.association);
  return (await inventory(session.projectPath ?? "", record.repositoryRoot ?? record.worktreePath, knownWorkingDir(session), record.worktreePath))?.choices ?? [];
}

export async function selectCheckout({ session, closeBackend }: Props, path: string, fresh = false) {
  const rows = await sessionInventory(session);
  const choice = rows.find((row) => row.path === path);
  const main = rows.at(0);
  if (!choice || !main) return "Checkout unavailable. Choose another worktree.";
  const changed = "Conversation changed. Try again.";
  if (lookupChat(session.id) !== session || !available(session)) return changed;
  if (phaseOf(session).backend && !(await closeBackend())) return "Could not close the previous session.";
  if (!sameConversation(lookupChat(session.id), session)) return changed;
  applyChoice(session, choice, main.path, fresh);
  return "";
}
