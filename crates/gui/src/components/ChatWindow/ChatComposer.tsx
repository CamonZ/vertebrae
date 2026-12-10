import { CatalogSaveWarning } from "./CatalogSaveWarning";
import { useEffect, useRef, useState, type RefObject } from "react";
import { ChatInput } from "../ChatInput";
import { ContextRing } from "./ContextRing";
import type {
  LocalChatHarnessCatalog,
  LocalChatHarnessInfo,
  LocalChatProviderInfo,
} from "../../bindings";
import type { ChatSession } from "../../stores/chatStore";
import {
  formatTextCommentsForReply,
  type PendingComment,
} from "./assistantTextComments";
import { focusPaneTranscript } from "./chatAreas";
import { PendingCommentChips } from "./PendingCommentChips";
import { focusPendingComments } from "./pendingComments";
import { isAttachment, mainChatTranscriptOf } from "./pendingComments";

import {
  LOCAL_CHAT_HARNESS_UNAVAILABLE_MESSAGE,
  LOCAL_CHAT_UNAVAILABLE_MESSAGE,
  localChatCapabilities,
} from "./chatHelpers";
import { Dropdown } from "../molecules/Dropdown";
import { Select } from "../atoms/Select";
import { permissionModeOptions } from "./permissionModeOptions";

function useHarnessPickerState(
  visibleHarness: LocalChatHarnessInfo | null,
  session: ChatSession,
  isActive: boolean,
  lockedHarness: boolean,
  hasResume: boolean,
  hasAvailableHarness: boolean,
  supportedModelIds: Set<string>,
  reasoningEfforts: LocalChatHarnessInfo["reasoning_efforts"],
  supportedReasoningEffortIds: Set<string>,
  supportedSpeedTierIds: Set<string>
) {
  if (!visibleHarness) return null;

  const selectedModelUnsupported =
    !!session.selectedModelId &&
    !supportedModelIds.has(session.selectedModelId);
  const selectedReasoningEffortUnsupported =
    !!session.selectedReasoningEffort &&
    !supportedReasoningEffortIds.has(session.selectedReasoningEffort);
  const selectedSpeedTierUnsupported =
    !!session.selectedSpeedTier &&
    !supportedSpeedTierIds.has(session.selectedSpeedTier);

  // Model and effort apply per turn: a live or resumed conversation switches
  // in place on its next turn, so neither picker locks once it has started.
  // Without a selection a started conversation keeps its current setting.
  const hasConversation =
    isActive || lockedHarness || hasResume || !!session.providerResumeId;
  const modelPickerDisabled =
    !visibleHarness.available || (visibleHarness.models ?? []).length === 0;
  const modelDefaultLabel = hasConversation
    ? "Current model"
    : visibleHarness.default_model_id
      ? "Default model"
      : "CLI default";

  const effortPickerDisabled =
    !visibleHarness.available || reasoningEfforts.length === 0;
  const effortDefaultLabel = hasConversation
    ? "Current effort"
    : visibleHarness.default_reasoning_effort
      ? "Default effort"
      : "Provider default";
  const speedPickerDisabled =
    !visibleHarness.available || supportedSpeedTierIds.size === 0;
  const speedPickerDisabledReason = !visibleHarness.available
    ? LOCAL_CHAT_HARNESS_UNAVAILABLE_MESSAGE
    : undefined;

  const unavailableMessage = !visibleHarness.available
    ? lockedHarness
      ? LOCAL_CHAT_HARNESS_UNAVAILABLE_MESSAGE
      : !hasAvailableHarness
        ? LOCAL_CHAT_UNAVAILABLE_MESSAGE
        : null
    : null;

  return {
    hasConversation,
    selectedModelUnsupported,
    selectedReasoningEffortUnsupported,
    modelPickerDisabled,
    modelDefaultLabel,
    effortPickerDisabled,
    effortDefaultLabel,
    selectedSpeedTierUnsupported,
    speedPickerDisabled,
    speedPickerDisabledReason,
    unavailableMessage,
  };
}

interface ChatComposerProps {
  session: ChatSession;
  inputValue: string;
  setInputValue: (value: string) => void;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  harnessCatalog: LocalChatHarnessCatalog | null;
  visibleHarness: LocalChatHarnessInfo | null;
  providerOptions: Array<{
    provider: LocalChatProviderInfo;
    info: LocalChatHarnessInfo;
  }>;
  /** Provider selected for the session; the harness is derived from it. */
  selectedProviderId: string;
  supportedModelIds: Set<string>;
  reasoningEfforts?: LocalChatHarnessInfo["reasoning_efforts"];
  supportedReasoningEffortIds: Set<string>;
  speedTiers: NonNullable<LocalChatHarnessInfo["speed_tiers"]>;
  supportedSpeedTierIds: Set<string>;
  isBusy: boolean;
  isActive: boolean;
  lockedHarness: boolean;
  hasResume: boolean;
  hasAvailableHarness: boolean;
  canUseComposer: boolean;
  canSendMessage: boolean;
  shouldStartOrResume: boolean;
  submitLabel: string;
  composerPlaceholder: string;
  ctxPct: number;
  ctxColor: string;
  usage: { used: number; max: number } | null;
  threadTotalTokens?: number;
  pendingComments?: readonly PendingComment[];
  onUpdateComment?: (id: string, body: string) => void;
  onRemoveComment?: (id: string) => void;
  /** Bring a diff comment into view in the diff it was written on. */
  onNavigateComment?: (id: string) => void;
  /** The hovered or pinned comment, whose target is highlighted. */
  onActiveCommentChange?: (id: string | null) => void;
  /** Pin a comment's details open, as a click on its chip does. */
  openCommentRequest?: { id: string; nonce: number } | null;
  onSend: (message?: string) => boolean | void;
  onSteer?: () => void;
  isSteering?: boolean;
  steeringStatus?: string;
  /** Steering delivery phase; a failure renders as a warning row. */
  steeringPhase?: "pending" | "confirmed" | "failed";
  onStartSession: (initialPrompt?: string) => boolean | void;
  onHarnessChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onModelChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onReasoningEffortChange: (
    event: React.ChangeEvent<HTMLSelectElement>
  ) => void;
  onSpeedTierChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onPermissionModeChange: (value: string) => void;
  /** Set to the model settings opener while the chip shows, else null. */
  modelSettingsHandle?: RefObject<(() => void) | null>;
}

export function ChatComposer({
  session,
  inputValue,
  setInputValue,
  inputRef,
  harnessCatalog,
  visibleHarness,
  providerOptions,
  selectedProviderId,
  supportedModelIds,
  reasoningEfforts,
  supportedReasoningEffortIds,
  speedTiers,
  supportedSpeedTierIds,
  isBusy,
  isActive,
  lockedHarness,
  hasResume,
  hasAvailableHarness,
  canUseComposer,
  canSendMessage,
  shouldStartOrResume,
  submitLabel,
  composerPlaceholder,
  ctxPct,
  ctxColor,
  usage,
  threadTotalTokens,
  pendingComments = [],
  onUpdateComment,
  onRemoveComment,
  onNavigateComment,
  onActiveCommentChange,
  openCommentRequest = null,
  onSend,
  onSteer,
  isSteering,
  steeringStatus,
  steeringPhase,
  onStartSession,
  onHarnessChange,
  onModelChange,
  onReasoningEffortChange,
  onSpeedTierChange,
  onPermissionModeChange,
  modelSettingsHandle,
}: ChatComposerProps) {
  const [modelSettingsOpen, setModelSettingsOpen] = useState(false);
  const modelSettingsRef = useRef<HTMLDivElement | null>(null);
  const modelSettingsTriggerRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (!modelSettingsOpen) return;
    const dismiss = (event: PointerEvent | MouseEvent) => {
      if (!modelSettingsRef.current?.contains(event.target as Node)) {
        setModelSettingsOpen(false);
      }
    };
    // Escape closes it wherever focus is: picking a model re-renders the
    // pickers and can drop focus out of the popover. An open picker menu
    // stops its own Escape first.
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      setModelSettingsOpen(false);
      modelSettingsTriggerRef.current?.focus();
    };
    document.addEventListener("mousedown", dismiss);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", dismiss);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [modelSettingsOpen]);
  // The popover is a dialog: focus its first control on open, so it works
  // from the keyboard (chip or palette) and Escape hands focus back.
  useEffect(() => {
    if (!modelSettingsOpen) return;
    modelSettingsRef.current
      ?.querySelector<HTMLElement>(
        ".hc-model-pop :is(button, select, input):not(:disabled)"
      )
      ?.focus();
  }, [modelSettingsOpen]);
  const availableReasoningEfforts =
    reasoningEfforts ?? visibleHarness?.reasoning_efforts ?? [];
  const availablePermissionModes = permissionModeOptions(
    session.harness,
    visibleHarness?.permission_modes
  );
  const picker = useHarnessPickerState(
    visibleHarness,
    session,
    isActive,
    lockedHarness,
    hasResume,
    hasAvailableHarness,
    supportedModelIds,
    availableReasoningEfforts,
    supportedReasoningEffortIds,
    supportedSpeedTierIds
  );
  const hasModelSettings = Boolean(
    (visibleHarness && picker) || harnessCatalog
  );
  useEffect(() => {
    if (!modelSettingsHandle) return;
    modelSettingsHandle.current = hasModelSettings
      ? () => setModelSettingsOpen(true)
      : null;
    return () => {
      modelSettingsHandle.current = null;
    };
  }, [hasModelSettings, modelSettingsHandle]);
  const canEditModel =
    visibleHarness &&
    (!localChatCapabilities(visibleHarness.harness).nativeSettings ||
      !!visibleHarness.models?.length ||
      !!visibleHarness.default_model_id);
  const defaultSpeedTierId =
    speedTiers.find((tier) => tier.is_default)?.id ?? speedTiers[0]?.id ?? "";
  const modelSummary = (() => {
    if (!visibleHarness || !picker) return null;
    const selectedModel = (visibleHarness.models ?? []).find(
      (model) => model.id === session.selectedModelId
    );
    const modelLabel =
      selectedModel?.label ??
      (session.selectedModelId && session.selectedModelId !== "default"
        ? session.selectedModelId
        : picker.modelDefaultLabel);
    const selectedEffort = availableReasoningEfforts.find(
      (effort) => effort.id === session.selectedReasoningEffort
    );
    const selectedTier = speedTiers.find(
      (tier) => tier.id === session.selectedSpeedTier
    );
    const parts = [
      localChatCapabilities(visibleHarness.harness).nativeSettings &&
      !canEditModel
        ? "Agent defaults"
        : modelLabel,
    ];
    if (selectedEffort) parts.push(selectedEffort.label);
    if (selectedTier && selectedTier.id !== defaultSpeedTierId) {
      parts.push(selectedTier.label);
    }
    return {
      providerLabel:
        providerOptions.find(
          ({ provider }) => provider.id === selectedProviderId
        )?.provider.label ?? visibleHarness.label,
      text: parts.join(" · "),
      needsAttention:
        picker.selectedModelUnsupported ||
        picker.selectedReasoningEffortUnsupported ||
        picker.selectedSpeedTierUnsupported,
    };
  })();
  // A code attachment ("Send to main chat") may go without its own text: the
  // follow-up or another comment carries the question.
  const hasReadyComments =
    pendingComments.length > 0 &&
    pendingComments.every(
      (comment) => comment.body.trim().length > 0 || isAttachment(comment)
    ) &&
    (inputValue.trim().length > 0 ||
      pendingComments.some((comment) => comment.body.trim().length > 0));
  const canSubmitComments =
    hasReadyComments && (canSendMessage || shouldStartOrResume);
  const submit = () => {
    const followUp = inputValue.trim();
    if (!pendingComments.length) {
      if (canSendMessage) onSend();
      else onStartSession();
      return;
    }
    if (!hasReadyComments) return;

    const message = formatTextCommentsForReply(pendingComments, followUp);
    if (canSendMessage) onSend(message);
    else onStartSession(message);
  };

  const commentsAccessory = pendingComments.length ? (
    <PendingCommentChips
      pendingComments={pendingComments}
      destination="reply"
      testId="local-chat-pending-comments"
      onUpdateComment={onUpdateComment}
      onRemoveComment={onRemoveComment}
      onNavigateComment={onNavigateComment}
      onActiveCommentChange={onActiveCommentChange}
      openCommentRequest={openCommentRequest}
      transcriptOf={mainChatTranscriptOf}
      onLeaveUp={focusPaneTranscript}
      onLeaveDown={() => {
        inputRef.current?.focus();
      }}
    />
  ) : null;

  return (
    <div
      className="hc-foot"
      onKeyDown={(event) => {
        if (
          event.target !== inputRef.current ||
          event.key !== "ArrowUp" ||
          !event.metaKey ||
          !event.altKey ||
          event.shiftKey
        )
          return;
        // ⌘⌥↑ climbs the pane: comments, then the transcript.
        if (
          !focusPendingComments(event.currentTarget) &&
          !focusPaneTranscript(inputRef.current)
        )
          return;
        event.preventDefault();
      }}
    >
      <div className="hc-foot-body">
        {steeringStatus && (
          <div
            className="hc-composer-notice"
            data-tone={steeringPhase === "failed" ? "warn" : undefined}
            data-live={steeringPhase === "pending" ? "" : undefined}
            role="status"
          >
            <span className="hc-composer-notice-dot" aria-hidden="true" />
            <span className="hc-composer-notice-text">{steeringStatus}</span>
          </div>
        )}
        <ChatInput
          ref={inputRef}
          value={inputValue}
          onChange={setInputValue}
          onSubmit={submit}
          onSteer={
            onSteer && pendingComments.length === 0
              ? () => {
                  inputRef.current?.focus();
                  onSteer();
                }
              : undefined
          }
          disabled={!canUseComposer}
          canSubmit={
            canUseComposer &&
            !isSteering &&
            (pendingComments.length > 0
              ? canSubmitComments
              : inputValue.trim().length > 0 &&
                (canSendMessage || shouldStartOrResume))
          }
          placeholder={composerPlaceholder}
          buttonTitle={submitLabel}
          buttonAriaLabel={submitLabel}
          textareaTestId="local-chat-composer"
          inputAccessory={commentsAccessory}
          footerLeft={
            availablePermissionModes.length > 0 && (
              <div className="hc-chat-controls">
                <span className="hc-permission-picker">
                  <Dropdown
                    variant="quiet"
                    placement="up"
                    aria-label="Local chat permission mode"
                    data-testid="local-chat-permission-mode-picker"
                    value={session.permissionMode ?? "default"}
                    onChange={onPermissionModeChange}
                    options={availablePermissionModes.map((mode) => ({
                      value: mode.value,
                      label: mode.label,
                    }))}
                  />
                </span>
              </div>
            )
          }
          footerRight={
            <div className="hc-chat-controls right">
              <CatalogSaveWarning sessionId={session.id} announce />
              {picker?.selectedModelUnsupported && !picker.hasConversation && (
                <span role="alert" className="hc-composer-alert">
                  Choose an available model or reset to Default model to start
                  this chat.
                </span>
              )}
              {picker?.unavailableMessage && (
                <span
                  className="hc-provider-unavailable"
                  data-testid="local-chat-provider-unavailable"
                >
                  {picker.unavailableMessage}
                </span>
              )}
              {hasModelSettings ? (
                <div className="hc-model-settings" ref={modelSettingsRef}>
                  <button
                    ref={modelSettingsTriggerRef}
                    type="button"
                    className={`ctl ctl-quiet hc-model-chip${modelSummary?.needsAttention ? " attention" : ""}`}
                    aria-label={`Model settings: ${modelSummary ? `${modelSummary.providerLabel} · ${modelSummary.text}` : "provider"}`}
                    aria-haspopup="dialog"
                    aria-expanded={modelSettingsOpen}
                    data-testid="local-chat-model-settings"
                    title={
                      modelSummary
                        ? `${modelSummary.providerLabel} · ${modelSummary.text}`
                        : "Choose a provider"
                    }
                    onClick={() => setModelSettingsOpen((open) => !open)}
                  >
                    <span className="hc-model-chip-provider">
                      {modelSummary?.providerLabel ?? "Provider"}
                    </span>
                    {modelSummary && (
                      <span className="hc-model-chip-text">
                        {modelSummary.text}
                      </span>
                    )}
                    <span aria-hidden="true" className="ctl-caret" />
                  </button>
                  {modelSettingsOpen && (
                    <div
                      className="hc-model-pop"
                      role="dialog"
                      aria-label="Model settings"
                      data-testid="local-chat-model-settings-popover"
                    >
                      {harnessCatalog && (
                        <div className="hc-model-row hc-provider-picker">
                          <span>Provider</span>
                          <Select
                            aria-label="Local chat provider"
                            data-testid="local-chat-provider-picker"
                            value={selectedProviderId}
                            onChange={onHarnessChange}
                            disabled={isBusy || isActive || lockedHarness}
                            options={providerOptions.map(({ provider }) => ({
                              value: provider.id,
                              label: provider.label,
                            }))}
                          />
                        </div>
                      )}
                      {visibleHarness && picker && canEditModel && (
                        <>
                          <div className="hc-model-row hc-model-picker">
                            <span>Model</span>
                            <Select
                              aria-label={`${visibleHarness.label} model`}
                              data-testid="local-chat-model-picker"
                              value={
                                selectedProviderId === "openai" &&
                                session.selectedModelId === "default"
                                  ? ""
                                  : (session.selectedModelId ?? "")
                              }
                              onChange={onModelChange}
                              disabled={picker.modelPickerDisabled}
                              options={[
                                { value: "", label: picker.modelDefaultLabel },
                                ...(picker.selectedModelUnsupported
                                  ? [
                                      {
                                        value: session.selectedModelId ?? "",
                                        label: `Unsupported: ${session.selectedModelId}`,
                                      },
                                    ]
                                  : []),
                                ...(visibleHarness.models ?? [])
                                  .filter(
                                    (model) =>
                                      !(
                                        selectedProviderId === "openai" &&
                                        model.id === "default"
                                      )
                                  )
                                  .map((model) => ({
                                    value: model.id,
                                    label:
                                      model.label +
                                      (model.id ===
                                      visibleHarness.default_model_id
                                        ? " (default)"
                                        : ""),
                                  })),
                              ]}
                            />
                          </div>
                          {availableReasoningEfforts.length > 0 && (
                            <div className="hc-model-row hc-effort-picker">
                              <span>Effort</span>
                              <Select
                                aria-label={`${visibleHarness.label} reasoning effort`}
                                data-testid="local-chat-effort-picker"
                                value={session.selectedReasoningEffort ?? ""}
                                onChange={onReasoningEffortChange}
                                disabled={picker.effortPickerDisabled}
                                options={[
                                  {
                                    value: "",
                                    label: picker.effortDefaultLabel,
                                  },
                                  ...(picker.selectedReasoningEffortUnsupported
                                    ? [
                                        {
                                          value:
                                            session.selectedReasoningEffort ??
                                            "",
                                          label: `Unsupported: ${session.selectedReasoningEffort}`,
                                        },
                                      ]
                                    : []),
                                  ...availableReasoningEfforts.map(
                                    (effort) => ({
                                      value: effort.id,
                                      label:
                                        effort.label +
                                        (effort.id ===
                                          visibleHarness.default_reasoning_effort &&
                                        (!localChatCapabilities(
                                          visibleHarness.harness
                                        ).nativeSettings ||
                                          !session.selectedModelId ||
                                          session.selectedModelId ===
                                            visibleHarness.default_model_id)
                                          ? " (default)"
                                          : ""),
                                    })
                                  ),
                                ]}
                              />
                            </div>
                          )}
                          {(speedTiers.length > 1 ||
                            picker.selectedSpeedTierUnsupported) && (
                            <div
                              className="hc-model-row hc-speed-picker"
                              title={picker.speedPickerDisabledReason}
                            >
                              <span>Speed</span>
                              <Select
                                aria-label={`${visibleHarness.label} speed tier`}
                                data-testid="local-chat-speed-tier-picker"
                                value={
                                  session.selectedSpeedTier ??
                                  (picker.hasConversation
                                    ? ""
                                    : defaultSpeedTierId)
                                }
                                onChange={onSpeedTierChange}
                                disabled={picker.speedPickerDisabled}
                                options={[
                                  ...(picker.hasConversation
                                    ? [{ value: "", label: "Current tier" }]
                                    : []),
                                  ...(picker.selectedSpeedTierUnsupported
                                    ? [
                                        {
                                          value:
                                            session.selectedSpeedTier ?? "",
                                          label: `Unsupported: ${session.selectedSpeedTier}`,
                                        },
                                      ]
                                    : []),
                                  ...speedTiers.map((tier) => ({
                                    value: tier.id,
                                    label: tier.label,
                                  })),
                                ]}
                              />
                            </div>
                          )}
                        </>
                      )}
                    </div>
                  )}
                </div>
              ) : null}
              {usage && usage.max > 0 ? (
                <ContextRing
                  pct={ctxPct}
                  color={ctxColor}
                  usage={usage}
                  model={session.model}
                  threadTotalTokens={threadTotalTokens}
                />
              ) : null}
            </div>
          }
        />
      </div>
    </div>
  );
}
