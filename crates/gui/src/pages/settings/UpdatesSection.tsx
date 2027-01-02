import type { ReactNode } from "react";
import { isUnfinished, updateFailure } from "../../appUpdate";
import type { ActiveWork, OfferedUpdate, UpdateProgress, UpdateStatus } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { ModelProgress } from "../../components/settings/ModelProgress";
import { downloadedPercent, formatSize } from "../../components/settings/vertebraeModel/vertebraeModel";
import { useRestartProblem, useUpdateActions, useUpdateStatus } from "../../hooks/useAppUpdate";
import { errorMessage } from "../../query/commandResult";
import type { LocalBackendUpdateState } from "../../stores/localBackendUpdateStore";
import { BackendUpdatesSection } from "./BackendUpdatesSection";
import { KeyValueGrid, UpdateStateMessage } from "./SettingsPrimitives";

const WAITS_FOR: Record<Exclude<ActiveWork, "open_app">, string> = {
  workflow_step: "running workflow steps end",
  chat: "running chats end",
};

function UpdateCard({ label, title, testId, action, children }: {
  label: string; title: string; testId: string; action?: ReactNode; children: ReactNode;
}) {
  return (
    <article className="mt-6 rounded-[var(--radius-lg)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5 sm:p-6" data-testid={testId}>
      <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
        <div>
          <p className="text-secondary text-[var(--color-accent)]" role="status">{label}</p>
          <h3 className="mt-2 font-serif text-2xl lining-nums text-[var(--color-fg)]">{title}</h3>
        </div>
        {action}
      </div>
      <div className="mt-4 space-y-3 text-content leading-6 text-[var(--color-fg-soft)]">{children}</div>
    </article>
  );
}

function OfferCard({ offer, installing, onInstall }: {
  offer: OfferedUpdate; installing: boolean; onInstall: () => void;
}) {
  return (
    <UpdateCard
      label="Update available" title={`Vertebrae ${offer.version}`} testId="settings-update-available"
      action={<Button variant="primary" onClick={onInstall} disabled={installing} data-testid="settings-install-update">{installing ? "Starting…" : "Install update"}</Button>}
    >
      <p>
        Build <span className="font-mono">{offer.build}</span>, {formatSize(offer.download_bytes)} to download.
      </p>
      <p>
        It is installed once no chat or workflow step is running. Vertebrae stays open meanwhile and restarts by itself at the end. Open tabs and unsent drafts are kept.
      </p>
    </UpdateCard>
  );
}

function WaitingCard({ version, reason }: { version: string; reason: ActiveWork }) {
  const problem = useRestartProblem();
  if (reason !== "open_app") {
    return (
      <UpdateCard label="Waiting to install" title={`Vertebrae ${version}`} testId="settings-update-waiting">
        <p>The update is downloaded and continues once {WAITS_FOR[reason]}.</p>
      </UpdateCard>
    );
  }
  return (
    <UpdateCard label="Restarting" title={`Vertebrae ${version}`} testId="settings-update-restarting">
      <p>The update is installed. Vertebrae closes and opens again once your open tabs and unsent drafts are saved.</p>
      {problem && <UpdateStateMessage intent="alert" testId="settings-update-restart-failed">{errorMessage(problem).replace(/\.?$/, ".")} Vertebrae tries again by itself.</UpdateStateMessage>}
    </UpdateCard>
  );
}

function ProgressCard({ progress }: { progress: UpdateProgress }) {
  switch (progress.state) {
    case "downloading": {
      const { received_bytes: received, total_bytes: total, version } = progress;
      return (
        <UpdateCard label="Downloading" title={`Vertebrae ${version}`} testId="settings-update-downloading">
          <ModelProgress percent={downloadedPercent(received, total)} label="Update download" />
          <p>{formatSize(received)} of {formatSize(total)}. You can keep working.</p>
        </UpdateCard>
      );
    }
    case "waiting":
      return <WaitingCard version={progress.version} reason={progress.reason} />;
    case "installing":
      return (
        <UpdateCard label="Installing" title={`Vertebrae ${progress.version}`} testId="settings-update-installing">
          <p>New chats and workflow steps wait until the update is done. Then Vertebrae restarts by itself.</p>
        </UpdateCard>
      );
    case "failed":
    case "rolled_back":
    case "held":
    case "none":
    case "installed":
      return null;
  }
}

function UpdateDetails({ status }: { status: UpdateStatus }) {
  const { install } = useUpdateActions();
  if (status.disabled) {
    return <UpdateStateMessage intent="status" testId="settings-updates-disabled">Vertebrae cannot update itself here. {status.disabled}.</UpdateStateMessage>;
  }

  const unfinished = isUnfinished(status.progress);
  const offer = unfinished ? null : status.available;
  const failure = updateFailure(status);
  const upToDate = ![offer, status.check_error, failure, unfinished].some(Boolean);
  return (
    <>
      {status.check_error && <UpdateStateMessage intent="alert" testId="settings-update-check-failed">Could not look for a newer version: {status.check_error}.</UpdateStateMessage>}
      {failure && <UpdateStateMessage intent="alert" testId="settings-update-failed">{failure}</UpdateStateMessage>}
      {install.error && <UpdateStateMessage intent="alert" testId="settings-update-action-failed">{errorMessage(install.error).replace(/\.?$/, ".")}</UpdateStateMessage>}
      <ProgressCard progress={status.progress} />
      {offer && <OfferCard offer={offer} installing={install.isPending} onInstall={() => { install.mutate(offer); }} />}
      {upToDate && <UpdateStateMessage intent="status" testId="settings-updates-current">Vertebrae is up to date.</UpdateStateMessage>}
    </>
  );
}

function DaemonProblem({ problem, status }: { problem: Error; status: UpdateStatus | undefined }) {
  if (status?.progress.state === "installing") {
    return <UpdateStateMessage intent="status" testId="settings-updates-replacing">The Vertebrae daemon does not answer while it is replaced.</UpdateStateMessage>;
  }
  return <UpdateStateMessage intent="alert" testId="settings-updates-unavailable">The Vertebrae daemon did not answer, so this may be out of date: {errorMessage(problem)}</UpdateStateMessage>;
}

function AppUpdates() {
  const { data: status, error } = useUpdateStatus();
  const { check } = useUpdateActions();
  const problem = error ?? check.error;
  return (
    <section data-testid="settings-app-updates" aria-labelledby="settings-app-updates-heading">
      <div className="flex items-center justify-between gap-4">
        <h2 id="settings-app-updates-heading" data-settings-anchor className="font-serif text-2xl text-[var(--color-fg)]">Vertebrae</h2>
        <Button variant="secondary" onClick={() => { check.mutate(); }} disabled={check.isPending || Boolean(status?.disabled)} data-testid="settings-check-for-update">
          {check.isPending ? "Checking…" : "Check for updates"}
        </Button>
      </div>
      {status && (
        <KeyValueGrid
          testId="settings-app-current"
          className="mt-5 grid gap-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2"
          items={[
            { label: "Installed version", value: status.version, mono: true, breakAll: true },
            { label: "Build", value: status.build, mono: true, breakAll: true },
          ]}
        />
      )}
      {problem && <DaemonProblem problem={problem} status={status} />}
      {status && <UpdateDetails status={status} />}
      {!status && !problem && <UpdateStateMessage intent="status" testId="settings-updates-loading">Asking the daemon for the installed version…</UpdateStateMessage>}
    </section>
  );
}

export function UpdatesSection({ backend, onReviewBackend, onAdoptBackend, onCheckBackend }: {
  backend: LocalBackendUpdateState; onReviewBackend: () => void; onAdoptBackend: () => void; onCheckBackend: () => void;
}) {
  return (
    <div className="mt-8 space-y-8" data-testid="settings-updates">
      <AppUpdates />
      <BackendUpdatesSection state={backend} onReview={onReviewBackend} onAdopt={onAdoptBackend} onCheckAgain={onCheckBackend} />
    </div>
  );
}
