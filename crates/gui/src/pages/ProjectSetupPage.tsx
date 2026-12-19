import { FirstRunShell, type FirstRunPhase } from "../components";
import {
  BackendChoiceView,
  IgnitionView,
  LocalProgressBanner,
  primaryButtonClass,
  ProjectFormView,
  SavedProjectsView,
  secondaryButtonClass,
  type SetupView,
} from "./setup/ProjectSetupViews";
import { useProjectSetup } from "./setup/useProjectSetup";

const SAVED_PROJECT_PHASES: FirstRunPhase[] = [{ kind: "Phase 01", name: "Project" }, { kind: "Phase 02", name: "Ready" }];
const FIRST_RUN_PHASES: FirstRunPhase[] = [{ kind: "Phase 01", name: "Backend" }, { kind: "Phase 02", name: "Project" }, { kind: "Phase 03", name: "Ready" }];

function shellCopy(setupView: SetupView, isFirstRun: boolean) {
  switch (setupView) {
    case "ignition": return { eyebrow: "Initialized", title: "Project ready", lede: "Project setup is complete. Vertebrae registered and selected the project.", activeIndex: isFirstRun ? 2 : 1 };
    case "backend": return { eyebrow: "Phase 01 · Backend", title: "Choose your backend", lede: "Choose an existing backend or run one locally with Docker or Podman.", activeIndex: 0 };
    case "project": return { eyebrow: isFirstRun ? "Phase 02 · Project" : "Phase 01 · Project", title: isFirstRun ? "Add your first project" : "Add a project", lede: "Point Vertebrae at a folder and confirm the name it should use.", activeIndex: isFirstRun ? 1 : 0 };
    case "saved": return { eyebrow: isFirstRun ? "Phase 02 · Project" : "Phase 01 · Project", title: "Choose a project", lede: "Select a saved project or add a new one.", activeIndex: 0 };
  }
}

const continueButtonLabel = (provisioning: boolean, savingOrInit: boolean, adoption: boolean) =>
  provisioning ? "Setting up..." : savingOrInit ? "Creating..." : adoption ? "Adopt backend" : "Create project";

function ProjectFooterButtons({ s }: { s: ReturnType<typeof useProjectSetup> }) {
  const busy = s.isLoadingBackendStatus || s.isSavingSettings || s.isInitializing || s.isProvisioningLocal;
  return (
    <>
      <button onClick={() => { s.setSetupView(s.projects.length > 0 ? "saved" : "backend"); }} className={secondaryButtonClass} disabled={s.isSavingSettings || s.isProvisioningLocal} data-testid={s.projects.length > 0 ? undefined : "project-back-backend"}>Back</button>
      <button onClick={() => { void s.handleProjectContinue(); }} className={primaryButtonClass} disabled={busy} data-testid="project-phase-continue">
        {continueButtonLabel(s.isProvisioningLocal, s.isSavingSettings || s.isInitializing, s.localAdoptionRequired)}
      </button>
    </>
  );
}

function SetupFooterRight({ s }: { s: ReturnType<typeof useProjectSetup> }) {
  switch (s.setupView) {
    case "backend":
      return (
        <button
          onClick={() => {
            if (!s.backendChoice) { s.setFormError("Choose how Vertebrae should connect to the backend."); return; }
            s.setFormError(null); s.setSetupView("project");
          }}
          className={primaryButtonClass} disabled={!s.backendChoice} data-testid="backend-choice-continue"
        >
          Continue
        </button>
      );
    case "project": return <ProjectFooterButtons s={s} />;
    case "ignition": return <button onClick={() => { void s.navigate("/"); }} className={primaryButtonClass} data-testid="ignition-enter">Enter {s.initializeResult?.project_name ?? "project"}</button>;
    case "saved":
      return (
        <button
          onClick={() => {
            s.setError(null); s.setFormError(null);
            if (s.projects.length === 0) { s.setSetupView("backend"); return; }
            s.setBackendChoice("remote"); s.setSetupView("project");
          }}
          className={secondaryButtonClass} data-testid="setup-add-project"
        >
          <svg xmlns="http://www.w3.org/2000/svg" className="h-4 w-4" fill="none" viewBox="0 0 24 24" stroke="currentColor"><path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 4v16m8-8H4" /></svg>
          Add Project
        </button>
      );
  }
}

function SetupMainContent({ s }: { s: ReturnType<typeof useProjectSetup> }) {
  if (s.isLoading) return <div className="py-12 text-center text-fg-soft">Loading projects...</div>;
  switch (s.setupView) {
    case "saved": return <SavedProjectsView projects={s.projects} onSelect={(p) => { void s.handleSelectProject(p); }} onRemove={(e, p) => { void s.handleRemoveProject(e, p); }} />;
    case "project":
      return (
        <ProjectFormView
          backendChoice={s.backendChoice} localRuntime={s.runtimes.localRuntime} runtimeOptions={s.runtimes.runtimeOptions}
          isLoadingRuntimes={s.runtimes.isLoadingRuntimes} isProvisioningLocal={s.isProvisioningLocal} runtimeDiscoveryError={s.runtimes.runtimeDiscoveryError}
          selectedPath={s.selectedPath} projectName={s.projectName} backendStatus={s.backendStatus} isLoadingBackendStatus={s.isLoadingBackendStatus}
          backendUrl={s.backendUrl} backendToken={s.backendToken} needsBackendSettings={s.needsBackendSettings}
          onChangeRuntime={(r) => { s.runtimes.setLocalRuntime(r); s.setLocalAdoptionRequired(false); s.setFormError(null); }}
          onRefreshRuntimes={() => { s.setRuntimeRetry((k) => k + 1); }} onChooseFolder={() => { void s.handleChooseFolder(); }}
          onChangeProjectName={s.setProjectName} onChangeBackendUrl={(v) => { s.setBackendUrl(v); s.setFormError(null); }}
          onChangeBackendToken={(v) => { s.setBackendToken(v); s.setFormError(null); }}
        />
      );
    case "backend":
      return (
        <BackendChoiceView
          backendChoice={s.backendChoice}
          onSelect={(choice) => { s.setBackendChoice(choice); if (choice === "local") { s.setLocalAdoptionRequired(false); s.setLocalProgress(null); } s.setFormError(null); }}
        />
      );
    case "ignition": return s.initializeResult ? <IgnitionView result={s.initializeResult} /> : null;
  }
}

function resolveFooterLeft(s: ReturnType<typeof useProjectSetup>): string {
  if (s.setupView === "ignition" && s.initializeResult) return "Project registered and selected";
  if (s.isLoading) return "Loading projects...";
  return s.projects.length === 1 ? "1 saved project" : `${String(s.projects.length)} saved projects`;
}

export function ProjectSetupPage() {
  const s = useProjectSetup();
  const isFirstRun = s.projects.length === 0;
  const copy = shellCopy(s.setupView, isFirstRun);
  const showBackendRetry = s.setupView === "project" && s.backendChoice === "remote" && !s.backendStatus;
  const showLocalProgress = s.setupView === "project" && s.backendChoice === "local" && s.localProgress;

  return (
    <FirstRunShell phases={isFirstRun ? FIRST_RUN_PHASES : SAVED_PROJECT_PHASES} activeIndex={copy.activeIndex} eyebrow={copy.eyebrow} title={copy.title} lede={copy.lede} footerLeft={resolveFooterLeft(s)} footerRight={<SetupFooterRight s={s} />}>
      {s.error && <div className="mb-4 rounded-lg border border-red-500/50 bg-red-500/10 p-3 text-center text-red-400">{s.error}</div>}
      {s.formError && (
        <div className="mb-4 flex flex-wrap items-center justify-center gap-3 rounded-lg border border-red-500/50 bg-red-500/10 p-3 text-center text-red-400" data-testid="project-phase-error">
          <span>{s.formError}</span>
          {showBackendRetry && (
            <button onClick={() => { s.setFormError(null); s.setBackendStatusRetryKey((k) => k + 1); }} className={secondaryButtonClass} disabled={s.isLoadingBackendStatus} data-testid="backend-status-retry">Retry</button>
          )}
        </div>
      )}
      {showLocalProgress && <LocalProgressBanner progress={showLocalProgress} />}
      <SetupMainContent s={s} />
    </FirstRunShell>
  );
}
