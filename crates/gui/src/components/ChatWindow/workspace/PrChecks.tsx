import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { GithubPrCheck } from "../../../bindings";
import { isAbsoluteHttpUrl, openExternalUrl } from "../../../utils/openExternalUrl";
import { Button } from "../../atoms/Button";
import { SegmentedControl } from "../../molecules/SegmentedControl";
import { Spinner } from "../../Spinner";
import { ExternalLinkGlyph } from "../GithubPr";
import { CloseGlyph, RefreshGlyph, RerunGlyph, StopGlyph } from "../githubActionGlyphs";
import { CheckGlyph } from "./CheckGlyph";
import { GithubFailureText } from "./PrFailure";
import {
  CHECK_STATUS_ORDER,
  OUTCOME_NOTE,
  checkDuration,
  formatAge,
  jobsInRun,
  formatCountdown,
  type PrCheckCounts,
  type PrCheckView,
  type PrChecksFreshness,
} from "./prChecksView";

export function CheckCounts({ counts }: { counts: PrCheckCounts }) {
  const buckets = CHECK_STATUS_ORDER.filter((status) => counts[status] > 0);
  if (buckets.length === 0) return <span className="pr-check-counts pr-assoc-mute">No checks</span>;
  return (
    <span className="pr-check-counts">
      {buckets.map((status) => (
        <span key={status} className={`pr-check-count is-${status}`}>
          <CheckGlyph status={status} />
          <span className="pr-check-count-n">{counts[status]}</span>
          <span className="pr-check-count-word">
            {status === "passed" && counts.passed === counts.total ? "passed · all checks" : status}
          </span>
        </span>
      ))}
    </span>
  );
}

export function ChecksRefreshLine({
  freshness, now, onRefresh,
}: {
  freshness: PrChecksFreshness;
  now: number;
  onRefresh: () => void;
}) {
  const refreshButton = (label: string) => (
    <Button variant="ghost" size="sm" iconLeft={<RefreshGlyph />} onClick={onRefresh}>
      {label}
    </Button>
  );
  switch (freshness.kind) {
    case "loading":
      return <span className="pr-checks-refresh pr-assoc-mute" role="status"><Spinner className="h-3 w-3" /> Loading checks…</span>;
    case "fresh":
      return (
        <span className="pr-checks-refresh pr-assoc-mute">
          Updated {formatAge(freshness.fetchedAt, now)}
          {freshness.head && (
            <>
              {" · PR head "}
              <code className="pr-checks-sha" title={freshness.head}>{freshness.head.slice(0, 7)}</code>
            </>
          )}
        </span>
      );
    case "refreshing":
      return <span className="pr-checks-refresh pr-assoc-mute" role="status"><Spinner className="h-3 w-3" /> Refreshing from GitHub…</span>;
    case "awaiting_push":
      return (
        <span className="pr-checks-refresh pr-assoc-mute" role="status">
          Waiting for GitHub to pick up <code className="pr-checks-sha">{freshness.head.slice(0, 7)}</code>
          {refreshButton("Refresh")}
        </span>
      );
    case "stale":
      return (
        <span className="pr-checks-refresh pr-assoc-warn" role="status">
          Stale · updated {formatAge(freshness.fetchedAt, now)}
          {refreshButton("Refresh")}
        </span>
      );
    case "failed":
      return (
        <span className="pr-checks-refresh pr-assoc-err">
          <span title={freshness.failure.message}>
            <span role="alert">Couldn’t refresh: <GithubFailureText failure={freshness.failure} />.</span>
            {freshness.fetchedAt !== null && ` Showing last known state from ${formatAge(freshness.fetchedAt, now)}.`}
          </span>
          {refreshButton("Retry now")}
          {freshness.retryAt !== null && <span className="pr-assoc-mute">auto in {formatCountdown(freshness.retryAt, now)}</span>}
        </span>
      );
    default: {
      const unreachable: never = freshness;
      return unreachable;
    }
  }
}

function statusText(view: PrCheckView, now: number): string {
  const duration = checkDuration(view.check, now);
  if (view.cancel?.status === "requested") return "cancelling";
  if (view.status === "queued") return view.rerun?.status === "requested" ? "re-run queued" : "queued";
  if (view.status === "running") return duration ? `running · ${duration}` : "running";
  const note = view.check.outcome ? OUTCOME_NOTE[view.check.outcome] : null;
  return [note, duration].filter(Boolean).join(" · ");
}

function CheckIconButton({
  label, title = label, busy = false, autoFocus, onClick, onKeyDown, children,
}: {
  label: string;
  title?: string;
  busy?: boolean;
  autoFocus?: boolean;
  onClick: () => void;
  onKeyDown?: (event: KeyboardEvent<HTMLButtonElement>) => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className="pr-check-icon"
      aria-label={label}
      title={title}
      aria-disabled={busy || undefined}
      aria-busy={busy || undefined}
      autoFocus={autoFocus}
      onKeyDown={onKeyDown}
      onClick={() => { if (!busy) onClick(); }}
    >
      {busy ? <Spinner className="h-3 w-3" /> : children}
    </button>
  );
}

function RerunControl({ view, onRerun }: { view: PrCheckView; onRerun: (checkId: string) => void }) {
  const { check, rerun, status } = view;
  if (status !== "failed") return null;
  switch (check.rerun) {
    case "allowed": {
      const requesting = rerun?.status === "requesting";
      return (
        <CheckIconButton
          label={`Re-run ${check.name} on GitHub Actions`}
          title={requesting ? "Requesting re-run…" : "Re-run job on GitHub"}
          busy={requesting}
          onClick={() => { onRerun(check.id); }}
        >
          <RerunGlyph />
        </CheckIconButton>
      );
    }
    case "provider":
      return <span className="pr-assoc-mute">Re-runs on {check.provider}</span>;
    case "no_permission":
      return <span className="pr-assoc-mute" title="Re-running jobs needs write access to the repository">No re-run access</span>;
    case "run_in_progress":
      return (
        <span className="pr-assoc-mute" title="GitHub re-runs a job only once the rest of its workflow run has finished">
          Re-run after the run finishes
        </span>
      );
    case "pull_request_closed":
    case "not_applicable":
      return null;
    default: {
      const unreachable: never = check.rerun;
      return unreachable;
    }
  }
}

function CancelConfirmPrompt({
  check, jobs, onConfirming, onCancel,
}: {
  check: GithubPrCheck;
  jobs: number;
  onConfirming: (confirming: boolean) => void;
  onCancel: (checkId: string) => void;
}) {
  const keepOnEscape = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    onConfirming(false);
  };
  return (
    <span className="pr-check-confirm" role="group" aria-label={`Cancel the workflow run of ${check.name}?`} onKeyDown={keepOnEscape}>
      <span className="pr-assoc-mute">Stop {jobs === 1 ? "this job" : `all ${String(jobs)} jobs`} in the run?</span>
      <CheckIconButton
        label={`Confirm: cancel the workflow run of ${check.name} on GitHub Actions`}
        title="Cancel run on GitHub"
        autoFocus
        onClick={() => { onConfirming(false); onCancel(check.id); }}
      >
        <StopGlyph />
      </CheckIconButton>
      <CheckIconButton label="Keep running" onClick={() => { onConfirming(false); }}>
        <CloseGlyph />
      </CheckIconButton>
    </span>
  );
}

function CancelControl({
  view, jobs, confirming, onConfirming, onCancel,
}: {
  view: PrCheckView;
  jobs: number;
  confirming: boolean;
  onConfirming: (confirming: boolean) => void;
  onCancel: (checkId: string) => void;
}) {
  const { check, cancel, status } = view;
  if ((status !== "running" && status !== "queued") || cancel?.status === "requested") return null;
  switch (check.cancel) {
    case "allowed": {
      const requesting = cancel?.status === "requesting";
      if (confirming && !requesting) {
        return <CancelConfirmPrompt check={check} jobs={jobs} onConfirming={onConfirming} onCancel={onCancel} />;
      }
      return (
        <CheckIconButton
          label={`Cancel the workflow run of ${check.name}`}
          title={requesting ? "Cancelling run…" : "Cancel run…"}
          busy={requesting}
          onClick={() => { onConfirming(true); }}
        >
          <StopGlyph />
        </CheckIconButton>
      );
    }
    case "no_permission":
      return <span className="pr-assoc-mute" title="Cancelling runs needs write access to the repository">No cancel access</span>;
    case "provider":
    case "not_applicable":
      return null;
    default: {
      const unreachable: never = check.cancel;
      return unreachable;
    }
  }
}

function CheckDetail({ check }: { check: GithubPrCheck }) {
  if (!check.failedStep && !check.summary) return null;
  return (
    <div className="pr-check-detail">
      {check.failedStep && <div>Failed step <code>{check.failedStep}</code></div>}
      {check.summary && <div>{check.summary}</div>}
    </div>
  );
}

function useKeepFocusInRow() {
  const rowRef = useRef<HTMLLIElement>(null);
  const holdsFocus = useRef(false);
  useLayoutEffect(() => {
    const row = rowRef.current;
    if (!row) return;
    const onFocusIn = () => { holdsFocus.current = true; };
    const onFocusOut = (event: FocusEvent) => {
      const from = event.target as Element;
      const to = event.relatedTarget as Node | null;
      if (to && row.contains(to)) return;
      queueMicrotask(() => { if (from.isConnected) holdsFocus.current = false; });
    };
    row.addEventListener("focusin", onFocusIn);
    row.addEventListener("focusout", onFocusOut);
    return () => { row.removeEventListener("focusin", onFocusIn); row.removeEventListener("focusout", onFocusOut); };
  }, []);
  useLayoutEffect(() => {
    const row = rowRef.current;
    if (!row || !holdsFocus.current) return;
    const active = document.activeElement;
    if (active && active !== document.body) {
      if (!row.contains(active)) holdsFocus.current = false;
      return;
    }
    (row.querySelector<HTMLElement>(".pr-check-actions button") ?? row).focus();
  });
  return rowRef;
}

function CheckRowErrors({ rerun, cancel }: Pick<PrCheckView, "rerun" | "cancel">) {
  return (
    <>
      {rerun?.status === "failed" && (
        <p className="pr-check-rerun-error pr-assoc-err" role="alert">
          Re-run request failed: {rerun.message}. Checks were refreshed; Re-run job is safe to try again if it is still failed.
        </p>
      )}
      {cancel?.status === "failed" && (
        <p className="pr-check-rerun-error pr-assoc-err" role="alert">
          Cancel request failed: {cancel.message}. Checks were refreshed; try again if the run is still going.
        </p>
      )}
    </>
  );
}

function CheckRow({
  view, expanded, onToggle, onRerun, onCancel, runJobs, now,
}: {
  view: PrCheckView;
  expanded: boolean;
  onToggle: () => void;
  onRerun: (checkId: string) => void;
  onCancel: (checkId: string) => void;
  runJobs: number;
  now: number;
}) {
  const { check, status, rerun, cancel } = view;
  const [confirming, setConfirming] = useState(false);
  const expandable = Boolean(check.failedStep || check.summary);
  const detailId = useId();
  const canOpen = isAbsoluteHttpUrl(check.url);
  const host = check.actionsJob ? "GitHub" : check.provider;
  const rowRef = useKeepFocusInRow();
  return (
    <li ref={rowRef} className={`pr-check is-${status}`} data-testid="pr-check-row" tabIndex={-1}>
      <div className="pr-check-row">
        <button
          type="button"
          className="pr-check-toggle"
          aria-expanded={expandable ? expanded : undefined}
          aria-controls={expandable && expanded ? detailId : undefined}
          disabled={!expandable}
          onClick={onToggle}
        >
          <CheckGlyph status={status} />
          <span className="sr-only">{status}: </span>
          <span className="pr-check-name" title={check.name}>{check.name}</span>
          <span className="pr-check-meta">{statusText(view, now)}</span>
        </button>
        <span className="pr-check-actions">
          <RerunControl view={view} onRerun={onRerun} />
          <CancelControl view={view} jobs={runJobs} confirming={confirming} onConfirming={setConfirming} onCancel={onCancel} />
          {canOpen && (
            <CheckIconButton
              label={`Open ${check.name} on ${host}`}
              title={`Open on ${host}`}
              onClick={() => { openExternalUrl(check.url as string); }}
            >
              <ExternalLinkGlyph />
            </CheckIconButton>
          )}
        </span>
      </div>
      <CheckRowErrors rerun={rerun} cancel={cancel} />
      {expandable && expanded && <div id={detailId}><CheckDetail check={check} /></div>}
    </li>
  );
}

export function PrChecksList({
  prNumber, checks, truncated, now, onRerun, onCancel, dense = false,
}: {
  prNumber: number;
  checks: readonly PrCheckView[];
  truncated: boolean;
  now: number;
  onRerun: (checkId: string) => void;
  onCancel: (checkId: string) => void;
  dense?: boolean;
}) {
  const [open, setOpen] = useState<string | null | undefined>(undefined);
  const firstFailed = checks.find((view) => view.status === "failed" && Boolean(view.check.failedStep || view.check.summary));
  const expandedId = open === undefined ? (firstFailed?.check.id ?? null) : open;

  return (
    <>
      {checks.length === 0 ? (
        <p className="pr-assoc-mute">GitHub reports no checks for PR #{prNumber}.</p>
      ) : (
        <ul className={`pr-checks-list${dense ? " is-dense" : ""}`} aria-label={`Checks on PR #${String(prNumber)}`}>
          {checks.map((view) => (
            <CheckRow
              key={view.check.id}
              view={view}
              now={now}
              expanded={expandedId === view.check.id}
              onToggle={() => { setOpen(expandedId === view.check.id ? null : view.check.id); }}
              onRerun={onRerun}
              onCancel={onCancel}
              runJobs={jobsInRun(checks, view.check.actionsRun)}
            />
          ))}
        </ul>
      )}
      {truncated && <p className="pr-assoc-mute">Showing the first 100 checks; open the PR on GitHub for the rest.</p>}
    </>
  );
}

export function PrChecksDrawer({
  id, timeline, ...list
}: { id: string; timeline?: ReactNode } & Omit<Parameters<typeof PrChecksList>[0], "dense">) {
  const [view, setView] = useState<"list" | "timeline">("list");
  const showsTimeline = timeline !== undefined && view === "timeline";
  return (
    <div id={id} className="pr-checks-drawer" data-view={view} data-testid="pr-checks-drawer">
      {timeline !== undefined && list.checks.length > 0 && (
        <SegmentedControl
          ariaLabel="Show checks as" className="pr-checks-view" value={view} onChange={setView}
          options={[{ value: "list", label: "List" }, { value: "timeline", label: "Timeline" }]}
        />
      )}
      {showsTimeline ? timeline : <PrChecksList {...list} />}
    </div>
  );
}
