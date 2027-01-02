export type DaemonConnectionState =
  | { kind: "connected"; epoch: number }
  | { kind: "reconnecting"; attempt: number }
  | { kind: "version_mismatch"; guiVersion: string; daemonVersion: string }
  | { kind: "unavailable"; reason: string };

export interface DaemonBannerInfo {
  severity: "warning" | "error";
  title: string;
  detail: string;
  actionLabel: string;
  canRetry: boolean;
}

export function isDaemonConnected(state: DaemonConnectionState): boolean {
  return state.kind === "connected";
}

export function canSendChatCommands(state: DaemonConnectionState): boolean {
  return state.kind === "connected";
}

export function daemonBannerInfo(state: DaemonConnectionState): DaemonBannerInfo | null {
  switch (state.kind) {
    case "connected":
      return null;
    case "reconnecting":
      return {
        severity: "warning",
        title: "Reconnecting to Vertebrae daemon",
        detail:
          state.attempt > 0
            ? `Attempting to restore local chat connection (attempt ${String(state.attempt)}). Active sessions keep running in vtb-daemon.`
            : "Connecting to vtb-daemon. Active sessions keep running in the background.",
        actionLabel: "Retry now",
        canRetry: true,
      };
    case "version_mismatch":
      return {
        severity: "error",
        title: "Vertebrae daemon version mismatch",
        detail: `GUI (${state.guiVersion}) and daemon (${state.daemonVersion}) are out of sync. Install the update in Settings > Updates; the GUI will not fall back to an embedded writer.`,
        actionLabel: "Recheck connection",
        canRetry: true,
      };
    case "unavailable":
      return {
        severity: "error",
        title: "Vertebrae daemon unavailable",
        detail: `${state.reason}. Start or refresh vtb-daemon to resume local chat.`,
        actionLabel: "Retry connection",
        canRetry: true,
      };
  }
}
