/**
 * The chat workspace tab strip (ticket 736f94f3, decision 49d12c2c §4): one
 * ARIA tablist over the open chats with roving tabindex and automatic
 * activation, a "+N" overflow menu, the "N need you" counter and a
 * fresh-chat button. The compact panel shows a title switcher
 * instead of tabs. Every control names its shortcut in its tooltip.
 */
import {
  useEffect,
  useRef,
  useState,
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { CHAT_ATTENTION, chatAttentionText, type ChatAttentionState } from "../../utils/chatAttention";
import { Tooltip, type TooltipPlacement } from "../atoms/Tooltip";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { SvgIcon } from "./ChatHeader";
import { CHAT_HISTORY_SHORTCUT, WORKSPACE_SHORTCUTS, shortcutTooltip } from "./chatShortcuts";
import {
  chatNumberHint,
  chatTabId,
  chatTabLabel,
  chatTabPanelId,
  chatTabTooltip,
  inlineTabs,
  type ChatTabModel,
} from "./chatTabs";
import { useTabCapacity, useTabDrag, useTabKeyboardFocus } from "./useChatTabStripInput";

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

function TabDot({ tab }: { tab: ChatTabModel }) {
  const { tone } = CHAT_ATTENTION[tab.attention.state];
  if (!tone) return <span className="hc-tab-dot-slot" aria-hidden="true" />;
  return (
    <span
      className="chat-attention-dot"
      data-tone={tone}
      data-attention={tab.attention.state}
      data-testid="chat-tab-dot"
      aria-hidden="true"
    />
  );
}

function StripButton({
  label, tooltip, onClick, pressed, testId, className = "hc-ctrl", placement = "bottom", children,
}: {
  label: string;
  tooltip: string;
  placement?: TooltipPlacement;
  onClick: () => void;
  pressed?: boolean;
  testId?: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <Tooltip label={tooltip} placement={placement}>
      <button type="button" className={className} aria-label={label} aria-pressed={pressed} onClick={onClick} data-testid={testId}>
        {children}
      </button>
    </Tooltip>
  );
}

const ICON_PATHS = {
  plus: { size: "h-3.5 w-3.5", d: "M12 5v14m7-7H5" },
  close: { size: "h-3 w-3", d: "M6 18L18 6M6 6l12 12" },
  history: { size: "h-3.5 w-3.5", d: "M4 6h16M4 12h16M4 18h10" },
  collapse: { size: "h-3.5 w-3.5", d: "M9 9H4V4m0 5 5-5m6 5h5V4m0 5-5-5M9 15H4v5m0-5 5 5m6-5h5v5m0-5-5 5" },
  expand: { size: "h-3.5 w-3.5", d: "M4 9V4h5M4 4l6 6m10-1V4h-5m5 0-6 6M4 15v5h5m-5 0 6-6m10 1v5h-5m5 0-6-6" },
  chevron: { size: "h-3 w-3", d: "m6 9 6 6 6-6" },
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
  expanded: boolean;
  needingYou: readonly string[];
  historyVisible: boolean;
  onSelect: (id: string) => void;
  onEnterChat: (id: string) => void;
  onClose: (id: string) => void;
  onMoveBefore: (id: string, beforeId: string | null) => void;
  onFreshChat: () => void;
  onToggleExpanded: () => void;
  onToggleHistory: () => void;
  onNextNeedingYou: () => void;
}

interface ChatTabProps {
  tab: ChatTabModel;
  selected: boolean;
  hint: string | null;
  closable: boolean;
  single: boolean;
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
  tab, selected, hint, closable, single, dropMarker, registerTab,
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
          aria-controls={selected ? chatTabPanelId(tab.id) : undefined}
          aria-label={chatTabLabel(tab)}
          tabIndex={selected && !single ? 0 : -1}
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
      {closable && (
        <Tooltip label={shortcutTooltip("Close chat", WORKSPACE_SHORTCUTS.closeChat)} placement="bottom" className="inline-flex shrink-0">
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
      )}
    </div>
  );
}

function OverflowTabs({
  overflow, needingYouIds, onEnterChat,
}: {
  overflow: readonly ChatTabModel[];
  needingYouIds: ReadonlySet<string>;
  onEnterChat: (id: string) => void;
}) {
  if (overflow.length === 0) return null;
  const needYou = overflow.filter((tab) => needingYouIds.has(tab.id)).length;
  const chats = overflow.length === 1 ? "chat" : "chats";
  return (
    <OverflowMenu
      label={`${String(overflow.length)} more open ${chats}${needYou > 0 ? `, ${String(needYou)} need you` : ""}`}
      triggerTitle="More open chats"
      triggerClassName="hc-tabs-overflow"
      testId="chat-tabs-overflow"
      trigger={
        <>
          {needYou > 0 && <span className="chat-attention-dot" data-tone="accent" data-testid="chat-tabs-overflow-dot" aria-hidden />}
          +{overflow.length}
        </>
      }
      items={overflow.map((tab) => ({
        key: tab.id,
        label: tab.title,
        ariaLabel: chatTabLabel(tab),
        icon: <TabDot tab={tab} />,
        onSelect: () => { onEnterChat(tab.id); },
        testId: "chat-tabs-overflow-item",
      }))}
    />
  );
}

function CompactSwitcher({
  tabs, activeId, onEnterChat,
}: {
  tabs: readonly ChatTabModel[];
  activeId: string | null;
  onEnterChat: (id: string) => void;
}) {
  const active = tabs.find((tab) => tab.id === activeId) ?? tabs.at(0);
  if (!active || tabs.length <= 1) return <span className="hc-tabs-spacer" />;
  return (
    <OverflowMenu
      label={`Switch chat: ${chatTabLabel(active)}`}
      triggerTitle={shortcutTooltip("Switch chat", WORKSPACE_SHORTCUTS.nextChat)}
      triggerClassName="hc-tabs-switcher"
      testId="chat-tabs-switcher"
      trigger={
        <>
          <TabDot tab={active} />
          <span className="hc-tabs-count">{tabs.length}</span>
          <StripIcon name="chevron" />
        </>
      }
      items={tabs.map((tab) => ({
        key: tab.id,
        label: tab.title,
        ariaLabel: chatTabLabel(tab),
        checked: tab.id === active.id,
        icon: <TabDot tab={tab} />,
        onSelect: () => { onEnterChat(tab.id); },
        testId: "chat-tabs-switcher-item",
      }))}
    />
  );
}

function StripControls({
  announcement, expanded, needingYou, historyVisible, onToggleExpanded, onToggleHistory, onNextNeedingYou,
}: { announcement: Announcement | null } & Pick<
  ChatTabStripProps,
  "expanded" | "needingYou" | "historyVisible" | "onToggleExpanded" | "onToggleHistory" | "onNextNeedingYou"
>) {
  const expandLabel = expanded ? "Collapse chat workspace" : "Expand chat workspace";
  const count = needingYou.length;
  return (
    <>
      {count > 0 && (
        <StripButton
          label={`${String(count)} ${count === 1 ? "chat needs" : "chats need"} you; go to the next`}
          tooltip={shortcutTooltip("Next chat needing you", WORKSPACE_SHORTCUTS.nextNeedingYou)}
          onClick={onNextNeedingYou}
          className="hc-tabs-counter"
          testId="chat-tabs-need-you"
        >
          <span className="chat-attention-dot" data-tone="accent" aria-hidden />
          {count} need you
        </StripButton>
      )}
      {expanded && (
        <>
          <StripButton
            label="Chat history"
            tooltip={shortcutTooltip("Chat history", CHAT_HISTORY_SHORTCUT)}
            onClick={onToggleHistory}
            pressed={historyVisible}
            testId="chat-tabs-history"
            placement="left"
          >
            <StripIcon name="history" />
          </StripButton>
          <StripButton
            label={expandLabel}
            tooltip={shortcutTooltip(expandLabel, WORKSPACE_SHORTCUTS.toggleExpanded)}
            onClick={onToggleExpanded}
            testId="chat-tabs-expand"
            placement="left"
          >
            <StripIcon name="collapse" />
          </StripButton>
        </>
      )}
      <span className="sr-only" aria-live="polite" data-testid="chat-tabs-live">
        {announcement && <span key={announcement.key}>{announcement.text}</span>}
      </span>
    </>
  );
}

export function ChatTabStrip(props: ChatTabStripProps) {
  const announcement = useAttentionAnnouncement(props.tabs);
  const controls = <StripControls announcement={announcement} {...props} />;
  if (!props.expanded) {
    const idle = props.tabs.length <= 1 && props.needingYou.length === 0;
    return (
      <div className="hc-tabs" data-compact="" data-empty={idle ? "" : undefined} data-testid="chat-tab-strip">
        <CompactSwitcher tabs={props.tabs} activeId={props.activeId} onEnterChat={props.onEnterChat} />
        <span className="hc-tabs-fill" />
        {controls}
      </div>
    );
  }
  return (
    <div className="hc-tabs" data-testid="chat-tab-strip">
      <ExpandedTabs {...props} />
      {controls}
    </div>
  );
}

function ExpandedTabs({
  tabs, activeId, needingYou, onSelect, onEnterChat, onClose, onMoveBefore, onFreshChat,
}: ChatTabStripProps) {
  const { tabAreaRef, capacity } = useTabCapacity(tabs.length);
  const shown = inlineTabs(tabs, activeId, capacity);
  const shownIds = new Set(shown.map((tab) => tab.id));
  const overflow = tabs.filter((tab) => !shownIds.has(tab.id));

  const tablistRef = useRef<HTMLDivElement>(null);
  const focus = useTabKeyboardFocus({ tabs, tablistRef, onSelect, onEnterChat, onClose });
  const drag = useTabDrag({ shown, overflow, tabCount: tabs.length, tabRefs: focus.tabRefs, onMoveBefore });

  return (
    <div className="hc-tabs-main" ref={tabAreaRef}>
      <div
        ref={tablistRef}
        role="tablist"
        aria-label="Open chats"
        aria-orientation="horizontal"
        className="hc-tablist"
        data-single={tabs.length === 1 ? "" : undefined}
        {...drag.tablistHandlers}
      >
        {shown.map((tab) => (
          <ChatTab
            key={tab.id}
            tab={tab}
            selected={tab.id === activeId}
            hint={chatNumberHint(tabs.indexOf(tab), tabs.length)}
            closable={tabs.length > 1}
            single={tabs.length === 1}
            dropMarker={drag.dropMarker(tab.id)}
            registerTab={focus.registerTab(tab.id)}
            onPointerDown={(event) => { drag.onTabPointerDown(event, tab.id); }}
            onClick={() => { focus.enterChat(tab.id); }}
            onKeyDown={(event) => { focus.onTabKeyDown(event, tab.id); }}
            onFocus={() => { focus.onTabFocus(tab.id); }}
            onBlur={focus.onTabBlur}
            onClose={() => { onClose(tab.id); }}
          />
        ))}
      </div>
      <OverflowTabs overflow={overflow} needingYouIds={new Set(needingYou)} onEnterChat={onEnterChat} />
      <StripButton
        label="New chat"
        tooltip={shortcutTooltip("New chat", WORKSPACE_SHORTCUTS.freshChat)}
        onClick={onFreshChat}
        testId="chat-tabs-new"
      >
        <StripIcon name="plus" />
      </StripButton>
    </div>
  );
}
