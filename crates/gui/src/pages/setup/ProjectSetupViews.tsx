import type { InitializeProjectResult, SavedProject } from "../../bindings";

export type SetupView = "saved" | "project" | "ignition";

export const secondaryButtonClass =
  "inline-flex h-9 items-center justify-center gap-2 rounded-[var(--r-md)] border border-[var(--line-strong)] bg-transparent px-4 text-content font-medium text-[var(--fg)] transition-colors hover:border-[var(--line-strong)] hover:text-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-50";
export const primaryButtonClass =
  "inline-flex h-9 items-center justify-center gap-2 rounded-[var(--r-md)] border border-[var(--line-strong)] bg-[var(--accent)] px-4 text-content font-semibold text-[var(--bg)] transition-colors hover:border-[var(--line-strong)] hover:bg-[var(--accent-deep)] disabled:cursor-not-allowed disabled:opacity-50";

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

export interface ProjectFormViewProps {
  selectedPath: string; projectName: string;
  onChooseFolder: () => void; onChangeProjectName: (v: string) => void;
}

export function ProjectFormView(p: ProjectFormViewProps) {
  return (
    <div className="space-y-4" data-testid="project-phase-form">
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
