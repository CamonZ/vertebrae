import {
  daemonBannerInfo,
  type DaemonConnectionState,
} from "../chat/daemonConnectionState";

export interface DaemonConnectionBannerProps {
  state: DaemonConnectionState;
  onRetry?: () => void;
}

export function DaemonConnectionBanner({
  state,
  onRetry,
}: DaemonConnectionBannerProps) {
  const info = daemonBannerInfo(state);
  if (!info) return null;

  const isError = info.severity === "error";

  return (
    <div
      role="alert"
      data-testid="daemon-connection-banner"
      data-daemon-state={state.kind}
      className={
        isError
          ? "flex items-center justify-between gap-3 border-b border-red-500/30 bg-red-500/10 px-3 py-2 text-red-200"
          : "flex items-center justify-between gap-3 border-b border-amber-500/30 bg-amber-500/10 px-3 py-2 text-amber-200"
      }
    >
      <div className="min-w-0 flex-1">
        <span className="font-medium">{info.title}: </span>
        <span className="opacity-90">{info.detail}</span>
      </div>
      {info.canRetry && onRetry && (
        <button
          type="button"
          onClick={onRetry}
          data-testid="daemon-connection-retry"
          className="shrink-0 rounded-[var(--radius-md)] border border-current/30 px-2 py-0.5 font-medium hover:bg-current/10"
        >
          {info.actionLabel}
        </button>
      )}
    </div>
  );
}
