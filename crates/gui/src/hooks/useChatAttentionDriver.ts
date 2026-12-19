import { useEffect, useRef } from "react";
import { phaseOf } from "../chat/chatSession";
import { replayBusy } from "../chat/replay";
import { useUIStore } from "../stores/uiStore";
import { commands } from "../bindings";
import { lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { chatTurnSignals, type CompletedTurn, type TurnDecision } from "../utils/chatAttention";
import { localChatActivityStatus } from "../utils/localChatActivity";

export type TurnAttentionPlan =
  | { kind: "skip" }
  | { kind: "ask"; turn: CompletedTurn }
  | { kind: "lookup"; turn: CompletedTurn };

function isSessionSkipped(session: ChatSession): boolean {
  return !!session.discussion || !!session.providerChild || !!session.gate || phaseOf(session).kind === "error";
}

export function planTurnAttention(
  session: ChatSession,
  decisions: Readonly<Record<string, TurnDecision>>,
  viewedTurnKey: string | null,
  live: boolean
): TurnAttentionPlan {
  if (isSessionSkipped(session)) return { kind: "skip" };
  const signals = chatTurnSignals(session.messages);
  const turn = signals.completedTurn;
  if (!turn || turn.key in decisions || signals.blocked) return { kind: "skip" };
  if (!live) return viewedTurnKey === turn.key ? { kind: "skip" } : { kind: "lookup", turn };
  return (session.queuedMessages?.length ?? 0) > 0 ? { kind: "skip" } : { kind: "ask", turn };
}

const decisionOf = {
  needs_you: "needs_you",
  your_turn: "your_turn",
  undecided: "undecided",
} as const satisfies Record<string, TurnDecision>;

const sessionOf = (sessions: Record<string, ChatSession>, id: string): ChatSession | undefined =>
  Object.prototype.hasOwnProperty.call(sessions, id) ? sessions[id] : undefined;

export function useChatAttentionDriver(sessionId: string) {
  const messages = useChatStore((s) => sessionOf(s.sessions, sessionId)?.messages);
  const working = useChatStore((s) => {
    const session = sessionOf(s.sessions, sessionId);
    return !!session && localChatActivityStatus(session) === "working";
  });
  const replayLoading = useChatStore((s) => replayBusy(sessionOf(s.sessions, sessionId)?.providerReplay));
  const sawWorking = useRef(false);

  useEffect(() => { if (working) sawWorking.current = true; }, [working]);
  useEffect(() => () => { useUIStore.getState().forgetSession(sessionId); }, [sessionId]);

  useEffect(() => {
    if (!messages || working || replayLoading) return;
    const session = lookupChat(sessionId);
    if (!session) return;
    const attention = useUIStore.getState();
    const plan = planTurnAttention(
      session,
      attention.connection.decisions[sessionId] ?? {},
      attention.connection.viewed[sessionId] ?? null,
      sawWorking.current
    );
    if (plan.kind === "skip") return;
    sawWorking.current = false;

    const { turn } = plan;
    const record = (decision: TurnDecision) => {
      const current = useUIStore.getState();
      if (
        current.connection.connectionId === attention.connection.connectionId &&
        lookupChat(sessionId)?.projectPath === session.projectPath
      ) {
        current.setTurnDecision(sessionId, turn.key, decision);
      }
    };
    record(plan.kind === "ask" ? "asking" : "undecided");

    void commands
      .classifyChatTurnAttention({
        project_path: session.projectPath ?? null,
        session_id: sessionId,
        turn_key: turn.key,
        message: turn.message,
        allow_inference: plan.kind === "ask",
      })
      .then((result) => {
        if (result.status === "ok") record(decisionOf[result.data]);
        else {
          console.info("[chat_attention] turn check unavailable", { sessionId, error: result.error.message });
          if (plan.kind === "ask") record("your_turn");
        }
      })
      .catch((error: unknown) => {
        console.info("[chat_attention] turn check failed", { sessionId, error });
        if (plan.kind === "ask") record("your_turn");
      });
  }, [messages, working, replayLoading, sessionId]);
}
