import { phaseOf } from "../../chat/sessionPhase";
import { stagedMessages } from "../../chat/staging";
import { hasUndelivered } from "../../chat/submissions";
import { useUIStore } from "../../stores/uiStore";
import { homeDir } from "@tauri-apps/api/path";
import { commands } from "../../bindings";
import { releaseStandby } from "../../hooks/localChatLaunch";
import { readRecord } from "../../hooks/useChatAssociation";
import { retryCatalogSave } from "../../query/localChatPersistence";
import { applyCatalogEntries } from "../../query/localChatSessionQueries";
import { savedProjectsOptions } from "../../query/savedProjects";
import {
  getLocalChatLifecycle,
  isLocalChatLifecycleBusy,
  useChatStore,
  type ChatSession,
} from "../../stores/chatStore";
import {
  getConnectionGeneration,
  getSelectedProjectScope,
} from "../../stores/projectSelection";
import { normalizeProjectPath } from "../../utils/localChatCatalog";
import { queryClient } from "../../query/queryClient";
import type { PaletteItem } from "../CommandPalette/paletteModel";
import { contextScope } from "../CommandPalette/paletteScopes";
import { projectLocation } from "../ProjectSwitcher/projectSwitcherModel";

type CloseRuntime = () => Promise<boolean>;

/** A chat serving a task or gate belongs to that entity's project. */
function isLinked(session: ChatSession) {
  return !!session.gate || !!readRecord(session.association).ticketId;
}

function blocked(session: ChatSession) {
  if (isLinked(session))
    return "This chat is linked to a task or gate, so it stays in that project.";
  if (
    isLocalChatLifecycleBusy(getLocalChatLifecycle(session)) ||
    session.queuedMessages?.length ||
    hasUndelivered(session) ||
    stagedMessages(session).length
  )
    return "Wait for the current turn and queued messages to finish, then move the chat.";
  return null;
}

async function prepareMove(session: ChatSession, closeRuntime: CloseRuntime) {
  const reason = blocked(session);
  if (reason) return reason;

  if (phaseOf(session).backend && !(await closeRuntime()))
    return "Could not pause the chat to move it. Try again when it is idle.";

  releaseStandby(session.id);
  if (!(await retryCatalogSave()))
    return "Could not save the chat before moving it. Check the connection and try again.";

  const sessions = useChatStore.getState().sessions;
  const live = Object.prototype.hasOwnProperty.call(sessions, session.id)
    ? sessions[session.id]
    : null;
  if (
    !live ||
    live.projectPath !== session.projectPath ||
    phaseOf(live).backend ||
    blocked(live)
  )
    return "The chat changed while you were choosing. Move it again.";

  return null;
}

export function moveChatCommand(
  session: ChatSession | undefined | null,
  closeRuntime: CloseRuntime,
  projectLabel?: string
): PaletteItem | undefined {
  if (!session?.projectPath || session.parentChatId || session.discussion)
    return undefined;

  const item: PaletteItem = {
    id: "chat-move",
    scope: "chat",
    label: "Move to project",
    keywords: "transfer conversation",
    run: () => {
      useUIStore
        .getState()
        .openPalette("chat", [
          { ...contextScope("chat", [item]), initialQuery: item.label + " " },
        ]);
    },
    argument: {
      placeholder: "Search projects by name or folder…",
      heading: projectLabel ? `Move from ${projectLabel} to` : "Other projects",
      verb: "move",
      load: () => destinations(session, closeRuntime),
    },
  };
  return item;
}

async function destinations(
  session: ChatSession,
  closeRuntime: CloseRuntime
): Promise<PaletteItem[]> {
  const reason = blocked(session);
  if (reason) throw new Error(reason);

  const generation = getConnectionGeneration();
  const projects = await queryClient.fetchQuery(
    savedProjectsOptions(getSelectedProjectScope()?.connection_id ?? null)
  );
  const source = projects.find(
    (p) =>
      normalizeProjectPath(p.path) === normalizeProjectPath(session.projectPath)
  );
  if (!source) throw new Error("Could not find this chat's project among your saved projects.");

  const targets = projects.filter((p) => p.project_id !== source.project_id);
  if (!targets.length)
    throw new Error("There is no other project to move this chat to. Add one from the project switcher.");

  const home = await homeDirectory();
  return targets.map((target) => {
    const mutation = crypto.randomUUID();
    return {
      id: "chat-move-" + target.project_id,
      scope: "chat",
      label: target.slug,
      // Same row as the project switcher: name, then where it lives.
      detail: projectLocation(target.path, home),
      keywords: target.path,
      async run() {
        const live: ChatSession | undefined = Object.values(
          useChatStore.getState().sessions
        ).find((s) => s.id === session.id);
        if (
          generation !== getConnectionGeneration() ||
          !live ||
          live.projectPath !== session.projectPath ||
          (phaseOf(live).backend !== phaseOf(session).backend &&
            phaseOf(live).backend)
        )
          throw new Error("The chat changed while you were choosing. Move it again.");

        const problem = await prepareMove(live, closeRuntime);
        if (problem) throw new Error(problem);
        if (generation !== getConnectionGeneration())
          throw new Error("The connection changed while moving. Move the chat again.");

        const result = await commands.moveLocalChat(
          session.id,
          source.path,
          target.project_id,
          mutation
        );
        if (generation !== getConnectionGeneration()) return;
        if (result.status === "error") throw new Error(result.error.message);

        applyCatalogEntries(
          result.data.map((entry) => ({ id: entry.id, session: entry }))
        );
      },
    };
  });
}

async function homeDirectory(): Promise<string | null> {
  try {
    const home: unknown = await homeDir();
    return typeof home === "string" ? home : null;
  } catch {
    return null;
  }
}
