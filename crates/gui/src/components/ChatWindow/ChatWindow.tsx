import { paneAttributes } from "../../panes/paneAttributes";
import { phaseOf } from "../../chat/sessionPhase";
import { hasOlder, replayBusy } from "../../chat/replay";
import { useUIStore } from "../../stores/uiStore";
import { moveChatCommand } from "./moveChat";
import {
  useChatAttention,
  useMarkChatTurnViewed,
} from "../../hooks/useChatAttention";
import { useGateFields } from "../../hooks/useGateFields";
import { FileReferenceNavigationContext } from "../shared/FileReferenceNavigationContext";
import { EvidenceNavigationContext } from "../shared/EvidenceNavigationContext";
import { SourceEvidence } from "./workspace/SourceEvidence";
import { ThreadFindContext } from "../thread/find";
import { usePaneFind } from "./usePaneFind";
import {
  resizeFromRegionKey,
  useSidebarResize,
} from "./workspace/useSidebarResize";
import "./workspaceTabs.css";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { useChatDiscussions } from "./selectionDiscussionState";
import {
  GithubWritesContext,
  useGithubWritesValue,
  useThreadWritesStore,
} from "./workspace/githubReview/threadWritesContext";
import { ChatSideColumn, SIDE_COLUMN_BESIDE_MIN_WIDTH } from "./ChatSideColumn";
import { SideDiscussions } from "./SideDiscussions";
import { useChatSideColumn } from "./useChatSideColumn";
import type { SideColumnControls } from "./ChatPaneList";
import {
  Profiler,
  type CSSProperties,
  useEffect,
  useMemo,
  useRef,
} from "react";
import { useChatSession } from "../../hooks/useChatSession";
import { useCheckoutRecovery } from "../../hooks/localChatCheckout";
import { useChatStore } from "../../stores/chatStore";
import { useChatAssociation } from "../../hooks/useChatAssociation";
import { useCachedTaskKey } from "../../hooks/useCachedTaskKey";
import { WorktreeChanges } from "./WorktreeChanges";
import { useWorktreePr } from "../../hooks/useWorktreePr";
import { chatBranchOf, savedPrOf } from "../../query/prLinks";
import { linkedPullRequest } from "../../query/githubPrView";
import { UnsavedChangesDialog } from "./workspace/UnsavedChangesDialog";
import { ChatHeader } from "./ChatHeader";
import { ChatMessages } from "./ChatMessages";
import { ChatComposer } from "./ChatComposer";
import { useChatWindowPalette } from "./chatPaletteCommands";
import { ChatQueue } from "./ChatQueue";
import { BackgroundActivityPanel } from "./BackgroundActivityPanel";
import {
  activeBackgroundWorkCount,
  backgroundWorkRows,
} from "../../chat/backgroundWork";
import { GateChatContext } from "./GateChatContext";
import { GateChatStatusBar } from "./GateChatStatusBar";
import { modelLabel, providerLabel } from "./chatHelpers";
import { GateDraftProgress } from "./GateDraftProgress";
import { GateSteering } from "./GateSteering";
import { useHumanInputDraft } from "../../hooks/useHumanInputDraft";
import {
  localChatSessionProjectDisplayName,
  localChatWorktreeSlug,
} from "../../utils/localChatSessionGroups";
import { MainChatCommentsContext } from "./mainChatComments";
import { DiffReviewContext } from "../thread/toolChange/DiffReviewContext";
import { useChatWindowComments } from "./useChatWindowComments";
import {
  useChatWindowNavigation,
  useRestoreComposerFocus,
} from "./useChatWindowNavigation";

interface ChatWindowProps {
  /** Registers this chat's side column for ⌘⇧B and ⌘⇧[ ]. */
  registerSideColumn?: (controls: SideColumnControls | null) => void;
  /** Registers this pane's find opener for ⌘F. */
  registerFind?: (openFind: (() => boolean) | null) => void;
  renderObserver?: (part: "transcript" | "composer") => void;
  sessionId: string;
  /** Closes the whole chat panel (the header's ✕). Provided by the manager. */
  onClosePanel?: () => void;
  /** Starts a fresh local chat for the current project. */
  onStartFresh?: () => void;
  /** Whether this pane is visible in front (not behind a maximized pane). */
  isForegroundPane?: boolean;
  /** A pending composer focus request this pane should take. */
  composerFocusRevision?: number | null;
  /** Label resolved from this session's captured project association. */
  projectLabel?: string;
}

/**
 * ChatWindow renders a single chat session: the header band (title + status),
 * the message thread, and the composer footer with its context-utilization bar.
 */
export function ChatWindow({
  registerSideColumn,
  registerFind,
  sessionId,
  onClosePanel,
  onStartFresh,
  isForegroundPane = true,
  composerFocusRevision = null,
  projectLabel,
  renderObserver,
}: ChatWindowProps) {
  const panelResize = useSidebarResize({
    // Wide windows give the side column ~45% so a diff is not clipped.
    initial: Math.max(560, Math.round(window.innerWidth * 0.45)),
    side: "right",
    label: "Resize side column",
  });
  const sideRef = useRef<HTMLElement>(null);
  const conversationRef = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const modelSettingsHandle = useRef<(() => void) | null>(null);

  const childControlAvailable = useChatStore((state) => {
    const ownerId = state.sessions[sessionId]?.providerChild?.ownerSessionId;
    const owner = ownerId ? state.sessions[ownerId] : null;
    if (!owner) return false;
    const phase = phaseOf(owner);
    return !!phase.backend && !["closing", "closed", "error"].includes(phase.kind);
  });
  const chat = useChatSession(sessionId);
  const checkoutError = useCheckoutRecovery(sessionId, chat.session, () => {
    void chat.closeLocalChatSession({ markClosed: false });
  });
  const attention = useChatAttention(sessionId);
  useMarkChatTurnViewed(sessionId, isForegroundPane);
  const association = useChatAssociation(sessionId);
  const linkedTaskKey = useCachedTaskKey(association.record.ticketId);
  const loadOlderReplayMessages = useChatStore(
    (state) => state.loadOlderReplayMessages
  );

  const ownWorktreePath = association.record?.worktreePath;
  const evidenceCheckout = ownWorktreePath ?? chat.session?.projectPath ?? undefined;
  const scopeId = `${sessionId}:${ownWorktreePath ?? ""}`;
  const comments = useChatWindowComments(sessionId, scopeId);
  const discussionKey = JSON.stringify([
    chat.session?.projectPath,
    sessionId,
    ownWorktreePath,
  ]);
  const discussions = useChatDiscussions(discussionKey);
  const nav = useChatWindowNavigation({
    sessionId,
    ownWorktreePath,
    evidenceCheckout,
    pendingComments: comments.pendingComments,
    discussionsController: discussions.controller,
    focusComment: comments.focusComment,
  });

  useRestoreComposerFocus(sessionId, composerFocusRevision, comments.inputRef);

  // A draftable gate's draft, read again whenever realtime updates report
  // that it changed; null for every other chat.
  const gate = chat.session?.gate ?? null;
  const gateFields = useGateFields(gate?.output_schema);
  const gateStatus = chat.session?.gateStatus ?? null;
  const waitingExecutionId =
    gate && (gateStatus?.phase === "drafting" || gateStatus?.phase === "rejected")
      ? gateStatus.waitingExecutionId
      : null;
  const { draft: gateDraft } = useHumanInputDraft(
    waitingExecutionId,
    gateStatus?.draftUpdatedAt
  );

  // PR sync follows the associated worktree's checkout.
  const prTarget = chat.session ? chatBranchOf(chat.session) : null;
  const prWorktree = prTarget?.worktreePath ?? null;
  const prBranch = prTarget?.branch ?? null;
  const worktreePr = useWorktreePr(prWorktree, prBranch);
  const linkedPr =
    prWorktree && prBranch
      ? linkedPullRequest(worktreePr.association)
      : chat.session
        ? savedPrOf(chat.session)
        : null;
  const storyTicketId =
    (association.record.entityLevel ?? "ticket") === "ticket"
      ? association.record.ticketId
      : null;
  const projectPath = chat.session?.projectPath ?? null;
  const storyTicket = useMemo(
    () => ({
      ticketId: storyTicketId ?? null,
      projectPath,
      title: storyTicketId ? association.record.ticketTitle : null,
    }),
    [storyTicketId, projectPath, association.record.ticketTitle]
  );
  const threadWrites = useThreadWritesStore(discussionKey);
  const githubWrites = useGithubWritesValue(
    threadWrites,
    prWorktree,
    prBranch,
    linkedPr,
    worktreePr.reviewThreads.data
  );
  const linkedPrChecks =
    linkedPr && worktreePr.entry.snapshot ? worktreePr.counts : null;
  const linkedPrOpenThreads =
    prWorktree && prBranch && linkedPr && worktreePr.reviewThreads.data
      ? worktreePr.openThreads
      : null;
  const saveChangesView = useUIStore((state) => state.saveChanges);

  const backgroundWork = chat.session?.backgroundWork;
  const backgroundRunning = activeBackgroundWorkCount(backgroundWork);
  const sectionCounts = useMemo(
    () => ({
      changes: comments.changedFiles,
      discussions: discussions.count,
      background: backgroundRunning,
    }),
    [comments.changedFiles, discussions.count, backgroundRunning]
  );
  const side = useChatSideColumn({
    sessionId,
    view: nav.sideColumn,
    counts: sectionCounts,
    register: registerSideColumn,
    panel: sideRef,
    worktreePath: nav.worktreePath,
    isMainCheckout:
      !!nav.worktreePath && nav.worktreePath === chat.session?.projectPath,
    active: isForegroundPane,
    evidenceShown: !!nav.shownEvidence,
    onDirty: nav.setLeaving,
    // A working-tree reference stays for the next time Changes opens.
    onClose: () => {
      nav.setSourceRequest((current) =>
        current?.kind === "working" ? current : null
      );
    },
    onSelect: (section) => {
      nav.setEvidence(null);
      if (section !== "changes") nav.setSourceRequest(null);
    },
  });
  const { shownSection, panelSection } = side;

  const find = usePaneFind(conversationRef);
  const chatProjectLabel =
    projectLabel ?? localChatSessionProjectDisplayName(chat.session?.projectPath);
  const moveChat = moveChatCommand(
    chat.session,
    () => chat.closeLocalChatSession({ markClosed: false }),
    chatProjectLabel
  );

  useChatWindowPalette(rootRef, chat, association.record, modelSettingsHandle, moveChat);
  useEffect(() => {
    if (!registerFind) return;
    registerFind(find.openFind);
    return () => { registerFind(null); };
  }, [registerFind, find.openFind]);

  if (!chat.session) return null;

  const replay = chat.session.providerReplay;
  const loaded = replay?.kind === "loaded" ? replay : undefined;
  const history = loaded?.history;
  const messages = history?.messages ?? chat.messages;
  const isEmpty = messages.length === 0;
  const worktreeSlug = localChatWorktreeSlug(ownWorktreePath, chat.session.projectPath);
  const hasBackgroundWork = backgroundWorkRows(backgroundWork).length > 0;
  const sidePlacement =
    panelSection || panelResize.available >= SIDE_COLUMN_BESIDE_MIN_WIDTH
      ? "beside"
      : "view";
  const panelProps = {
    ...paneAttributes("chat-side", sessionId),
    className: "changes-side-panel",
    "data-resize": panelResize.motion ?? undefined,
    style: sidePlacement === "beside" ? { flexBasis: panelResize.width } : undefined,
  };

  const content = (
    <div
      ref={rootRef}
      className="chat-association-panel flex h-full min-h-0 flex-col"
      data-testid="local-chat-window"
      data-project-path={chat.session.projectPath ?? ""}
      // ⌥←/⌥→ and ⌥= resize the side column while it has focus.
      onKeyDownCapture={(event) => {
        resizeFromRegionKey(event, sideRef.current, panelResize);
      }}
    >
      <ChatHeader
        onMoveChat={moveChat ? () => void moveChat.run() : undefined}
        label={chat.session.title?.trim() || chat.session.label}
        attention={attention}
        isClosing={chat.lifecycle === "closing"}
        canStopGeneration={chat.canStopGeneration}
        isGenerating={chat.isGenerating}
        onClosePanel={onClosePanel}
        onStartFresh={onStartFresh}
        sideSection={shownSection}
        onToggleSection={side.toggle}
        changesAvailable={!!nav.worktreePath}
        backgroundAvailable={hasBackgroundWork}
        backgroundRunning={backgroundRunning}
        onClearMessages={() => void chat.handleClearMessages()}
        onStopGeneration={() => void chat.handleStopGeneration()}
        onTitleSave={chat.handleTitleSave}
        onTitleRegenerate={
          chat.canRegenerateTitle
            ? () => void chat.handleRegenerateTitle()
            : undefined
        }
        isTitleRegenerating={chat.isTitleRegenerating}
        titleError={chat.titleError}
        projectLabel={chatProjectLabel}
        entity={
          association.record.ticketId
            ? {
                id: association.record.ticketId,
                key: linkedTaskKey,
                level: association.record.entityLevel ?? "ticket",
              }
            : null
        }
        worktree={
          ownWorktreePath && worktreeSlug
            ? { slug: worktreeSlug, path: ownWorktreePath }
            : null
        }
        linkedPr={linkedPr}
        linkedPrChecks={linkedPrChecks}
        linkedPrOpenThreads={linkedPrOpenThreads}
        onOpenPrInChanges={
          nav.worktreePath
            ? () => {
                if (shownSection !== "changes") side.select("changes");
                if (nav.worktreePath && nav.worktreePath === prWorktree) {
                  saveChangesView(sessionId, nav.worktreePath, { reviewOpen: true });
                }
              }
            : undefined
        }
      />
      <div
        ref={panelResize.containerRef}
        className="chat-with-changes min-h-0 flex-1"
        data-changes-open={shownSection !== null || nav.shownEvidence != null}
        data-side-placement={sidePlacement}
      >
        {panelSection && (
          <aside
            ref={shownSection ? sideRef : undefined}
            aria-label="Side column"
            {...panelProps}
            {...side.panelMotion}
            style={
              {
                flexBasis: panelResize.width,
                "--panel-width": panelResize.width,
              } as CSSProperties
            }
          >
            <ChatSideColumn
              section={panelSection}
              counts={{
                changes: comments.changedFiles,
                background: backgroundRunning,
              }}
              available={side.available}
              onSection={side.select}
            >
              {panelSection === "changes" && nav.worktreePath ? (
                <WorktreeChanges
                  key={`${sessionId}:${nav.worktreePath}`}
                  worktreePath={nav.worktreePath}
                  prBranch={nav.worktreePath === prWorktree ? prBranch : null}
                  storyTicket={storyTicket}
                  associatedTaskId={association.record.ticketId ?? null}
                  sessionId={sessionId}
                  onChangesLoaded={
                    nav.worktreePath === evidenceCheckout
                      ? comments.handleWorktreeLoaded
                      : undefined
                  }
                  onExit={() => comments.inputRef.current?.focus()}
                  sourceJump={
                    nav.source?.kind === "working" &&
                    nav.source.worktreePath === nav.worktreePath
                      ? nav.source.target
                      : null
                  }
                  turnDocument={
                    nav.source?.kind === "turn"
                      ? {
                          ...nav.source,
                          target: { ...nav.source.target, root: nav.turnRoot },
                        }
                      : null
                  }
                  onTurnDismiss={nav.onTurnDismiss}
                  onTurnVersionChange={nav.onTurnVersionChange}
                />
              ) : panelSection === "discussions" ? (
                <SideDiscussions />
              ) : panelSection === "background" ? (
                <BackgroundActivityPanel work={backgroundWork} />
              ) : null}
            </ChatSideColumn>
          </aside>
        )}
        {nav.shownEvidence && (
          <aside
            aria-label={
              nav.shownEvidence.fileReference
                ? "File reference panel"
                : "Evidence panel"
            }
            ref={sideRef}
            {...panelProps}
          >
            <SourceEvidence
              checkout={nav.shownEvidence.checkout}
              target={nav.shownEvidence.target}
              onClose={() => { nav.setEvidence(null); }}
            />
          </aside>
        )}
        {(panelSection || nav.shownEvidence) && sidePlacement === "beside" && (
          <div {...panelResize.handleProps} className="changes-resize-handle" />
        )}
        {nav.worktreePath && (
          <UnsavedChangesDialog
            paths={nav.leaving}
            busy={nav.leaveBusy}
            onCancel={() => { nav.setLeaving(null); }}
            onDiscard={nav.discardLeaving}
            onSave={nav.saveLeaving}
          />
        )}
        <div
          ref={conversationRef}
          className="main-conversation flex min-h-0 min-w-0 flex-col"
          data-testid="main-conversation"
        >
          {find.bar}
          {gate && (
            <GateChatStatusBar stepName={gate.step_name} status={gateStatus}>
              <GateChatContext
                association={association}
                projectPath={projectPath}
                providerLabel={providerLabel(chat)}
                modelLabel={modelLabel(chat.session, chat.visibleHarness)}
              />
            </GateChatStatusBar>
          )}
          {gate && gateStatus && gateDraft && gateFields.length > 0 && (
            <GateDraftProgress
              fields={gateFields}
              draft={gateDraft}
              attempt={gateStatus.attempt}
            />
          )}
          {checkoutError && (
            <div className="hc-checkout-error" role="alert" data-testid="local-chat-checkout-error">
              {checkoutError}
            </div>
          )}
          {comments.preparedChain.error && (
            <div role="alert">
              Diff comments could not be prepared: {comments.preparedChain.error}{" "}
              <button type="button" onClick={comments.preparedChain.retry}>
                Retry
              </button>
            </div>
          )}
          <ThreadFindContext.Provider value={find.findQuery}>
            <Profiler
              id={`${sessionId}-transcript`}
              onRender={() => renderObserver?.("transcript")}
            >
              <ChatMessages
                sessionId={sessionId}
                isVisible={true}
                projectPath={chat.session.projectPath}
                messages={messages}
                assistantLabel={chat.assistantLabel}
                gate={chat.session.gate}
                isEmpty={isEmpty}
                isActive={chat.isActive || childControlAvailable}
                isWaiting={!history && chat.isWaiting}
                activityLabel={chat.activityLabel}
                compactionSummary={history ? null : chat.compactionSummary}
                streamingAssistant={history ? null : chat.streamingAssistant}
                isLoadingInitialHistory={
                  chat.session.providerReplay?.kind === "loading_initial"
                }
                hasOlderMessages={hasOlder(chat.session.providerReplay)}
                isLoadingOlderMessages={Boolean(loaded && replayBusy(loaded))}
                newer={Boolean(history)}
                direction={loaded?.moving ?? loaded?.retry ?? "older"}
                replayError={chat.session.providerReplay?.error ?? null}
                onLoadOlderMessages={() => loadOlderReplayMessages(sessionId)}
                onAddComment={comments.handleAddComment}
                textComments={comments.textComments}
                activeCommentId={comments.activeCommentId}
                commentNumbers={comments.commentNumbers}
                onOpenComment={comments.handleOpenComment}
                footer={
                  gate &&
                  gateStatus &&
                  gateDraft && (
                    <GateSteering
                      sessionId={sessionId}
                      gate={gate}
                      status={gateStatus}
                      draft={gateDraft}
                    />
                  )
                }
              />
            </Profiler>
          </ThreadFindContext.Provider>
          <Profiler
            id={`${sessionId}-composer`}
            onRender={() => renderObserver?.("composer")}
          >
            <ChatQueue session={chat.session} busy={chat.isBusy} />
            <ChatComposer
              {...chat}
              session={chat.session}
              inputRef={comments.inputRef}
              modelSettingsHandle={modelSettingsHandle}
              pendingComments={comments.pendingComments}
              onUpdateComment={comments.handleUpdateComment}
              onRemoveComment={comments.handleRemoveComment}
              onNavigateComment={nav.handleNavigateComment}
              onActiveCommentChange={comments.handleActiveCommentChange}
              openCommentRequest={comments.openCommentRequest}
              onSend={(text) => comments.submit(chat.handleSend, text)}
              onSteer={chat.canSteer ? chat.handleSteer : undefined}
              onStartSession={(text) => comments.submit(chat.handleStartSession, text)}
              onHarnessChange={chat.handleHarnessChange}
              onModelChange={chat.handleModelChange}
              onReasoningEffortChange={chat.handleReasoningEffortChange}
              onSpeedTierChange={chat.handleSpeedTierChange}
              onPermissionModeChange={chat.handlePermissionModeChange}
            />
          </Profiler>
        </div>
      </div>
    </div>
  );

  return (
    <EvidenceNavigationContext.Provider
      value={evidenceCheckout ? nav.openSource : undefined}
    >
      <DiffReviewContext.Provider value={comments.diffReview}>
        <MainChatCommentsContext.Provider value={comments.mainChatComments}>
          <GithubWritesContext.Provider value={githubWrites}>
            <SelectionDiscussionProvider
              key={discussionKey}
              controller={discussions.controller}
              worktreePath={ownWorktreePath ?? nav.worktreePath ?? ""}
              parentChatId={sessionId}
              projectPath={chat.session.projectPath}
              harness={chat.session.harness}
              providerId={chat.session.providerId ?? undefined}
              modelId={chat.session.selectedModelId}
              reasoningEffort={chat.session.selectedReasoningEffort}
              speedTier={chat.session.selectedSpeedTier}
              personality={chat.session.selectedPersonality}
              snapshot={comments.worktreeSnapshot}
              onOpen={() => { side.select("changes"); }}
              onAttach={comments.attachSelection}
              onAttachComment={comments.stageSelection}
              onAttachGithub={comments.attachGithubThread}
              githubThreads={worktreePr.reviewThreads.data?.threads}
            >
              <FileReferenceNavigationContext.Provider value={nav.openFileReference}>
                {content}
              </FileReferenceNavigationContext.Provider>
            </SelectionDiscussionProvider>
          </GithubWritesContext.Provider>
        </MainChatCommentsContext.Provider>
      </DiffReviewContext.Provider>
    </EvidenceNavigationContext.Provider>
  );
}
