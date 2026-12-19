import { optionalPhase } from "../chat/chatSession";
import { useEffect, useMemo } from "react";
import type { GateDraft, GateField, LocalChatGateBinding } from "../bindings";
import {
  getLocalChatLifecycle,
  isLocalChatLifecycleBusy,
  useChatStore,
  type ChatSession,
} from "../stores/chatStore";
import { usePreferencesStore } from "../stores/preferencesStore";
import type { GateChatStatus } from "../utils/gateChat";
import {
  remainingFields,
  stallBaselineMs,
  stalledUserTurns,
  steeringHintText,
  steeringTier,
  type GateSteeringTier,
} from "../utils/gateDraft";
import { sendGateHiddenTurn } from "./useGateChat";
import { useGateFields } from "./useGateFields";

export interface GateSteering {
  tier: GateSteeringTier;
  /** Completed user turns since the draft last changed. */
  stalledTurns: number;
  /** Fields the draft still needs, with their questions. */
  remaining: GateField[];
  /** Restart the stall count ("Keep going"). */
  keepGoing: () => void;
}

function sessionById(
  sessions: Partial<Record<string, ChatSession>>,
  sessionId: string
): ChatSession | undefined {
  return sessions[sessionId];
}

/**
 * Steers a stalled draftable gate chat from draft progress. The stall count
 * is the user's completed turns since the draft last changed, the gate was
 * re-entered, or the user chose to keep going; past the soft threshold one
 * hidden hint is sent per stall, and the form and escape tiers are rendered
 * by the caller.
 */
export function useGateSteering(
  sessionId: string,
  gate: LocalChatGateBinding,
  status: GateChatStatus,
  draft: GateDraft | null
): GateSteering {
  // Field selectors: live text deltas replace the session object every batch,
  // and none of these fields change with them.
  const busy = useChatStore((state) =>
    isLocalChatLifecycleBusy(getLocalChatLifecycle(state.sessions[sessionId]))
  );
  const messages = useChatStore(
    (state) => sessionById(state.sessions, sessionId)?.messages
  );
  const hasBackendSession = useChatStore(
    (state) => !!optionalPhase(sessionById(state.sessions, sessionId))?.backend
  );
  const resetAt = useChatStore(
    (state) =>
      sessionById(state.sessions, sessionId)?.gateSteering?.resetAt ?? null
  );
  const softHintBaseline = useChatStore(
    (state) =>
      sessionById(state.sessions, sessionId)?.gateSteering?.softHintBaseline ??
      null
  );
  const setGateSteering = useChatStore((state) => state.setGateSteering);
  const thresholds = usePreferencesStore((state) => state.gateSteeringThresholds);

  const baseline = stallBaselineMs(
    status.draftUpdatedAt,
    status.waitingSince,
    resetAt
  );
  const stalledTurns = useMemo(
    () => stalledUserTurns(messages ?? [], baseline, busy),
    [baseline, busy, messages]
  );
  const fields = useGateFields(gate.output_schema);
  const remaining = useMemo(
    () => remainingFields(fields, draft),
    [draft, fields]
  );
  const tier =
    draft && remaining.length > 0
      ? steeringTier(stalledTurns, thresholds)
      : "none";

  const hintDue =
    tier !== "none" &&
    !busy &&
    hasBackendSession &&
    baseline !== softHintBaseline;
  useEffect(() => {
    if (!hintDue) return;
    setGateSteering(sessionId, { softHintBaseline: baseline });
    void sendGateHiddenTurn(sessionId, steeringHintText(remaining));
  }, [baseline, hintDue, remaining, sessionId, setGateSteering]);

  return {
    tier,
    stalledTurns,
    remaining,
    keepGoing: () => {
      setGateSteering(sessionId, {
        resetAt: Date.now(),
        softHintBaseline: null,
      });
    },
  };
}
