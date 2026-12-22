import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { startPaneFocus } from "../panes/paneFocus";
import { closeActiveChatPane } from "../hooks/useChatPaneManagement";
import { listenUntilDisposed } from "../stores/projectSelection";
import { openFreshChat } from "../utils/chatVisibility";
import type { ReactNode } from "react";
import { Sidebar } from "./Sidebar";
import { Header } from "./Header";
import { ContentArea } from "./ContentArea";
import { ChatWindowManager, FloatingChatLauncher } from "./ChatWindow";
import { NotificationsPanel } from "./Notifications";
import { GlobalEntityPanelHost } from "./GlobalEntityPanelHost";
import { CommandPalette } from "./CommandPalette";

interface AppShellProps {
  children: ReactNode;
}

export function AppShell({ children }: AppShellProps) {
  useEffect(() => {
    if (!isTauri()) return;
    return listenUntilDisposed<"open" | "close">(
      { listen: (handler) => listen("conversation-tab-action", handler) },
      ({ payload }) => {
        if (payload === "open") void openFreshChat();
        if (payload === "close") closeActiveChatPane();
      }
    );
  }, []);

  useEffect(startPaneFocus, []);

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-[var(--surface-chrome)]">
      <Header />
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <Sidebar />
        <div className="flex min-w-0 flex-1 overflow-hidden">
          <ContentArea>{children}</ContentArea>
        </div>
      </div>
      <ChatWindowManager />
      <FloatingChatLauncher />
      <NotificationsPanel />
      <GlobalEntityPanelHost />
      <CommandPalette />
    </div>
  );
}
