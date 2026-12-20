import { FirstRunShell, type FirstRunPhase } from "../components";
import {
  IgnitionView,
  primaryButtonClass,
  ProjectFormView,
  SavedProjectsView,
  secondaryButtonClass,
  type SetupView,
} from "./setup/ProjectSetupViews";
import { useProjectSetup } from "./setup/useProjectSetup";

type ProjectSetup = ReturnType<typeof useProjectSetup>;

const PHASES: FirstRunPhase[] = [{ kind: "Phase 01", name: "Project" }, { kind: "Phase 02", name: "Ready" }];

function shellCopy(setupView: SetupView, isFirstProject: boolean) {
  switch (setupView) {
    case "ignition": return { eyebrow: "Initialized", title: "Project ready", lede: "Project setup is complete. Vertebrae registered and selected the project.", activeIndex: 1 };
    case "project": return { eyebrow: "Phase 01 · Project", title: isFirstProject ? "Add your first project" : "Add a project", lede: "Point Vertebrae at a folder and confirm the name it should use.", activeIndex: 0 };
    case "saved": return { eyebrow: "Phase 01 · Project", title: "Choose a project", lede: "Select a saved project or add a new one.", activeIndex: 0 };
  }
}

function ProjectFooterButtons({ s }: { s: ProjectSetup }) {
  const goBack = () => {
    if (s.projects.length > 0) s.setSetupView("saved");
    else void s.navigate("/");
  };

  return (
    <>
      <button onClick={goBack} className={secondaryButtonClass} disabled={s.isInitializing}>Back</button>
      <button onClick={() => { void s.handleProjectContinue(); }} className={primaryButtonClass} disabled={s.isInitializing} data-testid="project-phase-continue">
        {s.isInitializing ? "Creating..." : "Create project"}
      </button>
    </>
  );
}

function SetupFooterRight({ s }: { s: ProjectSetup }) {
  switch (s.setupView) {
    case "project": return <ProjectFooterButtons s={s} />;
    case "ignition": return <button onClick={() => { void s.navigate("/"); }} className={primaryButtonClass} data-testid="ignition-enter">Enter {s.initializeResult?.project_name ?? "project"}</button>;
    case "saved":
      return (
        <button
          onClick={() => { s.setError(null); s.setFormError(null); s.setSetupView("project"); }}
          className={secondaryButtonClass} data-testid="setup-add-project"
        >
          <svg xmlns="http://www.w3.org/2000/svg" className="h-4 w-4" fill="none" viewBox="0 0 24 24" stroke="currentColor"><path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 4v16m8-8H4" /></svg>
          Add Project
        </button>
      );
  }
}

function SetupMainContent({ s }: { s: ProjectSetup }) {
  if (s.isLoading) return <div className="py-12 text-center text-fg-soft">Loading projects...</div>;

  switch (s.setupView) {
    case "saved": return <SavedProjectsView projects={s.projects} onSelect={(p) => { void s.handleSelectProject(p); }} onRemove={(e, p) => { void s.handleRemoveProject(e, p); }} />;
    case "project":
      return (
        <ProjectFormView
          selectedPath={s.selectedPath} projectName={s.projectName}
          onChooseFolder={() => { void s.handleChooseFolder(); }} onChangeProjectName={s.setProjectName}
        />
      );
    case "ignition": return s.initializeResult ? <IgnitionView result={s.initializeResult} /> : null;
  }
}

function resolveFooterLeft(s: ProjectSetup): string {
  if (s.setupView === "ignition" && s.initializeResult) return "Project registered and selected";
  if (s.isLoading) return "Loading projects...";

  return s.projects.length === 1 ? "1 saved project" : `${String(s.projects.length)} saved projects`;
}

export function ProjectSetupPage() {
  const s = useProjectSetup();
  const copy = shellCopy(s.setupView, s.projects.length === 0);

  return (
    <FirstRunShell phases={PHASES} activeIndex={copy.activeIndex} eyebrow={copy.eyebrow} title={copy.title} lede={copy.lede} footerLeft={resolveFooterLeft(s)} footerRight={<SetupFooterRight s={s} />}>
      {s.error && <div className="mb-4 rounded-lg border border-red-500/50 bg-red-500/10 p-3 text-center text-red-400">{s.error}</div>}
      {s.formError && (
        <div className="mb-4 rounded-lg border border-red-500/50 bg-red-500/10 p-3 text-center text-red-400" data-testid="project-phase-error">
          {s.formError}
        </div>
      )}
      <SetupMainContent s={s} />
    </FirstRunShell>
  );
}
