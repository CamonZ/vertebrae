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
import { formatTextCommentsForReply, type PendingComment } from "./assistantTextComments";
import { paneAttributes } from "../../panes/paneAttributes";
import { PendingCommentChips } from "./PendingCommentChips";
import { isAttachment, mainChatTranscriptOf } from "./pendingComments";
import {
  LOCAL_CHAT_HARNESS_UNAVAILABLE_MESSAGE,
  LOCAL_CHAT_UNAVAILABLE_MESSAGE,
  localChatCapabilities,
  providerLabel,
} from "./chatHelpers";
import { Dropdown } from "../molecules/Dropdown";
import { Select } from "../atoms/Select";
import { isClearCommand } from "../../utils/chatCommands";
import { permissionModeOptions } from "./permissionModeOptions";
import { useDraftDictation } from "../../dictation/useDraftDictation";
import { messageDraft } from "../../dictation/drafts";
import { DictationButton, DictationNotice } from "./DictationControls";
import { LiveDictationStage } from "./DictationStage";

const unsupportedOpt = (unsupported: boolean, value: string | null | undefined) =>
  unsupported ? [{ value: value ?? "", label: `Unsupported: ${String(value)}` }] : [];

function harnessPickerState(
  {
    visibleHarness,
    session,
    isActive,
    lockedHarness,
    hasResume,
    hasAvailableHarness,
    supportedModelIds,
    supportedReasoningEffortIds,
    supportedSpeedTierIds,
  }: ChatComposerProps,
  reasoningEfforts: LocalChatHarnessInfo["reasoning_efforts"]
) {
  if (!visibleHarness) return null;
  const hasConversation = isActive || lockedHarness || hasResume || !!session.providerResumeId;
  const available = visibleHarness.available;
  return {
    hasConversation,
    selectedModelUnsupported: !!session.selectedModelId && !supportedModelIds.has(session.selectedModelId),
    selectedReasoningEffortUnsupported:
      !!session.selectedReasoningEffort && !supportedReasoningEffortIds.has(session.selectedReasoningEffort),
    selectedSpeedTierUnsupported:
      !!session.selectedSpeedTier && !supportedSpeedTierIds.has(session.selectedSpeedTier),
    modelPickerDisabled: !available || (visibleHarness.models ?? []).length === 0,
    modelDefaultLabel: hasConversation
      ? "Current model"
      : visibleHarness.default_model_id
        ? "Default model"
        : "CLI default",
    effortPickerDisabled: !available || reasoningEfforts.length === 0,
    effortDefaultLabel: hasConversation
      ? "Current effort"
      : visibleHarness.default_reasoning_effort
        ? "Default effort"
        : "Provider default",
    speedPickerDisabled: !available || supportedSpeedTierIds.size === 0,
    speedPickerDisabledReason: !available ? LOCAL_CHAT_HARNESS_UNAVAILABLE_MESSAGE : undefined,
    unavailableMessage: !available
      ? lockedHarness
        ? LOCAL_CHAT_HARNESS_UNAVAILABLE_MESSAGE
        : !hasAvailableHarness
          ? LOCAL_CHAT_UNAVAILABLE_MESSAGE
          : null
      : null,
  };
}

interface ChatComposerProps {
  session: ChatSession;
  inputValue: string;
  setInputValue: (value: string) => void;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  harnessCatalog: LocalChatHarnessCatalog | null;
  visibleHarness: LocalChatHarnessInfo | null;
  providerOptions: Array<{ provider: LocalChatProviderInfo; info: LocalChatHarnessInfo }>;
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
  onNavigateComment?: (id: string) => void;
  onActiveCommentChange?: (id: string | null) => void;
  openCommentRequest?: { id: string; nonce: number } | null;
  onSend: (message?: string) => boolean | void;
  onSteer?: () => void;
  isSteering?: boolean;
  steeringStatus?: string;
  steeringPhase?: "pending" | "confirmed" | "failed";
  onStartSession: (initialPrompt?: string) => boolean | void;
  onHarnessChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onModelChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onReasoningEffortChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onSpeedTierChange: (event: React.ChangeEvent<HTMLSelectElement>) => void;
  onPermissionModeChange: (value: string) => void;
  modelSettingsHandle?: RefObject<(() => void) | null>;
}

export function ChatComposer(props: ChatComposerProps) {
  const {
    session,
    inputValue,
    setInputValue,
    inputRef,
    harnessCatalog,
    visibleHarness,
    providerOptions,
    selectedProviderId,
    reasoningEfforts,
    speedTiers,
    isBusy,
    isActive,
    lockedHarness,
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
  } = props;

  const dictation = useDraftDictation(messageDraft(session.id), inputRef);
  const [modelSettingsOpen, setModelSettingsOpen] = useState(false);
  const modelSettingsRef = useRef<HTMLDivElement | null>(null);
  const modelSettingsTriggerRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (!modelSettingsOpen) return;
    modelSettingsRef.current
      ?.querySelector<HTMLElement>(".hc-model-pop :is(button, select, input):not(:disabled)")
      ?.focus();
    const dismiss = (event: PointerEvent | MouseEvent) => {
      if (!modelSettingsRef.current?.contains(event.target as Node)) setModelSettingsOpen(false);
    };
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

  const availableReasoningEfforts = reasoningEfforts ?? visibleHarness?.reasoning_efforts ?? [];
  const availablePermissionModes = permissionModeOptions(session.harness, visibleHarness?.permission_modes);
  const picker = harnessPickerState(props, availableReasoningEfforts);
  const hasModelSettings = Boolean((visibleHarness && picker) || harnessCatalog);

  useEffect(() => {
    if (!modelSettingsHandle) return;
    modelSettingsHandle.current = hasModelSettings ? () => { setModelSettingsOpen(true); } : null;
    return () => { modelSettingsHandle.current = null; };
  }, [hasModelSettings, modelSettingsHandle]);

  const nativeSettings = visibleHarness ? localChatCapabilities(visibleHarness.harness).nativeSettings : false;
  const canEditModel =
    !!visibleHarness && (!nativeSettings || !!visibleHarness.models?.length || !!visibleHarness.default_model_id);
  const defaultSpeedTierId = speedTiers.find((t) => t.is_default)?.id ?? speedTiers[0]?.id ?? "";

  const modelSummary = (() => {
    if (!visibleHarness || !picker) return null;
    const modelLabel =
      (visibleHarness.models ?? []).find((m) => m.id === session.selectedModelId)?.label ??
      (session.selectedModelId && session.selectedModelId !== "default"
        ? session.selectedModelId
        : picker.modelDefaultLabel);
    const selectedEffort = availableReasoningEfforts.find((e) => e.id === session.selectedReasoningEffort);
    const selectedTier = speedTiers.find((t) => t.id === session.selectedSpeedTier);
    const parts = [nativeSettings && !canEditModel ? "Agent defaults" : modelLabel];
    if (selectedEffort) parts.push(selectedEffort.label);
    if (selectedTier && selectedTier.id !== defaultSpeedTierId) parts.push(selectedTier.label);
    return {
      providerLabel: providerLabel({ providerOptions, selectedProviderId, visibleHarness }),
      text: parts.join(" · "),
      needsAttention:
        picker.selectedModelUnsupported ||
        picker.selectedReasoningEffortUnsupported ||
        picker.selectedSpeedTierUnsupported,
    };
  })();

  const hasReadyComments =
    pendingComments.length > 0 &&
    pendingComments.every((c) => c.body.trim().length > 0 || isAttachment(c)) &&
    (inputValue.trim().length > 0 || pendingComments.some((c) => c.body.trim().length > 0));
  // The command is never quoted into a message; the comments stay with this chat.
  const clears = isClearCommand(inputValue);
  const submit = () => {
    if (!pendingComments.length || clears) {
      if (canSendMessage) onSend();
      else onStartSession();
      return;
    }
    if (!hasReadyComments) return;
    const message = formatTextCommentsForReply(pendingComments, inputValue.trim());
    if (canSendMessage) onSend(message);
    else onStartSession(message);
  };

  return (
    <div
      className="hc-foot"
      {...paneAttributes("chat-composer", session.id)}
      onKeyDown={dictation.holdToDictate}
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
        <DictationNotice dictation={dictation} />
        <ChatInput
          ref={inputRef}
          value={inputValue}
          onChange={(value, caret) => {
            dictation.edited(value, caret);
            setInputValue(value);
          }}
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
            (canSendMessage || shouldStartOrResume) &&
            (pendingComments.length > 0 && !clears ? hasReadyComments : inputValue.trim().length > 0)
          }
          placeholder={composerPlaceholder}
          buttonTitle={submitLabel}
          buttonAriaLabel={submitLabel}
          textareaTestId="local-chat-composer"
          inputAccessory={
            pendingComments.length ? (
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
                onEmptied={() => { inputRef.current?.focus(); }}
              />
            ) : null
          }
          stage={dictation.phase && <LiveDictationStage dictation={dictation} draftEmpty={inputValue === ""} />}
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
                    options={availablePermissionModes.map(({ value, label }) => ({ value, label }))}
                  />
                </span>
              </div>
            )
          }
          footerRight={
            <>
              <div className="hc-chat-controls right">
                <CatalogSaveWarning sessionId={session.id} announce />
                {picker?.selectedModelUnsupported && !picker.hasConversation && (
                  <span role="alert" className="hc-composer-alert">
                    Choose an available model or reset to Default model to start this chat.
                  </span>
                )}
                {picker?.unavailableMessage && (
                  <span className="hc-provider-unavailable" data-testid="local-chat-provider-unavailable">
                    {picker.unavailableMessage}
                  </span>
                )}
                {hasModelSettings && (
                  <div className="hc-model-settings" ref={modelSettingsRef}>
                    <button
                      ref={modelSettingsTriggerRef}
                      type="button"
                      className={`ctl ctl-quiet hc-model-chip${modelSummary?.needsAttention ? " attention" : ""}`}
                      aria-label={`Model settings: ${modelSummary ? `${modelSummary.providerLabel} · ${modelSummary.text}` : "provider"}`}
                      aria-haspopup="dialog"
                      aria-expanded={modelSettingsOpen}
                      data-testid="local-chat-model-settings"
                      title={modelSummary ? `${modelSummary.providerLabel} · ${modelSummary.text}` : "Choose a provider"}
                      onClick={() => { setModelSettingsOpen((open) => !open); }}
                    >
                      <span className="hc-model-chip-provider">{modelSummary?.providerLabel ?? "Provider"}</span>
                      {modelSummary && <span className="hc-model-chip-text">{modelSummary.text}</span>}
                      <span aria-hidden="true" className="ctl-caret" />
                    </button>
                    {modelSettingsOpen && (
                      <div className="hc-model-pop" role="dialog" aria-label="Model settings" data-testid="local-chat-model-settings-popover">
                        {harnessCatalog && (
                          <div className="hc-model-row hc-provider-picker">
                            <span>Provider</span>
                            <Select
                              aria-label="Local chat provider"
                              data-testid="local-chat-provider-picker"
                              value={selectedProviderId}
                              onChange={onHarnessChange}
                              disabled={isBusy || isActive || lockedHarness}
                              options={providerOptions.map(({ provider }) => ({ value: provider.id, label: provider.label }))}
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
                                  selectedProviderId === "openai" && session.selectedModelId === "default"
                                    ? ""
                                    : (session.selectedModelId ?? "")
                                }
                                onChange={onModelChange}
                                disabled={picker.modelPickerDisabled}
                                options={[
                                  { value: "", label: picker.modelDefaultLabel },
                                  ...unsupportedOpt(picker.selectedModelUnsupported, session.selectedModelId),
                                  ...(visibleHarness.models ?? [])
                                    .filter((m) => !(selectedProviderId === "openai" && m.id === "default"))
                                    .map((m) => ({
                                      value: m.id,
                                      label: m.label + (m.id === visibleHarness.default_model_id ? " (default)" : ""),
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
                                    { value: "", label: picker.effortDefaultLabel },
                                    ...unsupportedOpt(picker.selectedReasoningEffortUnsupported, session.selectedReasoningEffort),
                                    ...availableReasoningEfforts.map((effort) => ({
                                      value: effort.id,
                                      label:
                                        effort.label +
                                        (effort.id === visibleHarness.default_reasoning_effort &&
                                        (!nativeSettings || !session.selectedModelId || session.selectedModelId === visibleHarness.default_model_id)
                                          ? " (default)"
                                          : ""),
                                    })),
                                  ]}
                                />
                              </div>
                            )}
                            {(speedTiers.length > 1 || picker.selectedSpeedTierUnsupported) && (
                              <div className="hc-model-row hc-speed-picker" title={picker.speedPickerDisabledReason}>
                                <span>Speed</span>
                                <Select
                                  aria-label={`${visibleHarness.label} speed tier`}
                                  data-testid="local-chat-speed-tier-picker"
                                  value={session.selectedSpeedTier ?? (picker.hasConversation ? "" : defaultSpeedTierId)}
                                  onChange={onSpeedTierChange}
                                  disabled={picker.speedPickerDisabled}
                                  options={[
                                    ...(picker.hasConversation ? [{ value: "", label: "Current tier" }] : []),
                                    ...unsupportedOpt(picker.selectedSpeedTierUnsupported, session.selectedSpeedTier),
                                    ...speedTiers.map((t) => ({ value: t.id, label: t.label })),
                                  ]}
                                />
                              </div>
                            )}
                          </>
                        )}
                      </div>
                    )}
                  </div>
                )}
                {usage && usage.max > 0 && (
                  <ContextRing
                    pct={ctxPct}
                    color={ctxColor}
                    usage={usage}
                    model={session.model}
                    threadTotalTokens={threadTotalTokens}
                  />
                )}
              </div>
              <DictationButton dictation={dictation} />
            </>
          }
        />
      </div>
    </div>
  );
}
