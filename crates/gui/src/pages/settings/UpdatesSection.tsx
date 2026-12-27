import { Button } from "../../components/atoms/Button";
import { Select } from "../../components/atoms/Select";
import {
  GUI_UPDATE_CHANNEL,
  GUI_UPDATE_CHANNELS,
  selectGuiUpdateChannel,
  type GuiUpdateApplyState,
  type GuiUpdateChannel,
  type GuiUpdateInfo,
  type GuiUpdateState,
} from "../../stores/guiUpdateStore";
import { relaunchGuiApplication } from "../../update";
import { BackendUpdatesSection } from "./BackendUpdatesSection";
import { KeyValueGrid, SettingRow, UpdateStateMessage } from "./SettingsPrimitives";
import {
  channelLabel,
  channelStateFor,
  componentRow,
  hasAvailableUpdate,
  NOT_PROVIDED,
  publicationDate,
  releaseNotes,
  UPDATE_COMPONENTS,
} from "./updateHelpers";

function UpdateChannelSelector({ state }: { state: GuiUpdateState }) {
  const selected = state.selectedChannel;
  const selectedState = channelStateFor(state, selected);
  return (
    <div className="mt-8 border-y border-[var(--color-line)]" data-testid="settings-update-channel-selector">
      <SettingRow label="Update channel" description="Choose which signed release stream Vertebrae should show. A channel is selectable only when its release metadata can be verified.">
        <Select
          aria-label="Update channel" data-testid="settings-update-channel" value={selected}
          onChange={(e) => { selectGuiUpdateChannel(e.target.value as GuiUpdateChannel); }}
          options={GUI_UPDATE_CHANNELS.map((c) => {
            const cs = channelStateFor(state, c);
            return { value: c, label: cs.available ? channelLabel(c) : `${channelLabel(c)} (unavailable)`, disabled: !cs.available };
          })}
        />
        {!selectedState.available && selectedState.error && (
          <p className="mt-2 text-secondary text-[var(--color-warn)]" data-testid="settings-update-channel-unavailable" role="status">
            {channelLabel(selected)} is unavailable: {selectedState.error}
          </p>
        )}
      </SettingRow>
    </div>
  );
}

function updateApplyMessage(
  failed: boolean,
  recoveryAction: string | null,
): string {
  if (recoveryAction) return recoveryAction;
  return failed
    ? "The previous active components were preserved. You can retry after correcting the release."
    : "The approved release was applied.";
}

function UpdateApplyResult({ status, result }: {
  status: "success" | "partial_failure" | "retryable_failure";
  result: Extract<GuiUpdateApplyState, { status: "success" }>["result"];
}) {
  const failed = status !== "success";
  const relaunchAvailable = !failed && result.state === "deferred_relaunch" && !result.restart_forced;
  const testId = status === "retryable_failure" ? "settings-update-retry" : status === "partial_failure" ? "settings-update-partial-failure" : "settings-update-result";
  return (
    <section className="mt-8 rounded-[var(--radius-md)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5" data-testid={testId} role={failed ? "alert" : "status"}>
      <p className="t-label text-[var(--color-fg-mute)]">{failed ? "Update needs attention" : "Update complete"}</p>
      <p className="mt-2 text-content leading-6 text-[var(--color-fg-soft)]">
        {updateApplyMessage(failed, result.recovery_action)}
      </p>
      <ul className="mt-4 divide-y divide-[var(--color-line)] rounded-[var(--radius-md)] border border-[var(--color-line)]" data-testid="settings-update-progress">
        {result.progress.map((c) => (
          <li className="flex items-center justify-between gap-3 px-3 py-2 text-secondary" key={c.component}>
            <span className="font-mono text-[var(--color-fg)]">{c.component}</span>
            <span className="text-right text-[var(--color-fg-mute)]">{c.state.replace(/_/g, " ")} — {c.message}</span>
          </li>
        ))}
      </ul>
      {relaunchAvailable && (
        <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-[var(--color-line)] pt-4">
          <span className="text-secondary text-[var(--color-fg-mute)]">The new GUI will take effect after a relaunch.</span>
          <Button variant="secondary" data-testid="settings-update-relaunch" onClick={() => { void relaunchGuiApplication(); }}>Relaunch GUI</Button>
        </div>
      )}
    </section>
  );
}

function UpdateApplyStatus({ apply }: { apply: GuiUpdateApplyState }) {
  switch (apply.status) {
    case "idle": return null;
    case "applying": return <UpdateStateMessage intent="status" testId="settings-update-applying">Applying the approved signed release. Components are being downloaded, verified, and activated in order…</UpdateStateMessage>;
    case "error": return <UpdateStateMessage intent="alert" testId="settings-update-apply-error">The update could not be applied: {apply.message}</UpdateStateMessage>;
    case "success":
    case "partial_failure":
    case "retryable_failure": return <UpdateApplyResult status={apply.status} result={apply.result} />;
  }
}

function UpdateComponents({ update }: { update: GuiUpdateInfo }) {
  return (
    <section className="mt-7 border-t border-[var(--color-line)] pt-5" aria-labelledby="settings-update-components-heading" data-testid="settings-update-components">
      <div className="flex items-baseline justify-between gap-3">
        <h3 id="settings-update-components-heading" className="t-label text-[var(--color-fg-mute)]">Components</h3>
        <span className="text-secondary text-[var(--color-fg-mute)]">Current → target</span>
      </div>
      <ul className="mt-3 divide-y divide-[var(--color-line)] rounded-[var(--radius-md)] border border-[var(--color-line)]">
        {UPDATE_COMPONENTS.map((item) => {
          const row = componentRow(update, item);
          return (
            <li key={item.key} className="grid gap-2 px-4 py-3 sm:grid-cols-[minmax(0,1fr)_auto_auto] sm:items-center sm:gap-5" data-testid={`settings-update-component-${item.key}`}>
              <span className="font-medium text-[var(--color-fg)]">{item.label}</span>
              <span className="font-mono text-secondary text-[var(--color-fg-soft)]">{row.currentVersion} → {row.targetVersion}</span>
              <span className="text-secondary text-[var(--color-fg-mute)]">{row.status}</span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function FrontendEmptyState({ state }: { state: GuiUpdateState }) {
  if (state.checking || state.status === "checking") return <UpdateStateMessage intent="status" testId="settings-updates-loading">Checking for signed updates…</UpdateStateMessage>;
  if (state.status === "error") return <UpdateStateMessage intent="alert" testId="settings-updates-failed">The update check failed.</UpdateStateMessage>;
  if (state.status === "unavailable" || state.status === "idle") return <UpdateStateMessage intent="status" testId="settings-updates-unavailable">Signed update information is not available yet.</UpdateStateMessage>;
  return <UpdateStateMessage intent="status" testId="settings-updates-current">Frontend is up to date. No verified release is available.</UpdateStateMessage>;
}

function FrontendReleaseCard({ update, stale, checking, onReview }: {
  update: GuiUpdateInfo; stale: boolean; checking: boolean; onReview: () => void;
}) {
  return (
    <div className="mt-6" data-testid="settings-updates-available">
      {stale && <p className="mb-4 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]" data-testid="settings-updates-stale" role="status">The last check failed. Showing the last verified release.</p>}
      {checking && <p className="mb-4 text-secondary text-[var(--color-fg-mute)]" data-testid="settings-updates-checking" role="status">Checking for a newer signed release…</p>}
      <article className="rounded-[var(--radius-lg)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5 sm:p-6" data-testid="settings-update-card">
        <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
          <div>
            <p className="t-label text-[var(--color-accent)]">Frontend release available</p>
            <h3 className="mt-2 font-serif text-2xl text-[var(--color-fg)]">Vertebrae {update.version}</h3>
          </div>
          <Button variant="primary" onClick={onReview} data-testid="settings-review-update">Review update</Button>
        </div>
        <KeyValueGrid
          className="mt-6 grid gap-4 border-y border-[var(--color-line)] py-4 sm:grid-cols-4"
          items={[
            { label: "Channel", value: update.channel ?? GUI_UPDATE_CHANNEL },
            { label: "Version", value: update.version, mono: true },
            { label: "Build", value: update.build ?? NOT_PROVIDED, mono: true },
            { label: "Published", value: publicationDate(update) ?? NOT_PROVIDED },
          ]}
        />
        <section className="border-t border-[var(--color-line)] pt-5" aria-labelledby="settings-release-notes-heading" data-testid="settings-release-notes">
          <h3 id="settings-release-notes-heading" className="t-label text-[var(--color-fg-mute)]">Release notes</h3>
          <p className="mt-3 whitespace-pre-wrap text-content leading-6 text-[var(--color-fg-soft)]">
            {releaseNotes(update) ?? "No release notes were provided for this release."}
          </p>
        </section>
        <UpdateComponents update={update} />
      </article>
    </div>
  );
}

export function UpdatesSection({ state, onReview, onReviewBackend, onAdoptBackend, onCheckBackend }: {
  state: GuiUpdateState; onReview: () => void; onReviewBackend: () => void; onAdoptBackend: () => void; onCheckBackend: () => void;
}) {
  const showRelease = state.available !== null && hasAvailableUpdate(state);
  const stale = state.status === "error" || state.status === "stale";
  return (
    <>
      <UpdateChannelSelector state={state} />
      <div className="mt-8 space-y-8" data-testid="settings-updates">
        <section data-testid="settings-frontend-updates" aria-labelledby="settings-frontend-updates-heading">
          <h2 id="settings-frontend-updates-heading" data-settings-anchor className="font-serif text-2xl text-[var(--color-fg)]">Frontend</h2>
          <KeyValueGrid
            testId="settings-frontend-current"
            className="mt-5 grid gap-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2"
            items={[
              { label: "Current version", value: state.currentVersion ?? NOT_PROVIDED, mono: true },
              { label: "Channel", value: channelLabel(state.selectedChannel) },
            ]}
          />
          {state.apply.status !== "idle" && <UpdateApplyStatus apply={state.apply} />}
          {showRelease && state.available ? (
            <FrontendReleaseCard update={state.available} stale={stale} checking={state.checking} onReview={onReview} />
          ) : (
            <FrontendEmptyState state={state} />
          )}
        </section>
        <BackendUpdatesSection state={state} onReview={onReviewBackend} onAdopt={onAdoptBackend} onCheckAgain={onCheckBackend} />
      </div>
    </>
  );
}
