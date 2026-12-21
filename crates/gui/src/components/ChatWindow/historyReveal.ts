import { useCallback, useEffect, useRef } from "react";
import type { LocalChatTicketGroup } from "../../utils/localChatSessionGroups";

export interface RevealedSession {
  sessionId: string;
  revision: number;
}

interface RevealedTickets {
  projectId: string;
  ticketGroups: LocalChatTicketGroup[];
  revealSession: RevealedSession | null | undefined;
  activeRunId: string | null | undefined;
  onExpandTickets: (keys: readonly string[]) => void;
}

export const ticketKey = (projectId: string, groupId: string) => `${projectId}:${groupId}`;

function findGroupPath(groups: LocalChatTicketGroup[], matches: (g: LocalChatTicketGroup) => boolean): LocalChatTicketGroup[] {
  for (const group of groups) {
    if (matches(group)) return [group];

    const children = findGroupPath(group.children ?? [], matches);
    if (children.length) return [group, ...children];
  }

  return [];
}

export function useRevealedTickets(
  { projectId, ticketGroups, revealSession, activeRunId, onExpandTickets }: RevealedTickets
) {
  const keysOf = useCallback(
    (path: LocalChatTicketGroup[]) => path.map((group) => ticketKey(projectId, group.id)),
    [projectId]
  );

  const handledReveal = useRef(revealSession);
  const revealedGroupPath = useRef<string | null>(null);
  useEffect(() => {
    if (!revealSession || (handledReveal.current === revealSession && revealedGroupPath.current === null)) return;

    const path = findGroupPath(ticketGroups, (g) => g.sessions.some((s) => s.id === revealSession.sessionId));
    if (!path.length) return;

    const signature = JSON.stringify(path.map((g) => g.id));
    if (handledReveal.current === revealSession && revealedGroupPath.current === signature) return;

    handledReveal.current = revealSession;
    revealedGroupPath.current = signature;
    onExpandTickets(keysOf(path));
  }, [keysOf, onExpandTickets, revealSession, ticketGroups]);

  useEffect(() => {
    if (!activeRunId) return;

    const path = findGroupPath(ticketGroups, (g) => !!g.runs?.some((r) => r.id === activeRunId));
    if (path.length) onExpandTickets(keysOf(path));
  }, [activeRunId, keysOf, onExpandTickets, ticketGroups]);
}

export function useRevealedRow(
  revealSession: RevealedSession | null | undefined,
  ticketGroups: LocalChatTicketGroup[],
  expandedTickets: ReadonlySet<string>
) {
  const sectionRef = useRef<HTMLElement>(null);
  const scrolledReveal = useRef(revealSession);

  useEffect(() => {
    if (!revealSession || scrolledReveal.current === revealSession) return;

    const frame = requestAnimationFrame(() => {
      const button = historyRowButton(sectionRef.current, revealSession.sessionId);
      if (!button) return;

      scrolledReveal.current = revealSession;
      focusHistoryRow(button);
    });

    return () => { cancelAnimationFrame(frame); };
  }, [revealSession, ticketGroups, expandedTickets]);

  return sectionRef;
}

export function historyRowButtons(root: HTMLElement | null): HTMLButtonElement[] {
  return [...(root?.querySelectorAll<HTMLButtonElement>("[data-history-session]") ?? [])];
}

function historyRowButton(root: HTMLElement | null, sessionId: string): HTMLButtonElement | undefined {
  return historyRowButtons(root).find((button) => button.dataset.historySession === sessionId);
}

export function focusHistoryRow(button: HTMLButtonElement) {
  button.focus();
  button.scrollIntoView({ block: "nearest", inline: "nearest" });
}
