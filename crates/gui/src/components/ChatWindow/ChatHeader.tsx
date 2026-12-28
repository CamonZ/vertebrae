import {
  PANE_SHORTCUT,
  CHAT_HISTORY_SHORTCUT,
  SIDE_COLUMN_SHORTCUTS,
  WORKSPACE_SHORTCUTS,
  shortcutText,
} from "./chatShortcuts";
import { SIDE_SECTION_LABEL, SIDE_SECTIONS, type SideSection } from "../../stores/panels";
import { useDiscussionSummary } from "./selectionDiscussionState";
import { useCallback, useContext, useEffect, useRef, useState } from "react";
import { WorkspaceChromeContext } from "./WorkspaceChromeContext";
import { StopIcon } from "../panels";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { FALLBACK_CHAT_PROJECT_LABEL } from "../../utils/localChatSessionGroups";
import { CHAT_ATTENTION, type ChatAttention } from "../../utils/chatAttention";
import { ChatAttentionDot } from "./ChatAttentionDot";
import type { Level } from "../../bindings";
import type { LinkedPr } from "../../query/prLinks";
import { IdChip } from "../shared/HearthPrimitives";
import { ChatHeaderPrChip } from "./GithubPr";
import type { ChatReview } from "./useChatReview";
import type { PrCheckCounts } from "./workspace/prChecksView";

interface ChatHeaderProps {
  label: string;
  attention: ChatAttention;
  isClosing: boolean;
  canStopGeneration: boolean;
  isGenerating?: boolean;
  onClosePanel?: () => void;
  onStartFresh?: () => void;
  sideSection?: SideSection | null;
  onToggleSection?: (section: SideSection) => void;
  filesAvailable?: boolean;
  backgroundAvailable?: boolean;
  backgroundRunning?: number;
  onMoveChat?: () => void;
  onClearMessages: () => void;
  onStopGeneration: () => void;
  onTitleSave?: (title: string) => void | Promise<void>;
  onTitleRegenerate?: () => void;
  isTitleRegenerating?: boolean;
  titleError?: string | null;
  projectLabel?: string;
  entity?: { id: string; key?: string | null; level: Level } | null;
  worktree?: { slug: string; path: string } | null;
  linkedPr?: LinkedPr | null;
  linkedPrChecks?: PrCheckCounts | null;
  linkedPrOpenThreads?: number | null;
  /** The way to the review of the chat's branch, if it has one. */
  review?: ChatReview | null;
}

export interface HeaderAction {
  key: string;
  title: string;
  ariaLabel: string;
  onClick: () => void;
  show: boolean;
  disabled?: boolean;
  className?: string;
  testId?: string;
  pressed?: boolean;
  badge?: number;
  alert?: boolean;
  icon: React.ReactNode;
  menu?: boolean;
  menuLabel?: string;
  menuGroupStart?: boolean;
}

export function SvgIcon({ size, className, children }: { size: string; className?: string; children: React.ReactNode }) {
  return (
    <svg className={[size, className].filter(Boolean).join(" ")} fill="none" stroke="currentColor" viewBox="0 0 24 24">
      {children}
    </svg>
  );
}

const strokeIcon = (d: string, size = "h-3.5 w-3.5", className?: string) => (
  <SvgIcon size={size} {...(className ? { className } : {})}>
    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d={d} />
  </SvgIcon>
);

const REFRESH_ICON_D = "M4 4v5h5M20 20v-5h-5M5.5 15a7 7 0 0011.8 1.2L20 15M4 9a7 7 0 0111.8-1.2L20 9";
const TOGGLE_KEYS = shortcutText(SIDE_COLUMN_SHORTCUTS.toggle);
const PANE_KEYS = shortcutText(PANE_SHORTCUT);
const SIDE_SECTION_KEYS = new Set<string>(SIDE_SECTIONS);

interface PaneControlProps {
  onClosePanel?: () => void;
}

function buildPaneActions({ onClosePanel }: PaneControlProps): HeaderAction[] {
  return [
    {
      key: "closePanel",
      title: "Close chat panel",
      ariaLabel: "Close chat panel",
      onClick: () => onClosePanel?.(),
      show: !!onClosePanel,
      icon: strokeIcon("M6 18L18 6M6 6l12 12", "h-4 w-4"),
    },
  ];
}

export function HeaderActionButtons({ actions }: { actions: HeaderAction[] }) {
  const shown = actions.filter((a) => a.show);
  const inline = shown.filter((a) => !a.menu);
  const menu = shown.filter((a) => a.menu);
  const trailing = inline.at(-1)?.key === "closePanel" ? inline.slice(-1) : [];
  const leading = trailing.length ? inline.slice(0, -1) : inline;
  const renderInline = (a: HeaderAction) => (
    <button
      key={a.key}
      className={`hc-ctrl${a.className ? ` ${a.className}` : ""}`}
      data-alert={a.alert ? "" : undefined}
      onClick={a.onClick}
      disabled={a.disabled}
      title={a.title}
      aria-label={a.ariaLabel}
      data-testid={a.testId}
      aria-pressed={a.pressed}
      aria-expanded={SIDE_SECTION_KEYS.has(a.key) ? a.pressed : undefined}
    >
      {a.icon}
      {!!a.badge && <span className="hc-ctrl-badge" aria-hidden>{a.badge}</span>}
    </button>
  );
  return (
    <div className="hc-ctrls">
      {leading.map(renderInline)}
      {menu.length > 0 && (
        <OverflowMenu
          label="More pane actions"
          testId="pane-overflow-menu"
          items={menu.map((a) => ({
            key: a.key,
            label: a.menuLabel ?? a.title,
            ariaLabel: a.ariaLabel,
            title: a.title,
            onSelect: a.onClick,
            disabled: a.disabled,
            danger: a.className?.includes("danger"),
            pressed: a.pressed,
            badge: a.badge,
            icon: a.icon,
            testId: a.testId,
            separatorBefore: a.menuGroupStart,
          }))}
        />
      )}
      {trailing.map(renderInline)}
    </div>
  );
}

const HISTORY_ICON_D = "M4 6h16M4 12h16M4 18h10";
const EXPAND_ICON_D = "M4 9V4h5M4 4l6 6m10-1V4h-5m5 0-6 6M4 15v5h5m-5 0 6-6m10 1v5h-5m5 0-6-6";
const COLLAPSE_ICON_D = "M9 9H4V4m0 5 5-5m6 5h5V4m0 5-5-5M9 15H4v5m0-5 5 5m6-5h5v5m0-5-5 5";

export function useWorkspaceActions(): HeaderAction[] {
  const chrome = useContext(WorkspaceChromeContext);
  if (!chrome) return [];

  const { expanded, historyVisible, onToggleExpanded, onToggleHistory } = chrome;
  const expandLabel = expanded ? "Collapse chat workspace" : "Expand chat workspace";

  return [
    {
      key: "workspaceHistory",
      title: `Chat history (${shortcutText(CHAT_HISTORY_SHORTCUT)})`,
      ariaLabel: "Chat history",
      onClick: onToggleHistory,
      show: true,
      ...(expanded ? { pressed: historyVisible } : {}),
      menu: !expanded,
      menuLabel: "Chat history",
      testId: "local-chat-workspace-history",
      icon: strokeIcon(HISTORY_ICON_D),
    },
    {
      key: "workspaceExpand",
      title: `${expandLabel} (${shortcutText(WORKSPACE_SHORTCUTS.toggleExpanded)})`,
      ariaLabel: expandLabel,
      onClick: onToggleExpanded,
      show: true,
      menu: !expanded,
      menuLabel: expandLabel,
      testId: "local-chat-workspace-expand",
      icon: strokeIcon(expanded ? COLLAPSE_ICON_D : EXPAND_ICON_D),
    },
  ];
}

export function PaneControls({ leading = [], ...props }: PaneControlProps & { leading?: HeaderAction[] }) {
  return <HeaderActionButtons actions={[...leading, ...buildPaneActions(props)]} />;
}

export function ChatHeader({
  label,
  attention,
  isClosing,
  canStopGeneration,
  isGenerating = canStopGeneration,
  onClosePanel,
  onStartFresh,
  sideSection = null,
  onToggleSection,
  filesAvailable = false,
  backgroundAvailable = false,
  backgroundRunning = 0,
  onMoveChat,
  onClearMessages,
  onStopGeneration,
  onTitleSave,
  onTitleRegenerate,
  isTitleRegenerating = false,
  titleError,
  projectLabel = FALLBACK_CHAT_PROJECT_LABEL,
  entity = null,
  worktree = null,
  linkedPr = null,
  linkedPrChecks = null,
  linkedPrOpenThreads = null,
  review = null,
}: ChatHeaderProps) {
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [draftTitle, setDraftTitle] = useState(label);
  const [titleEditError, setTitleEditError] = useState<string | null>(null);
  const [isSavingTitle, setIsSavingTitle] = useState(false);
  const titleInputRef = useRef<HTMLInputElement>(null);
  const titleButtonRef = useRef<HTMLButtonElement>(null);
  const restoreTitleFocus = useRef<HTMLElement | "title" | null>(null);

  useEffect(() => {
    if (!isEditingTitle) setDraftTitle(label);
  }, [isEditingTitle, label]);

  useEffect(() => {
    if (isEditingTitle) {
      titleInputRef.current?.focus();
      titleInputRef.current?.select();
      return;
    }
    const restore = restoreTitleFocus.current;
    restoreTitleFocus.current = null;
    if (restore instanceof HTMLElement && restore.isConnected) restore.focus();
    else if (restore) titleButtonRef.current?.focus();
  }, [isEditingTitle]);

  const beginTitleEdit = useCallback(() => {
    if (!onTitleSave || isTitleRegenerating || isSavingTitle) return;
    setDraftTitle(label);
    setTitleEditError(null);
    const prev = document.activeElement;
    restoreTitleFocus.current = prev instanceof HTMLElement && prev !== document.body ? prev : "title";
    setIsEditingTitle(true);
  }, [isSavingTitle, isTitleRegenerating, label, onTitleSave]);

  const cancelTitleEdit = useCallback(() => {
    setDraftTitle(label);
    setTitleEditError(null);
    restoreTitleFocus.current ??= "title";
    setIsEditingTitle(false);
  }, [label]);

  const saveTitle = useCallback(async () => {
    const normalized = draftTitle.replace(/\s+/g, " ").trim();
    if (!normalized) { setTitleEditError("Chat title cannot be empty."); return; }
    if (normalized === label) { cancelTitleEdit(); return; }
    if (!onTitleSave) return;
    setIsSavingTitle(true);
    setTitleEditError(null);
    try {
      await onTitleSave(normalized);
      restoreTitleFocus.current ??= "title";
      setIsEditingTitle(false);
    } catch (error) {
      setTitleEditError(error instanceof Error ? error.message : "Failed to save chat title.");
    } finally {
      setIsSavingTitle(false);
    }
  }, [cancelTitleEdit, draftTitle, label, onTitleSave]);

  const handleTitleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (e.key === "Escape") { e.preventDefault(); cancelTitleEdit(); }
      else if (e.key === "Enter") { e.preventDefault(); void saveTitle(); }
    },
    [cancelTitleEdit, saveTitle]
  );

  const discussions = useDiscussionSummary();
  const workspaceActions = useWorkspaceActions();
  const columnOpen = sideSection !== null;

  const sectionAction = (
    section: SideSection,
    { show, count = 0, alert = false, ariaLabel, testId, icon, visibleWithContent = false }: {
      show: boolean; visibleWithContent?: boolean; count?: number; alert?: boolean; ariaLabel: string; testId: string; icon: React.ReactNode;
    }
  ): HeaderAction => {
    const pressed = sideSection === section;
    const sLabel = SIDE_SECTION_LABEL[section];
    const keys = shortcutText(SIDE_COLUMN_SHORTCUTS[section]);
    return {
      key: section,
      title: pressed
        ? `Hide ${sLabel} (${keys}) · ${PANE_SHORTCUT.label} (${PANE_KEYS})`
        : `Show ${sLabel} (${keys}) · ${TOGGLE_KEYS} side column`,
      ariaLabel,
      onClick: () => onToggleSection?.(section),
      show: show && !!onToggleSection,
      pressed,
      alert,
      menu: !pressed && !alert && (count === 0 || (columnOpen && !visibleWithContent)),
      menuLabel: sLabel,
      badge: count,
      testId,
      icon,
    };
  };

  const actions: HeaderAction[] = [
    {
      key: "review",
      title: review?.opening ? "Opening the review…" : `Open the review of ${review?.branch ?? ""}`,
      ariaLabel: review?.opening ? "Opening the review" : "Open review",
      onClick: () => review?.open(),
      show: review !== null,
      testId: "local-chat-open-review",
      icon: review?.opening
        ? strokeIcon(REFRESH_ICON_D, "h-3.5 w-3.5", "animate-spin")
        : <SvgIcon size="h-3.5 w-3.5"><circle cx="6" cy="6" r="2.5" /><circle cx="6" cy="18" r="2.5" /><circle cx="18" cy="18" r="2.5" /><path d="M6 8.5v7M11 6h4a3 3 0 0 1 3 3v6.5M13.5 3.5 11 6l2.5 2.5" /></SvgIcon>,
    },
    sectionAction("files", {
      show: filesAvailable,
      ariaLabel: "Files",
      testId: "local-chat-view-files",
      icon: (
        <SvgIcon size="h-3.5 w-3.5">
          <rect x="3" y="4" width="18" height="16" rx="2" /><path d="M15 4v16M6 9h6M6 13h6M6 17h4" />
        </SvgIcon>
      ),
    }),
    sectionAction("discussions", {
      show: filesAvailable || discussions.count > 0 || discussions.alert,
      count: discussions.count,
      alert: discussions.alert,
      visibleWithContent: true,
      ariaLabel: ["Discussions", discussions.count > 0 ? String(discussions.count) : null, discussions.alert ? "anchor error" : null].filter(Boolean).join(", "),
      testId: "local-chat-view-discussions",
      icon: (
        <SvgIcon size="h-3.5 w-3.5">
          <path strokeLinecap="round" strokeLinejoin="round" d="M7 8h10M7 12h6m-9 8 3.5-3H18a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v14Z" />
        </SvgIcon>
      ),
    }),
    sectionAction("background", {
      show: backgroundAvailable || sideSection === "background",
      count: backgroundRunning,
      ariaLabel: backgroundRunning > 0 ? `Background tasks, ${String(backgroundRunning)} running` : "Background tasks",
      testId: "local-chat-view-background",
      icon: <SvgIcon size="h-3.5 w-3.5"><circle cx="12" cy="12" r="8" /><path d="M12 8v4l2.5 2.5" /></SvgIcon>,
    }),
    ...workspaceActions,
    { key: "fresh", title: "Start fresh local chat", ariaLabel: "Start fresh local chat", onClick: () => onStartFresh?.(), show: !!onStartFresh, menu: true, menuLabel: "New chat", icon: strokeIcon("M12 5v14m7-7H5") },
    { key: "regenerateTitle", title: "Regenerate chat title", ariaLabel: isTitleRegenerating ? "Regenerating chat title" : "Regenerate chat title", onClick: () => onTitleRegenerate?.(), show: !!onTitleRegenerate, disabled: isTitleRegenerating || isSavingTitle, menu: true, menuLabel: "Regenerate title", menuGroupStart: true, testId: "local-chat-title-regenerate", icon: strokeIcon(REFRESH_ICON_D) },
    { key: "move", title: "Move to project…", ariaLabel: "Move to project…", onClick: () => onMoveChat?.(), show: !!onMoveChat, disabled: isClosing, menu: true, icon: strokeIcon("M3 19V5h6l2 2h10v12H3m5-6h8m-3-3 3 3-3 3") },
    { key: "clear", title: "Clear messages", ariaLabel: "Clear messages", onClick: onClearMessages, show: true, disabled: isClosing, className: "danger", menu: true, menuGroupStart: true, icon: strokeIcon("M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16") },
    { key: "stop", title: "Stop generation (⌘.)", ariaLabel: "Stop generation", onClick: onStopGeneration, show: isGenerating, disabled: !canStopGeneration, className: "danger hc-stop", testId: "local-chat-stop-generation", icon: <><StopIcon /><span className="hc-stop-label">Stop</span></> },
    ...buildPaneActions({ onClosePanel }),
  ];

  return (
    <div className="hc-head">
      <div className="hc-head-top">
        <div className="hc-title">
          {isEditingTitle ? (
            <span className="hc-title-editor" data-owns-escape="">
              <input
                ref={titleInputRef}
                className="hc-title-input"
                type="text"
                value={draftTitle}
                onChange={(e) => { setDraftTitle(e.target.value); setTitleEditError(null); }}
                onKeyDown={handleTitleKeyDown}
                disabled={isSavingTitle}
                aria-label="Chat title"
                data-testid="local-chat-title-input"
              />
              <span className="hc-title-edit-actions">
                <button type="button" className="hc-ctrl" onClick={() => void saveTitle()} disabled={isSavingTitle} title="Save chat title" aria-label="Save chat title" data-testid="local-chat-title-save">✓</button>
                <button type="button" className="hc-ctrl" onClick={cancelTitleEdit} disabled={isSavingTitle} title="Cancel chat title edit" aria-label="Cancel chat title edit" data-testid="local-chat-title-cancel">×</button>
              </span>
            </span>
          ) : (
            <>
              <button
                ref={titleButtonRef}
                type="button"
                className="label hc-title-button"
                onClick={beginTitleEdit}
                disabled={!onTitleSave || isTitleRegenerating}
                title={onTitleSave ? "Rename chat" : undefined}
                aria-label={`Rename chat: ${label}`}
                data-testid="local-chat-title-button"
              >
                {label}
              </button>
              {isTitleRegenerating && (
                <span className="hc-title-spinner" role="status" aria-label="Regenerating chat title" data-testid="local-chat-title-regenerating">
                  {strokeIcon(REFRESH_ICON_D, "h-3.5 w-3.5", "animate-spin")}
                </span>
              )}
            </>
          )}
          {onMoveChat ? (
            <button type="button" className="hc-project-badge hc-project-badge-action" data-testid="local-chat-project-context" aria-label={`Project: ${projectLabel}. Move to another project`} title={`Project: ${projectLabel} · Move to another project`} disabled={isClosing} onClick={onMoveChat}>
              {projectLabel}
            </button>
          ) : (
            <span className="hc-project-badge" data-testid="local-chat-project-context" role="note" aria-label={`Project: ${projectLabel}`} title={`Project: ${projectLabel}`}>
              {projectLabel}
            </span>
          )}
          {entity && <IdChip id={entity.id} taskKey={entity.key} level={entity.level} className="hc-entity-id" testId="chat-header-entity-id" />}
          {worktree && (
            <span className="hc-worktree-slug" data-testid="local-chat-worktree-context" role="note" aria-label={`Worktree: ${worktree.slug}`} title={`Worktree: ${worktree.path}`}>
              {worktree.slug}
            </span>
          )}
          {linkedPr && (
            <ChatHeaderPrChip pr={linkedPr} checks={linkedPrChecks} openThreads={linkedPrOpenThreads} onOpenReview={review?.open} />
          )}
          <ChatAttentionDot attention={attention} />
          {attention.state !== "idle" && CHAT_ATTENTION[attention.state].needsUser && (
            <span className="hc-attention-reason" data-attention={attention.state} data-testid="chat-attention-reason" aria-hidden="true">
              {attention.reason ?? CHAT_ATTENTION[attention.state].label}
            </span>
          )}
        </div>
        {(titleEditError || titleError) && (
          <span className="hc-title-error" role="alert">{titleEditError || titleError}</span>
        )}
        <HeaderActionButtons actions={actions} />
      </div>
    </div>
  );
}
