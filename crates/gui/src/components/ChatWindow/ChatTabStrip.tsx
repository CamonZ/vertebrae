import {
  useEffect,
  useRef,
  useState,
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { chatAttentionText, type ChatAttentionState } from "../../utils/chatAttention";
import { Tooltip } from "../atoms/Tooltip";
import { SvgIcon } from "./ChatHeader";
import { OverflowTabs, TabDot } from "./ChatTabOverflow";
import { CONVERSATION_TAB_ACTIONS, WORKSPACE_SHORTCUTS, shortcutTooltip, type ChatShortcutDefinition } from "./chatShortcuts";
import {
  chatNumberHint,
  chatTabId,
  chatTabLabel,
  chatTabPanelId,
  chatTabTooltip,
  inlineTabs,
  sideChatTabs,
  type ChatTabModel,
} from "./chatTabs";
import { useTabCapacity, useTabDrag, useTabExit, useTabKeyboardFocus } from "./useChatTabStripInput";

function tabActionTooltip(action: keyof typeof CONVERSATION_TAB_ACTIONS, fallback: ChatShortcutDefinition) {
  const { label, shortcut } = CONVERSATION_TAB_ACTIONS[action];
  return shortcut ? `${label} (${shortcut})` : shortcutTooltip(label, fallback);
}

const ANNOUNCED: ReadonlySet<ChatAttentionState> = new Set(["blocked", "needs-you", "error", "your-turn"]);

interface Announcement {
  text: string;
  key: number;
}

function useAttentionAnnouncement(tabs: readonly ChatTabModel[]): Announcement | null {
  const previous = useRef<Map<string, ChatAttentionState> | null>(null);
  const [announcement, setAnnouncement] = useState<Announcement | null>(null);
  useEffect(() => {
    const seen = previous.current;
    previous.current = new Map(tabs.map((tab) => [tab.id, tab.attention.state]));
    if (!seen) return;
    const changed = tabs.find(
      (tab) => seen.has(tab.id) && seen.get(tab.id) !== tab.attention.state && ANNOUNCED.has(tab.attention.state),
    );
    if (!changed) return;
    const text = `${changed.title}: ${chatAttentionText(changed.attention)}`;
    setAnnouncement((current) => ({ text, key: (current?.key ?? 0) + 1 }));
  }, [tabs]);
  return announcement;
}

function StripButton({
  label, tooltip, onClick, testId, className, children,
}: {
  label: string;
  tooltip: string;
  onClick: () => void;
  testId: string;
  className: string;
  children: ReactNode;
}) {
  return (
    <Tooltip label={tooltip} placement="bottom">
      <button type="button" className={className} aria-label={label} onClick={onClick} data-testid={testId}>
        {children}
      </button>
    </Tooltip>
  );
}

const ICON_PATHS = {
  plus: { size: "h-3.5 w-3.5", d: "M12 5v14m7-7H5" },
  close: { size: "h-3 w-3", d: "M6 18L18 6M6 6l12 12" },
} as const;

function StripIcon({ name }: { name: keyof typeof ICON_PATHS }) {
  const { size, d } = ICON_PATHS[name];
  return (
    <SvgIcon size={size}>
      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d={d} />
    </SvgIcon>
  );
}

export interface ChatTabStripProps {
  tabs: readonly ChatTabModel[];
  activeId: string | null;
  needingYou: readonly string[];
  panelShown: boolean;
  allTabs: boolean;
  onSelect: (id: string) => void;
  onEnterChat: (id: string) => void;
  onClose: (id: string) => void;
  onMoveBefore: (id: string, beforeId: string | null) => void;
  onFreshChat: () => void;
  onNextNeedingYou: () => void;
}

interface ChatTabProps {
  tab: ChatTabModel;
  selected: boolean;
  tabStop: boolean;
  controlsPanel: boolean;
  hint: string | null;
  dropMarker: ReturnType<ReturnType<typeof useTabDrag>["dropMarker"]>;
  registerTab: (node: HTMLButtonElement | null) => void;
  onPointerDown: (event: ReactPointerEvent) => void;
  onClick: () => void;
  onKeyDown: (event: ReactKeyboardEvent) => void;
  onFocus: () => void;
  onBlur: (event: ReactFocusEvent) => void;
  onClose: () => void;
}

function ChatTab({
  tab, selected, tabStop, controlsPanel, hint, dropMarker, registerTab,
  onPointerDown, onClick, onKeyDown, onFocus, onBlur, onClose,
}: ChatTabProps) {
  return (
    <div className="hc-tab" data-active={selected || undefined} {...dropMarker} data-testid="chat-tab-item">
      <Tooltip label={chatTabTooltip(tab, hint)} placement="bottom" className="hc-tab-tip">
        <button
          ref={registerTab}
          type="button"
          role="tab"
          id={chatTabId(tab.id)}
          aria-selected={selected}
          aria-controls={selected && controlsPanel ? chatTabPanelId(tab.id) : undefined}
          aria-label={chatTabLabel(tab)}
          tabIndex={tabStop ? 0 : -1}
          className="hc-tab-button"
          data-testid="chat-tab"
          data-entry-id={tab.id}
          onPointerDown={onPointerDown}
          onClick={onClick}
          onKeyDown={onKeyDown}
          onFocus={onFocus}
          onBlur={onBlur}
        >
          <TabDot tab={tab} />
          {tab.isRun && <span className="hc-tab-kind">run</span>}
          <span className="hc-tab-title">{tab.title}</span>
        </button>
      </Tooltip>
      <Tooltip label={tabActionTooltip("close", WORKSPACE_SHORTCUTS.closeChat)} placement="bottom" className="inline-flex shrink-0">
        <button
          type="button"
          tabIndex={-1}
          className="hc-tab-close"
          aria-label={`Close ${tab.title}`}
          data-testid="chat-tab-close"
          onClick={onClose}
        >
          <StripIcon name="close" />
        </button>
      </Tooltip>
    </div>
  );
}

function LeavingTab({ tab }: { tab: ChatTabModel }) {
  return (
    <div className="hc-tab" data-leaving aria-hidden data-testid="chat-tab-leaving">
      <span className="hc-tab-button">
        <TabDot tab={tab} />
        {tab.isRun && <span className="hc-tab-kind">run</span>}
        <span className="hc-tab-title">{tab.title}</span>
      </span>
    </div>
  );
}

function NeedingYouCounter({ count, onNext }: { count: number; onNext: () => void }) {
  if (count === 0) return null;

  return (
    <StripButton
      label={`${String(count)} ${count === 1 ? "chat needs" : "chats need"} you; go to the next`}
      tooltip={shortcutTooltip("Next chat needing you", WORKSPACE_SHORTCUTS.nextNeedingYou)}
      onClick={onNext}
      className="hc-tabs-counter"
      testId="chat-tabs-need-you"
    >
      <span className="chat-attention-dot" data-tone="accent" aria-hidden />
      {count} need you
    </StripButton>
  );
}

export function ChatTabStrip(props: ChatTabStripProps) {
  const announcement = useAttentionAnnouncement(props.tabs);

  return (
    <div className="hc-tabs" data-tauri-drag-region data-testid="chat-tab-strip">
      <InlineTabs {...props} />
      <NeedingYouCounter count={props.needingYou.length} onNext={props.onNextNeedingYou} />
      <span className="sr-only" aria-live="polite" data-testid="chat-tabs-live">
        {announcement && <span key={announcement.key}>{announcement.text}</span>}
      </span>
    </div>
  );
}

function InlineTabs({
  tabs, activeId, needingYou, panelShown, allTabs, onSelect, onEnterChat, onClose, onMoveBefore, onFreshChat,
}: ChatTabStripProps) {
  const { tabAreaRef, capacity } = useTabCapacity(tabs.length);
  const shown = allTabs ? inlineTabs(tabs, activeId, capacity) : sideChatTabs(tabs, activeId, panelShown);
  const shownIds = new Set(shown.map((tab) => tab.id));
  const overflow = tabs.filter((tab) => !shownIds.has(tab.id));
  const tabStopId = shown.some((tab) => tab.id === activeId) ? activeId : shown.at(0)?.id;

  const tablistRef = useRef<HTMLDivElement>(null);
  const focus = useTabKeyboardFocus({ tabs, tablistRef, onSelect, onEnterChat, onClose });
  const drag = useTabDrag({ shown, overflow, tabCount: tabs.length, tabRefs: focus.tabRefs, onMoveBefore });
  const reorderable = allTabs && shown.length > 1;
  const slots = useTabExit(shown);
  const hintFor = (tab: ChatTabModel) => chatNumberHint(tabs.indexOf(tab), tabs.length);

  return (
    <div className="hc-tabs-main" ref={tabAreaRef} data-tauri-drag-region>
      <div
        ref={tablistRef}
        role="tablist"
        aria-label="Open chats"
        aria-orientation="horizontal"
        className="hc-tablist"
        {...(reorderable ? drag.tablistHandlers : {})}
      >
        {slots.map(({ tab, leaving }) => leaving ? <LeavingTab key={tab.id} tab={tab} /> : (
          <ChatTab
            key={tab.id}
            tab={tab}
            selected={tab.id === activeId}
            tabStop={tab.id === tabStopId}
            controlsPanel={panelShown}
            hint={hintFor(tab)}
            dropMarker={drag.dropMarker(tab.id)}
            registerTab={focus.registerTab(tab.id)}
            onPointerDown={(event) => { if (reorderable) drag.onTabPointerDown(event, tab.id); }}
            onClick={() => { focus.enterChat(tab.id); }}
            onKeyDown={(event) => { focus.onTabKeyDown(event, tab.id); }}
            onFocus={() => { focus.onTabFocus(tab.id); }}
            onBlur={focus.onTabBlur}
            onClose={() => { onClose(tab.id); }}
          />
        ))}
      </div>
      <OverflowTabs
        overflow={overflow}
        alone={shown.length === 0}
        needingYouIds={new Set(needingYou)}
        hintFor={hintFor}
        onEnterChat={onEnterChat}
      />
      <StripButton
        label={CONVERSATION_TAB_ACTIONS.open.label}
        tooltip={tabActionTooltip("open", WORKSPACE_SHORTCUTS.freshChat)}
        onClick={onFreshChat}
        className="hc-tabs-new"
        testId="chat-tabs-new"
      >
        <StripIcon name="plus" />
      </StripButton>
    </div>
  );
}
