import type { ReactNode } from "react";
import { isUnfinished } from "../../appUpdate";
import type { ActiveWork, OfferedUpdate, UpdateProgress, UpdateStatus } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { ModelProgress } from "../../components/settings/ModelProgress";
import { downloadedPercent, formatSize } from "../../components/settings/vertebraeModel/vertebraeModel";
import { useRestartForUpdate, useUpdateActions, useUpdateStatus } from "../../hooks/useAppUpdate";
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
        It is installed once no chat or workflow step is running. You choose when Vertebrae restarts, and open tabs and unsent drafts are kept.
      </p>
    </UpdateCard>
  );
}

function WaitingCard({ version, reason, restarting, onRestart }: {
  version: string; reason: ActiveWork; restarting: boolean; onRestart: () => void;
}) {
  if (reason !== "open_app") {
    return (
      <UpdateCard label="Waiting to install" title={`Vertebrae ${version}`} testId="settings-update-waiting">
        <p>The update is downloaded and continues once {WAITS_FOR[reason]}.</p>
      </UpdateCard>
    );
  }
  return (
    <UpdateCard
      label="Ready to install" title={`Vertebrae ${version}`} testId="settings-update-ready"
      action={<Button variant="primary" onClick={onRestart} disabled={restarting} data-testid="settings-restart-for-update">{restarting ? "Restarting…" : "Restart to update"}</Button>}
    >
      <p>Vertebrae closes, is updated, and opens again. Open tabs and unsent drafts are saved first.</p>
    </UpdateCard>
  );
}

function ProgressCard({ progress, restarting, onRestart }: {
  progress: UpdateProgress; restarting: boolean; onRestart: () => void;
}) {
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
      return <WaitingCard version={progress.version} reason={progress.reason} restarting={restarting} onRestart={onRestart} />;
    case "installing":
      return (
        <UpdateCard label="Installing" title={`Vertebrae ${progress.version}`} testId="settings-update-installing">
          <p>New chats and workflow steps wait until the update is done.</p>
        </UpdateCard>
      );
    case "failed":
      return <UpdateStateMessage intent="alert" testId="settings-update-failed">The update to {progress.version} failed, and nothing was installed: {progress.reason}.</UpdateStateMessage>;
    case "rolled_back":
      return <UpdateStateMessage intent="alert" testId="settings-update-rolled-back">The update to {progress.version} failed, and the previous version was restored: {progress.reason}.</UpdateStateMessage>;
    case "held":
      return <UpdateStateMessage intent="alert" testId="settings-update-held">Vertebrae {progress.version} is installed, but did not prove to work: {progress.reason}.</UpdateStateMessage>;
    case "none":
    case "installed":
      return null;
  }
}

function UpdateDetails({ status }: { status: UpdateStatus }) {
  const { install } = useUpdateActions();
  const restart = useRestartForUpdate(status);
  if (status.disabled) {
    return <UpdateStateMessage intent="status" testId="settings-updates-disabled">Vertebrae cannot update itself here. {status.disabled}.</UpdateStateMessage>;
  }

  const offer = isUnfinished(status.progress) ? null : status.available;
  const upToDate = !offer && !status.check_error && ["none", "installed"].includes(status.progress.state);
  const actionError = install.error ?? restart.error;
  return (
    <>
      {status.check_error && <UpdateStateMessage intent="alert" testId="settings-update-check-failed">Could not look for a newer version: {status.check_error}.</UpdateStateMessage>}
      {actionError && <UpdateStateMessage intent="alert" testId="settings-update-action-failed">{errorMessage(actionError).replace(/\.?$/, ".")}</UpdateStateMessage>}
      <ProgressCard progress={status.progress} restarting={restart.isPending} onRestart={() => { restart.mutate(); }} />
      {offer && <OfferCard offer={offer} installing={install.isPending} onInstall={() => { install.mutate(offer); }} />}
      {upToDate && <UpdateStateMessage intent="status" testId="settings-updates-current">Vertebrae is up to date.</UpdateStateMessage>}
    </>
  );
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
      {problem && <UpdateStateMessage intent="alert" testId="settings-updates-unavailable">The Vertebrae daemon did not answer, so this may be out of date: {errorMessage(problem)}</UpdateStateMessage>}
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
