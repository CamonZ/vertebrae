import type { JsonValue } from "../bindings";
import type { ChatSession } from "../stores/chatStore";
import { chatBranchOf, keepPrLinks, withPrCheckout, withPrLink, type ChatPrLink } from "../query/prLinks";
import { mergeToolAnnotations, toolAnnotationEntries } from "./toolAnnotations";
import type { LocalChatAnnotation } from "../bindings";
import type { ProviderReplayState } from "./replay";

type Title = Pick<ChatSession, "title" | "titleStatus" | "titleConfidence" | "titleUserMessageCount">;

export type MetadataEvent = { domain: "metadata" } & (
  | { kind: "title"; title: string; manual: boolean }
  | { kind: "restoreTitle"; expected: string; previous: Title }
  | { kind: "association"; association: JsonValue }
  | { kind: "checkout"; worktreePath: string; branch: string; github: Parameters<typeof withPrCheckout>[3] }
  | { kind: "link"; link: ChatPrLink }
  | { kind: "diagnostic"; diagnostic: string | null }
  | { kind: "history"; source: ChatSession; messages: ChatSession["messages"] }
  | { kind: "child"; active: boolean; turnId: string | null }
  | { kind: "stopChildren" }
  | {
      kind: "thread";
      label: string | null;
      title: string | null;
      child: ChatSession["providerChild"];
      parent: string | null;
    }
);

function restoreTitle(session: ChatSession, previous: Title) {
  const next = { ...session };
  for (const key of ["title", "titleStatus", "titleConfidence", "titleUserMessageCount"] as const) {
    if (previous[key] === undefined) Reflect.deleteProperty(next, key);
    else Object.assign(next, { [key]: previous[key] });
  }
  return next;
}

function stale(child: NonNullable<ChatSession["providerChild"]>, active: boolean, turnId: string | null) {
  if (!turnId) return false;
  return active ? turnId === child.settledTurnId : child.active && child.turnId && turnId !== child.turnId;
}

function childActivity(session: ChatSession, active: boolean, turnId: string | null) {
  const child = session.providerChild;
  if (!child) return session;
  if (stale(child, active, turnId)) return session;

  const settledTurnId = !active && turnId ? turnId : child.settledTurnId;
  const nextId = turnId ?? child.turnId;
  if (child.active === active && child.turnId === nextId && child.settledTurnId === settledTurnId)
    return session;

  return {
    ...session,
    providerChild: { ...child, active, turnId: nextId, ...(settledTurnId && { settledTurnId }) },
  };
}

function updateAssociation(
  session: ChatSession,
  event: Extract<MetadataEvent, { kind: "checkout" | "link" | "association" }>
): ChatSession {
  if (session.discussion) return session;
  const current = session.association;
  if (event.kind === "association")
    return { ...session, association: keepPrLinks(current, event.association) };
  if (!current || typeof current !== "object" || Array.isArray(current)) return session;
  if (event.kind === "checkout") {
    const { worktreePath, branch, github } = event;
    if (current.worktreePath !== worktreePath) return session;
    const association = withPrCheckout(current, worktreePath, branch, github);
    return association === current ? session : { ...session, association };
  }

  return linkPr(session, current, event.link);
}

function linkPr(
  session: ChatSession,
  current: NonNullable<Extract<JsonValue, { [key: string]: unknown }>>,
  link: ChatPrLink
) {
  const target = chatBranchOf(session);
  if (target?.worktreePath !== link.worktreePath || target.branch !== link.branch) return session;
  return { ...session, association: withPrLink(current, link) };
}

function recover(session: ChatSession, source: ChatSession, messages: ChatSession["messages"]) {
  return session.messages === source.messages &&
    session.providerResumeId === source.providerResumeId &&
    session.providerId === source.providerId &&
    session.projectPath === source.projectPath
    ? { ...session, messages }
    : session;
}

export function reduceMetadata(session: ChatSession, event: MetadataEvent): ChatSession {
  if (event.kind === "title") return setTitle(session, event.title, event.manual);
  if (event.kind === "restoreTitle")
    return session.title === event.expected && session.titleStatus === "manual"
      ? restoreTitle(session, event.previous)
      : session;
  if (event.kind === "diagnostic")
    return (session.associationDiagnostic ?? null) === event.diagnostic
      ? session
      : { ...session, associationDiagnostic: event.diagnostic };
  return reduceDetails(session, event);
}

function reduceDetails(
  session: ChatSession,
  event: Exclude<MetadataEvent, { kind: "title" | "restoreTitle" | "diagnostic" }>
): ChatSession {
  switch (event.kind) {
    case "child":
      return childActivity(session, event.active, event.turnId);
    case "thread":
      return thread(session, event);
    case "stopChildren":
      return session.providerChildrenStopped ? session : { ...session, providerChildrenStopped: true };
    case "history":
      return recover(session, event.source, event.messages);
    case "link":
    case "checkout":
    case "association":
      return updateAssociation(session, event);
  }
}

function setTitle(session: ChatSession, title: string, manual: boolean): ChatSession {
  if (!title || (!manual && session.title?.trim())) return session;
  return {
    ...session,
    title,
    titleStatus: manual ? "manual" : "generated",
    titleConfidence: manual ? null : 1,
  };
}

export type HistoryEvent = { domain: "history" } & (
  | { kind: "paging"; replay: ProviderReplayState }
  | { kind: "annotation"; annotation: LocalChatAnnotation }
  | { kind: "loading"; token: number }
  | { kind: "annotations"; token: number; entries: LocalChatAnnotation[] }
);

export function reduceHistory(session: ChatSession, event: HistoryEvent): ChatSession {
  const { id, toolAnnotations } = session;
  switch (event.kind) {
    case "paging":
      return { ...session, providerReplay: event.replay };
    case "loading":
      return { ...session, toolAnnotationsLoad: event.token };
    case "annotation":
      return event.annotation.session_id === id
        ? { ...session, toolAnnotations: mergeToolAnnotations(id, toolAnnotations, [event.annotation]) }
        : session;
    case "annotations": {
      if (session.toolAnnotationsLoad !== event.token || !event.entries.length) return session;
      const loaded = mergeToolAnnotations(id, undefined, event.entries);
      return {
        ...session,
        toolAnnotations: mergeToolAnnotations(id, loaded, toolAnnotationEntries(toolAnnotations)),
      };
    }
  }
}

function thread(session: ChatSession, event: Extract<MetadataEvent, { kind: "thread" }>): ChatSession {
  const { label } = event;
  const rename = label && unnamed(session);
  const child = session.providerChild ? undefined : event.child;
  const parent = changedParent(session, event.parent);
  if (!rename && !child && !parent) return session;

  return {
    ...session,
    ...(rename && { label, title: event.title || label }),
    ...(child && { providerChild: child }),
    ...(parent && { providerParentResumeId: event.parent }),
  };
}

function unnamed(session: ChatSession) {
  return session.label === "Agent" && session.title === "Agent";
}

function changedParent(session: ChatSession, parent: string | null) {
  return parent && session.providerParentResumeId !== parent;
}
