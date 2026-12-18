import { harnessDisplayName, lifecycleLabel, localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import type { SessionPhase } from "../chat/chatSession";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy } from "../stores/chatStore";
import { phaseOf } from "../chat/sessionPhase";
import { utilizationLevel } from "../utils/modelContextWindow";

import type { useChatCatalog } from "../query/localChatHarnesses";
import type { ChatSession } from "../stores/chatStore";
type Catalog = ReturnType<typeof useChatCatalog>;
type Lifecycle = ReturnType<typeof getLocalChatLifecycle>;
function activity(session: ChatSession | null, lifecycle: Lifecycle, { capabilities }: Catalog) {
  const activeTurn = session?.activeTurn ?? null;
  const isWaiting = activeTurn !== null || session?.compactionActive === true;
  const activityLabel = session?.compactionActive
    ? "Compacting conversation…"
    : activeTurn?.phase === "stopping"
      ? "Stopping…"
      : "Thinking…";

  function canStop() {
    return (
      !!session?.backendSessionId &&
      lifecycle !== "closing" &&
      activeTurn !== null &&
      (!capabilities.interruptInPlace || !!activeTurn.turnId) &&
      activeTurn.phase !== "stopping"
    );
  }
  const canStopGeneration = canStop();
  // Stop stays in the header for the whole turn (disabled while stopping or
  // closing) and leaves it once the turn ends.
  const isGenerating = activeTurn !== null;

  return { isWaiting, activityLabel, canStopGeneration, isGenerating };
}
function transcript(session: ChatSession | null, { capabilities, selectedHarnessInfo }: Catalog) {
  function assistant() {
    return (
      (capabilities.nativeSettings && selectedHarnessInfo?.available ? selectedHarnessInfo.label : undefined) ??
      (session ? harnessDisplayName(session.harness) : "Assistant")
    );
  }

  return {
    assistantLabel: assistant(),
    messages: session?.messages ?? [],
    streamingAssistant: session?.streamingAssistant ?? null,
    compactionSummary: session?.compactionSummary ?? null,
    threadTotalTokens: session?.threadTotalTokens
  };
}
function context(session: ChatSession | null) {
  const usage = session?.tokenUsage ?? null;
  if (!usage || usage.max <= 0) return { usage, ctxPct: 0, ctxColor: "var(--color-ok)" };
  const ctxPct = Math.min(100, Math.round((usage.used / usage.max) * 100));
  const colors = { danger: "var(--color-err)", warn: "var(--color-warn)", ok: "var(--color-ok)" };
  const ctxColor = colors[utilizationLevel(usage.used, usage.max)];
  return { usage, ctxPct, ctxColor };
}
function eligible(
  session: ChatSession | null,
  isActive: boolean,
  { selectedModelId, supportedModelIds, lockedHarness, selectedSpeedTier }: Catalog
) {
  const ready = () => isActive || selectedSpeedTier != null || session?.providerReplay?.kind !== "loading_initial";
  return (
    ready() &&
    (lockedHarness ||
      !!session?.providerResumeId ||
      !!session?.messages.length ||
      !selectedModelId ||
      supportedModelIds.has(selectedModelId))
  );
}
function steeringAllowed(
  session: ChatSession | null,
  canSendMessage: boolean,
  hasPendingUserQuestion: boolean,
  lifecycle: Lifecycle,
  { selectedProviderId, harnessCatalog }: Catalog
) {
  const supports = () => harnessCatalog?.providers.find((p) => p.id === selectedProviderId)?.supports_steering;
  const canSteer =
    canSendMessage &&
    !hasPendingUserQuestion &&
    lifecycle === "streaming" &&
    session?.activeTurn?.phase === "active" &&
    !!session.activeTurn.turnId &&
    (supports() ?? !localChatCapabilities(session.harness).nativeSettings);
  return canSteer;
}
function labels(lifecycle: Lifecycle, isActive: boolean, canQueueMessage: boolean, hasResume: boolean, canSendMessage: boolean) {
  const isBusy = isLocalChatLifecycleBusy(lifecycle);
  const resume = hasResume || lifecycle === "closed" || lifecycle === "error";
  function submit() {
    if (lifecycle === "starting") return "Start session";
    if (lifecycle === "resuming") return "Resume session";
    if (isActive) return canQueueMessage ? "Queue message" : "Send message";
    return resume ? "Resume session" : "Start session";
  }
  function placeholder() {
    if (canQueueMessage) return "Type a message to queue...";
    if (isBusy) return lifecycleLabel(lifecycle) + "...";
    if (canSendMessage) return "Type a message...";
    return resume ? "Type a message to resume..." : "Type a message to start...";
  }
  return { submitLabel: submit(), composerPlaceholder: placeholder() };
}
function question(session: ChatSession | null) {
  const pendingQuestion = session?.messages.find((message) => message.kind === "user_question" && message.status === "pending");
  if (pendingQuestion?.kind !== "user_question") return null;
  if (pendingQuestion.presentation === "approval") return "Choose an approval option above to continue...";
  if (pendingQuestion.presentation === "fixed_choice") return "Answer the question above to continue...";
  return "Answer Claude's question above to continue...";
}
function available({ capabilities, harnessCatalog, selectedHarnessInfo }: Catalog, isActive: boolean) {
  const selectedHarnessAvailable =
    (capabilities.nativeSettings && isActive) || !harnessCatalog || selectedHarnessInfo?.available === true;
  return selectedHarnessAvailable;
}
export function chatView(session: ChatSession | null, isActive: boolean, options: Catalog) {
  const { lifecycle, isBusy, canQueueMessage } = flags(session);
  const hasResume = !!session?.providerResumeId;
  const prompt = question(session),
    hasPendingUserQuestion = !!prompt;
  const selectedHarnessAvailable = available(options, isActive);
  const blockingPrompt = blockingQuestion(prompt, options, canQueueMessage);
  const canUseComposer =
    !blockingPrompt && eligible(session, isActive, options) && selectedHarnessAvailable && (!isBusy || canQueueMessage);
  const canSendMessage = (isActive || canQueueMessage) && canUseComposer;
  const shouldStartOrResume = !isActive && canUseComposer;
  const label = labels(lifecycle, isActive, canQueueMessage, hasResume, canSendMessage);
  return {
    ...label,
    composerPlaceholder: blockingPrompt ?? label.composerPlaceholder,
    ...context(session),
    ...activity(session, lifecycle, options),
    ...transcript(session, options),
    lifecycle,
    isBusy,
    hasResume,
    canQueueMessage,
    canSendMessage,
    canUseComposer,
    hasPendingUserQuestion,
    selectedHarnessAvailable,
    shouldStartOrResume,
    canSteer: steeringAllowed(session, canSendMessage, hasPendingUserQuestion, lifecycle, options)
  };
}
function blockingQuestion(prompt: string | null, options: Catalog, queue: boolean) {
  return options.capabilities.recoverQueue && queue ? null : prompt;
}
function flags(session: ChatSession | null) {
  const phase = session ? phaseOf(session) : null;
  if (!phase || phase.kind === "replaying") return { lifecycle: "idle" as const, isBusy: false, canQueueMessage: false };
  return activeFlags(phase);
}
function activeFlags(phase: Exclude<SessionPhase, { kind: "replaying" }>) {
  const lifecycle = phase.kind;
  switch (lifecycle) {
    case "sending":
    case "streaming":
      return { lifecycle, isBusy: true, canQueueMessage: !!phase.backend };
    case "starting":
    case "resuming":
    case "compacting":
    case "closing":
      return { lifecycle, isBusy: true, canQueueMessage: false };
    case "closed":
    case "idle":
    case "error":
      return { lifecycle, isBusy: false, canQueueMessage: false };
  }
}
