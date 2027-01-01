import { Button } from "../../components/atoms/Button";
import type {
  BackendManagement,
  LocalBackendAdoptionState,
  LocalBackendUpdateApplyState,
  LocalBackendUpdateInfo,
  LocalBackendUpdateState,
} from "../../stores/localBackendUpdateStore";
import { KeyValueGrid, UpdateStateMessage } from "./SettingsPrimitives";
import { backendImageTimestamp, channelLabel, imageDigest, NOT_PROVIDED } from "./updateHelpers";

function LocalBackendUpdateApplyStatus({ apply }: { apply: LocalBackendUpdateApplyState }) {
  switch (apply.status) {
    case "idle": return null;
    case "applying": return <UpdateStateMessage intent="status" testId="settings-local-backend-update-applying">Applying the approved local backend update. Existing backend data will be preserved.</UpdateStateMessage>;
    case "error": return <UpdateStateMessage intent="alert" testId="settings-local-backend-update-error">The local backend update could not be applied: {apply.message}</UpdateStateMessage>;
    case "success": return <UpdateStateMessage intent="status" testId="settings-local-backend-update-result">The local backend was updated to {apply.result.version} ({apply.result.build}).</UpdateStateMessage>;
  }
}

function LocalBackendAdoptionStatus({ adoption }: { adoption: LocalBackendAdoptionState }) {
  switch (adoption.status) {
    case "idle": return null;
    case "adopting":
      return (
        <UpdateStateMessage intent="status" testId="settings-local-backend-adoption-progress" busy>
          <span className="inline-flex items-center gap-2">
            <span className="inline-block h-3 w-3 animate-spin rounded-full border-2 border-current border-t-transparent" aria-hidden="true" />
            {adoption.message ?? "Adopting the existing local backend. Its PostgreSQL 17 volume and account/token will be preserved while the backend container is reconciled…"}
          </span>
        </UpdateStateMessage>
      );
    case "error": return <UpdateStateMessage intent="alert" testId="settings-local-backend-adoption-error">Backend adoption failed: {adoption.message}</UpdateStateMessage>;
    case "success": return <UpdateStateMessage intent="status" testId="settings-local-backend-adoption-result">{adoption.message}</UpdateStateMessage>;
  }
}

function adoptButtonLabel(adoption: LocalBackendAdoptionState, canRetry: boolean): string {
  if (adoption.status === "adopting") return "Adopting…";
  if (adoption.status !== "error") return "Adopt existing backend";
  return canRetry ? "Retry adoption" : "Adoption needs attention";
}

function LocalBackendAdoptionSection({ message, adoption, onAdopt }: {
  message: string | null; adoption: LocalBackendAdoptionState; onAdopt: () => void;
}) {
  const canRetry = adoption.status !== "error" || adoption.retryable;
  return (
    <article className="mt-7 rounded-[var(--radius-lg)] border border-[var(--color-warn)]/40 bg-[var(--color-warn-wash)] p-5 sm:p-6" data-testid="settings-local-backend-adoption">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
        <div>
          <p className="t-label text-[var(--color-warn)]">Existing local backend detected</p>
          <h3 className="mt-2 font-serif text-2xl text-[var(--color-fg)]">Adopt this backend in Vertebrae</h3>
        </div>
        <Button variant="primary" onClick={onAdopt} disabled={adoption.status === "adopting" || !canRetry} data-testid="settings-adopt-local-backend">
          {adoptButtonLabel(adoption, canRetry)}
        </Button>
      </div>
      <div className="mt-5 space-y-2 text-content leading-6 text-[var(--color-fg-soft)]">
        <p>Adoption preserves the existing PostgreSQL 17 volume, database account, and configured API token. It may reconcile the backend container so Vertebrae can manage the existing service.</p>
        {message && <p>{message}</p>}
      </div>
      <LocalBackendAdoptionStatus adoption={adoption} />
    </article>
  );
}

function BackendCurrentDetails({ state: b }: { state: LocalBackendUpdateState }) {
  return (
    <KeyValueGrid
      testId="settings-backend-current"
      className="mt-5 grid gap-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-4"
      items={[
        { label: "Current version", value: b.currentVersion ?? NOT_PROVIDED, mono: true, breakAll: true },
        { label: "Image", value: b.currentImageRef ? imageDigest(b.currentImageRef) : NOT_PROVIDED, mono: true, breakAll: true },
        { label: "Build", value: b.currentBuild ?? NOT_PROVIDED, mono: true, breakAll: true },
        { label: "Published", value: backendImageTimestamp(b.currentImageCreatedAt), mono: true, breakAll: true },
      ]}
    />
  );
}

function LocalBackendUpdateCard({ update, onReview }: { update: LocalBackendUpdateInfo; onReview: () => void }) {
  return (
    <article className="mt-7 rounded-[var(--radius-lg)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5 sm:p-6" data-testid="settings-local-backend-update-card">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
        <div>
          <p className="t-label text-[var(--color-accent)]">Local backend update available</p>
          <h2 className="mt-2 font-serif text-2xl text-[var(--color-fg)]">Backend {update.version}</h2>
        </div>
        <Button variant="primary" onClick={onReview} data-testid="settings-review-local-backend-update">Review backend update</Button>
      </div>
      <KeyValueGrid
        className="mt-6 grid gap-4 border-y border-[var(--color-line)] py-4 sm:grid-cols-4"
        items={[
          { label: "Channel", value: channelLabel(update.channel) },
          { label: "Current image", value: imageDigest(update.currentImageRef), mono: true, breakAll: true },
          { label: "Build", value: update.build, mono: true, breakAll: true },
          { label: "Current published", value: backendImageTimestamp(update.currentImageCreatedAt), mono: true, breakAll: true },
          { label: "Target published", value: backendImageTimestamp(update.generatedAt), mono: true, breakAll: true },
        ]}
      />
    </article>
  );
}

function ManagedLocalBackendContent({ state, onReview }: { state: LocalBackendUpdateState; onReview: () => void }) {
  return (
    <>
      <BackendCurrentDetails state={state} />
      <LocalBackendAdoptionStatus adoption={state.adoption} />
      {state.apply.status !== "idle" && <LocalBackendUpdateApplyStatus apply={state.apply} />}
      {state.error && <UpdateStateMessage intent="alert" testId="settings-local-backend-updates-failed">The local backend update check failed: {state.error}</UpdateStateMessage>}
      {state.update ? (
        <LocalBackendUpdateCard update={state.update} onReview={onReview} />
      ) : state.apply.status === "idle" && !state.error ? (
        <UpdateStateMessage intent="status" testId="settings-backend-current-status">The local backend is up to date.</UpdateStateMessage>
      ) : null}
    </>
  );
}

function BackendBody({ management, state, onReview, onAdopt, onCheckAgain }: {
  management: BackendManagement; state: LocalBackendUpdateState; onReview: () => void; onAdopt: () => void; onCheckAgain: () => void;
}) {
  switch (management) {
    case "external":
      return (
        <>
          <BackendCurrentDetails state={state} />
          <UpdateStateMessage intent="status" testId="settings-backend-external">
            This backend is managed externally, so the app cannot update it automatically.
          </UpdateStateMessage>
        </>
      );
    case "adoptable_legacy":
      return <LocalBackendAdoptionSection message={state.adoptionMessage} adoption={state.adoption} onAdopt={onAdopt} />;
    case "adoption_recovery_required":
      return (
        <UpdateStateMessage intent="alert" testId="settings-local-backend-adoption-recovery">
          <p className="font-medium">Local backend adoption needs recovery.</p>
          <p className="mt-2 leading-6">
            {state.diagnostic?.message ?? "The existing backend could not be adopted safely. Resolve the reported condition and check again."}
          </p>
          <Button className="mt-4" variant="secondary" onClick={onCheckAgain} disabled={state.checking} data-testid="settings-local-backend-check-again">
            {state.checking ? "Checking…" : "Check again"}
          </Button>
        </UpdateStateMessage>
      );
    case "managed_local": return <ManagedLocalBackendContent state={state} onReview={onReview} />;
    case "not_configured": return <UpdateStateMessage intent="status" testId="settings-backend-not-configured">No backend is configured.</UpdateStateMessage>;
  }
}

export function BackendUpdatesSection({ state, onReview, onAdopt, onCheckAgain }: {
  state: LocalBackendUpdateState; onReview: () => void; onAdopt: () => void; onCheckAgain: () => void;
}) {
  const management: BackendManagement = state.management === "not_configured" && state.configured ? "managed_local" : state.management;
  return (
    <section className="border-t border-[var(--color-line)] pt-8" data-testid="settings-backend-updates" aria-labelledby="settings-backend-updates-heading">
      <h2 id="settings-backend-updates-heading" data-settings-anchor className="font-serif text-2xl text-[var(--color-fg)]">Backend</h2>
      <BackendBody management={management} state={state} onReview={onReview} onAdopt={onAdopt} onCheckAgain={onCheckAgain} />
    </section>
  );
}
