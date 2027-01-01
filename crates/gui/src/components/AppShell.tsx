import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { startPaneFocus } from "../panes/paneFocus";
import { closeActiveChatPane } from "../hooks/useChatPaneManagement";
import { useDaemonConnectionState } from "../hooks/useDaemonConnectionState";
import { useWindowGlass } from "../hooks/useWindowGlass";
import { listenUntilDisposed } from "../stores/projectSelection";
import { openFreshChat } from "../utils/chatVisibility";
import type { ReactNode } from "react";
import { Sidebar } from "./Sidebar";
import { Header } from "./Header";
import { DaemonConnectionBanner } from "./DaemonConnectionBanner";
import { ContentArea } from "./ContentArea";
import { ChatWindowManager, FloatingChatLauncher } from "./ChatWindow";
import { NotificationsPanel } from "./Notifications";
import { GlobalEntityPanelHost } from "./GlobalEntityPanelHost";
import { CommandPalette } from "./CommandPalette";

interface AppShellProps {
  children: ReactNode;
}

export function AppShell({ children }: AppShellProps) {
  const { state: daemonConnectionState, reconnect: reconnectDaemon } =
    useDaemonConnectionState();

  useWindowGlass();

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
    <div className="app-window flex h-screen w-screen flex-col overflow-hidden">
      <Header />
      <DaemonConnectionBanner
        state={daemonConnectionState}
        onRetry={() => {
          void reconnectDaemon();
        }}
      />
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
