import type {
  InitializeProjectResult,
  LocalBackendProgressEvent,
  LocalBackendRuntimes,
  RuntimeKind,
  SacrumConfigStatus as BackendConfigStatus,
  SavedProject,
} from "../../bindings";

export type SetupView = "saved" | "backend" | "project" | "ignition";
export type BackendChoice = "remote" | "local";

export const secondaryButtonClass =
  "inline-flex h-9 items-center justify-center gap-2 rounded-[var(--r-md)] border border-[var(--line-strong)] bg-transparent px-4 text-content font-medium text-[var(--fg)] transition-colors hover:border-[var(--line-strong)] hover:text-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-50";
export const primaryButtonClass =
  "inline-flex h-9 items-center justify-center gap-2 rounded-[var(--r-md)] border border-[var(--line-strong)] bg-[var(--accent)] px-4 text-content font-semibold text-[var(--bg)] transition-colors hover:border-[var(--line-strong)] hover:bg-[var(--accent-deep)] disabled:cursor-not-allowed disabled:opacity-50";

const DEFAULT_RUNTIMES = [
  { runtime: "docker" as const, installed: true, diagnostic: null },
  { runtime: "podman" as const, installed: false, diagnostic: null },
];
const BACKEND_CARDS = [
  { choice: "remote" as const, testId: "backend-choice-remote", title: "Use an existing backend", description: "Connect to a backend URL with an API token you already have." },
  { choice: "local" as const, testId: "backend-choice-local", title: "Run a local backend with Docker or Podman", description: "Keep the backend on this computer and let Vertebrae manage its stack." },
];

export function SavedProjectsView({ projects, onSelect, onRemove }: {
  projects: SavedProject[]; onSelect: (p: SavedProject) => void; onRemove: (e: React.MouseEvent, p: SavedProject) => void;
}) {
  return (
    <div className="space-y-2" data-testid="setup-project-list">
      {projects.length === 0 ? (
        <div className="py-12 text-center text-fg-soft">No projects added yet. Add a project to get started.</div>
      ) : projects.map((project) => (
        <div key={project.slug} onClick={() => { onSelect(project); }} className="flex cursor-pointer items-center justify-between rounded-lg border border-border p-4 transition-colors hover:bg-bg-2">
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2"><span className="font-medium text-fg">{project.slug}</span></div>
            <div className="mt-1 truncate text-content text-fg-mute">{project.path || project.project_id}</div>
          </div>
          <button onClick={(e) => { onRemove(e, project); }} className="ml-4 rounded p-2 text-fg-mute transition-colors hover:bg-red-500/10 hover:text-red-400" title="Remove from list">
            <svg xmlns="http://www.w3.org/2000/svg" className="h-5 w-5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16" />
            </svg>
          </button>
        </div>
      ))}
    </div>
  );
}

export function BackendChoiceView({ backendChoice, onSelect }: { backendChoice: BackendChoice | null; onSelect: (c: BackendChoice) => void }) {
  return (
    <div className="space-y-4" data-testid="backend-choice">
      {BACKEND_CARDS.map((card) => (
        <button key={card.choice} type="button" className={`w-full rounded-lg border border-border p-4 text-left transition-colors ${backendChoice === card.choice ? "bg-bg-2" : "hover:bg-bg-2"}`} onClick={() => { onSelect(card.choice); }} data-testid={card.testId}>
          <div className="font-medium text-fg">{card.title}</div>
          <div className="mt-1 text-content text-fg-mute">{card.description}</div>
        </button>
      ))}
    </div>
  );
}

export function LocalProgressBanner({ progress }: { progress: LocalBackendProgressEvent }) {
  return (
    <div className="mb-4 rounded-lg border border-border bg-bg-2 p-3" data-testid="local-backend-progress">
      <div className="text-content font-medium text-fg">{progress.message}</div>
      <div className="mt-2 grid grid-cols-4 gap-1 text-meta text-fg-mute">
        {(["pulling", "migrating", "health", "seeding"] as const).map((stage) => (
          <span key={stage} className={stage === progress.stage ? "text-accent" : ""}>{stage.charAt(0).toUpperCase() + stage.slice(1)}</span>
        ))}
      </div>
    </div>
  );
}

const runtimeOptionLabel = (r: RuntimeKind, installed: boolean) => `${r === "podman" ? "Podman" : "Docker"}${installed ? "" : " (not installed)"}`;

function LocalRuntimeStatus({ loading, savedRuntime, missingDiagnostic, error }: {
  loading: boolean; savedRuntime: RuntimeKind | null | undefined; missingDiagnostic: string | null | undefined; error: string | null;
}) {
  return (
    <>
      {loading && <p role="status">Checking container runtimes…</p>}
      {savedRuntime && <p>This installation uses its saved container runtime.</p>}
      {missingDiagnostic && <p>{missingDiagnostic}</p>}
      {error && <p role="alert">{error}</p>}
    </>
  );
}

function LocalRuntimeField(p: {
  localRuntime: RuntimeKind; runtimeOptions: LocalBackendRuntimes | null; isLoadingRuntimes: boolean;
  isProvisioningLocal: boolean; runtimeDiscoveryError: string | null;
  onChangeRuntime: (r: RuntimeKind) => void; onRefresh: () => void;
}) {
  const options = p.runtimeOptions?.options ?? DEFAULT_RUNTIMES;
  const missingDiagnostic = options.find((o) => o.runtime === p.localRuntime && !o.installed)?.diagnostic;
  const busy = p.isProvisioningLocal || p.isLoadingRuntimes;
  return (
    <div className="fr-field">
      <label htmlFor="local-container-runtime">Container runtime</label>
      <select id="local-container-runtime" value={p.localRuntime} disabled={busy || p.runtimeOptions?.saved_runtime != null} onChange={(e) => { p.onChangeRuntime(e.target.value as RuntimeKind); }}>
        {options.map((opt) => <option key={opt.runtime} value={opt.runtime} disabled={!opt.installed}>{runtimeOptionLabel(opt.runtime, opt.installed)}</option>)}
      </select>
      <LocalRuntimeStatus loading={p.isLoadingRuntimes} savedRuntime={p.runtimeOptions?.saved_runtime} missingDiagnostic={missingDiagnostic} error={p.runtimeDiscoveryError} />
      <button type="button" className={secondaryButtonClass} disabled={busy} onClick={p.onRefresh}>Refresh runtimes</button>
    </div>
  );
}

function RemoteBackendFields(p: {
  isLoading: boolean; status: BackendConfigStatus | null; url: string; token: string;
  needsSettings: boolean; onChangeUrl: (v: string) => void; onChangeToken: (v: string) => void;
}) {
  if (p.isLoading) return <div className="fr-callout"><span>Loading backend settings...</span></div>;
  if (!p.status) return null;
  return (
    <>
      <div className="fr-field">
        <label htmlFor="backend-url">Backend URL</label>
        <input id="backend-url" className="fr-input" type="url" value={p.url} onChange={(e) => { p.onChangeUrl(e.target.value); }} />
      </div>
      {(!p.status.has_token || p.needsSettings) && (
        <div className="fr-field">
          <label htmlFor="backend-token">Backend API token</label>
          <input id="backend-token" className="fr-input" type="password" placeholder={p.status.has_token ? "Leave blank to keep current token" : undefined} value={p.token} onChange={(e) => { p.onChangeToken(e.target.value); }} />
        </div>
      )}
    </>
  );
}

export interface ProjectFormViewProps {
  backendChoice: BackendChoice | null; localRuntime: RuntimeKind; runtimeOptions: LocalBackendRuntimes | null;
  isLoadingRuntimes: boolean; isProvisioningLocal: boolean; runtimeDiscoveryError: string | null;
  selectedPath: string; projectName: string; backendStatus: BackendConfigStatus | null;
  isLoadingBackendStatus: boolean; backendUrl: string; backendToken: string; needsBackendSettings: boolean;
  onChangeRuntime: (r: RuntimeKind) => void; onRefreshRuntimes: () => void; onChooseFolder: () => void;
  onChangeProjectName: (v: string) => void; onChangeBackendUrl: (v: string) => void; onChangeBackendToken: (v: string) => void;
}

export function ProjectFormView(p: ProjectFormViewProps) {
  return (
    <div className="space-y-4" data-testid="project-phase-form">
      <div className="fr-callout" data-testid="selected-backend">
        {p.backendChoice === "local" ? `${p.localRuntime === "podman" ? "Podman" : "Docker"}-hosted local backend` : "Existing backend"}
      </div>
      {p.backendChoice === "local" && (
        <LocalRuntimeField
          localRuntime={p.localRuntime} runtimeOptions={p.runtimeOptions} isLoadingRuntimes={p.isLoadingRuntimes}
          isProvisioningLocal={p.isProvisioningLocal} runtimeDiscoveryError={p.runtimeDiscoveryError}
          onChangeRuntime={p.onChangeRuntime} onRefresh={p.onRefreshRuntimes}
        />
      )}
      <div className="fr-field">
        <label>Project folder</label>
        <div className="fr-folder">
          <span className="fic" aria-hidden>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" /></svg>
          </span>
          <span className={`fpath${p.selectedPath ? "" : " ph"}`}>{p.selectedPath || "No folder selected"}</span>
          <button onClick={p.onChooseFolder} className={secondaryButtonClass} data-testid="project-folder-choose">{p.selectedPath ? "Change..." : "Choose folder..."}</button>
        </div>
      </div>
      <div className="fr-field">
        <label htmlFor="project-name">Project name</label>
        <input id="project-name" className="fr-input" placeholder="e.g. my-project" value={p.projectName} onChange={(e) => { p.onChangeProjectName(e.target.value); }} />
      </div>
      {p.backendChoice === "remote" && (
        <RemoteBackendFields
          isLoading={p.isLoadingBackendStatus} status={p.backendStatus} url={p.backendUrl} token={p.backendToken}
          needsSettings={p.needsBackendSettings} onChangeUrl={p.onChangeBackendUrl} onChangeToken={p.onChangeBackendToken}
        />
      )}
      {p.backendChoice === "local" && (
        <div className="fr-callout"><span>Vertebrae will provision the local backend after you continue. It generates the backend account and stores its connection settings automatically.</span></div>
      )}
    </div>
  );
}

export function IgnitionView({ result }: { result: InitializeProjectResult }) {
  return (
    <div className="fr-ignite" data-testid="ignition-screen">
      <div className="fr-flame" aria-hidden />
      <div className="fr-summary">
        <div className="fr-sum"><div className="v">{result.project_name}</div><div className="l">project</div></div>
        <div className="fr-sum"><div className="v">{result.project_created ? "new" : "linked"}</div><div className="l">Backend</div></div>
      </div>
      <div className="fr-callout"><span>{result.path}</span></div>
    </div>
  );
}
