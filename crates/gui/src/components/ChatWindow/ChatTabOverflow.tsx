import { CHAT_ATTENTION, byAttention } from "../../utils/chatAttention";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { WORKSPACE_SHORTCUTS, shortcutText } from "./chatShortcuts";
import { chatTabLabel, type ChatTabModel } from "./chatTabs";

export function TabDot({ tab }: { tab: ChatTabModel }) {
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

export function OverflowTabs({
  overflow, alone, needingYouIds, hintFor, onEnterChat,
}: {
  overflow: readonly ChatTabModel[];
  alone: boolean;
  needingYouIds: ReadonlySet<string>;
  hintFor: (tab: ChatTabModel) => string | null;
  onEnterChat: (id: string) => void;
}) {
  if (overflow.length === 0) return null;

  const ranked = byAttention(overflow);
  const needingYou = ranked.filter((tab) => needingYouIds.has(tab.id));
  const urgent = needingYou.at(0);
  const needYou = needingYou.length;
  const count = String(overflow.length);
  const chats = overflow.length === 1 ? "chat" : "chats";
  const title = needYou > 0
    ? `More open chats · next needing you ${shortcutText(WORKSPACE_SHORTCUTS.nextNeedingYou)}`
    : "More open chats";

  return (
    <OverflowMenu
      label={`${count} ${alone ? "" : "more "}open ${chats}${needYou > 0 ? `, ${String(needYou)} need you` : ""}`}
      triggerTitle={title}
      triggerClassName="hc-tabs-overflow"
      testId="chat-tabs-overflow"
      trigger={
        <>
          {urgent && (
            <span
              className="chat-attention-dot"
              data-tone={CHAT_ATTENTION[urgent.attention.state].tone ?? "accent"}
              data-attention={urgent.attention.state}
              data-testid="chat-tabs-overflow-dot"
              aria-hidden
            />
          )}
          {alone ? `${count} ${chats}` : `+${count}`}
        </>
      }
      items={ranked.map((tab) => ({
        key: tab.id,
        label: tab.title,
        ariaLabel: chatTabLabel(tab),
        shortcut: hintFor(tab),
        icon: <TabDot tab={tab} />,
        onSelect: () => { onEnterChat(tab.id); },
        testId: "chat-tabs-overflow-item",
      }))}
    />
  );
}
