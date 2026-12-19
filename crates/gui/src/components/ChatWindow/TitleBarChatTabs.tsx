import { useMemo } from "react";
import { useChatPaneManagement } from "../../hooks/useChatPaneManagement";
import { useChatStore } from "../../stores/chatStore";
import { applyChatIntent, openFreshChat, useChatPageShown } from "../../utils/chatVisibility";
import { ChatTabStrip } from "./ChatTabStrip";
import { chatsNeedingYou, useChatTabs } from "./useChatTabs";

export function TitleBarChatTabs() {
  const order = useChatStore((s) => s.paneLayout.order);
  const panelOpen = useChatStore((s) => s.panelOpen);
  const focusPane = useChatStore((s) => s.focusPane);
  const moveChatBefore = useChatStore((s) => s.moveChatBefore);
  const chatPageShown = useChatPageShown();

  const tabs = useChatTabs(order);
  const needingYou = useMemo(() => chatsNeedingYou(tabs), [tabs]);
  const panes = useChatPaneManagement({ needingYou });

  const enterChat = (paneId: string) => {
    panes.activatePane(paneId);
    applyChatIntent("reveal-chat");
  };

  const enterNextNeedingYou = () => {
    if (panes.focusNeedingYou(1)) applyChatIntent("reveal-chat");
  };

  return (
    <ChatTabStrip
      tabs={tabs}
      activeId={panes.shownPane?.id ?? null}
      needingYou={needingYou}
      panelShown={panelOpen}
      allTabs={chatPageShown}
      onSelect={focusPane}
      onEnterChat={enterChat}
      onClose={panes.closePane}
      onMoveBefore={moveChatBefore}
      onFreshChat={() => void openFreshChat()}
      onNextNeedingYou={enterNextNeedingYou}
    />
  );
}
