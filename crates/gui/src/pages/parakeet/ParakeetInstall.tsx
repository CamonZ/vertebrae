import { useLayoutEffect, useRef, useState } from "react";
import type { ParakeetDetails, ParakeetModelSnapshot, ParakeetStatus } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { ModelProgress } from "../../components/settings/ModelProgress";
import { card } from "../../components/settings/settingsStyles";
import { downloadedPercent, formatSize } from "../../components/settings/vertebraeModel/vertebraeModel";

const STATUS_COPY: Record<ParakeetStatus["state"], { label: string; detail: string }> = {
  unavailable: {
    label: "Not available yet",
    detail: "This version of Vertebrae cannot download the speech model yet. Typing works as usual.",
  },
  checking: { label: "Checking this computer", detail: "Looking for an installed model" },
  not_installed: { label: "Not installed", detail: "Nothing is downloaded until you choose to" },
  downloading: { label: "Downloading", detail: "" },
  verifying: { label: "Checking the download", detail: "Comparing the files with their expected checksums" },
  installed: { label: "Installed", detail: "The speech model is ready on this computer" },
  failed: { label: "Download failed", detail: "" },
};

function statusDetail(status: ParakeetStatus): string {
  if (status.state === "failed") return status.reason;
  if (status.state !== "downloading") return STATUS_COPY[status.state].detail;
  const { downloaded_bytes: done, total_bytes: total } = status;
  return `${formatSize(done)} of ${formatSize(total)} · ${String(downloadedPercent(done, total))}%`;
}

function StatusLine({ status }: { status: ParakeetStatus }) {
  const downloading = status.state === "downloading";
  const tone = status.state === "failed" ? "text-[var(--color-err)]" : "text-[var(--color-fg-soft)]";
  const detail = <p className={`mt-1 break-words text-secondary ${tone}`}>{statusDetail(status)}</p>;
  return (
    <div>
      <div role="status">
        <p className="text-content font-medium">{STATUS_COPY[status.state].label}</p>
        {!downloading && detail}
      </div>
      {/* Outside the live region, which would announce every percent. */}
      {downloading && detail}
    </div>
  );
}

/**
 * Keeps keyboard focus in the card when the control that held it is replaced:
 * Download becomes Cancel, Cancel becomes Retry. Waits while `busy`, when the
 * control that comes next is still disabled.
 */
function useFocusWithin(state: ParakeetStatus["state"], busy: boolean) {
  const ref = useRef<HTMLDivElement>(null);
  const held = useRef(false);

  useLayoutEffect(() => {
    const card = ref.current;
    if (busy || !card || !held.current || card.contains(document.activeElement)) return;
    (card.querySelector<HTMLElement>("button:not(:disabled)") ?? card).focus();
  }, [state, busy]);

  return {
    ref,
    tabIndex: -1,
    onFocus: () => { held.current = true; },
    onBlur: () => { held.current = false; },
  };
}

function Agreement({ details, accepted, agreed, onAgree }: {
  details: ParakeetDetails; accepted: boolean; agreed: boolean; onAgree: (agreed: boolean) => void;
}) {
  if (accepted) {
    return <p className="text-content">You accepted this license for this version of the model.</p>;
  }
  return (
    <label className="flex items-start gap-3 text-content leading-6">
      <input type="checkbox" className="mt-1" checked={agreed} onChange={(event) => { onAgree(event.target.checked); }} />
      <span>
        I have read and accept the {details.license_name} license for {details.name} {details.version}.
      </span>
    </label>
  );
}

export function ParakeetInstall({ details, snapshot, busy, error, onDownload, onCancel, onDecline }: {
  details: ParakeetDetails;
  snapshot: ParakeetModelSnapshot;
  busy: boolean;
  error: string | null;
  /** `agreed` when the user has just ticked the agreement. */
  onDownload: (agreed: boolean) => void;
  onCancel: () => void;
  onDecline: () => void;
}) {
  const { status, license_accepted: accepted, actions } = snapshot;
  const [agreed, setAgreed] = useState(false);
  const focus = useFocusWithin(status.state, busy);
  const verb = status.state === "failed" ? "Retry download" : "Download model";

  return (
    <div {...focus} className={`${card} space-y-4`} data-testid="parakeet-install">
      <StatusLine status={status} />
      {status.state === "downloading" && (
        <ModelProgress percent={downloadedPercent(status.downloaded_bytes, status.total_bytes)} label="Speech model download" />
      )}
      {actions.includes("download") && (
        <>
          <Agreement details={details} accepted={accepted} agreed={agreed} onAgree={setAgreed} />
          <div className="flex flex-wrap gap-2">
            <Button variant="primary" disabled={busy || !(accepted || agreed)} onClick={() => { onDownload(!accepted); }}>
              {verb} ({formatSize(details.download_bytes)})
            </Button>
            <Button variant="ghost" onClick={onDecline}>Not now</Button>
          </div>
        </>
      )}
      {actions.includes("cancel") && <Button disabled={busy} onClick={onCancel}>Cancel download</Button>}
      {error && <p role="alert" className="text-secondary text-[var(--color-err)]">{error}</p>}
    </div>
  );
}
