import { useEffect, useRef } from "react";
import type { SavedProject } from "../../bindings";
import { Icon } from "../atoms/Icon";
import { isCurrentProject, projectLocation } from "./projectSwitcherModel";

export const LIST_ID = "project-switcher-list";

export function optionId(project: SavedProject) {
  return `project-switcher-option-${project.slug}`;
}

export function ProjectList({
  projects,
  home,
  loading,
  active,
  currentPath,
  onHover,
  onChoose,
  onShowDetails,
}: {
  projects: SavedProject[];
  home: string | null;
  loading: boolean;
  active: number;
  currentPath: string | null;
  onHover: (index: number) => void;
  onChoose: (project: SavedProject) => void;
  onShowDetails: (project: SavedProject) => void;
}) {
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    listRef.current
      ?.querySelector(`[data-index="${String(active)}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [active]);

  return (
    <div
      ref={listRef}
      id={LIST_ID}
      className="cmdk-list"
      role="listbox"
      aria-label="Projects"
    >
      {projects.length === 0 ? (
        <div className="cmdk-empty" role="status">
          {loading ? "Loading projects…" : "No matching projects"}
        </div>
      ) : (
        projects.map((project, index) => (
          <ProjectRow
            key={project.slug}
            project={project}
            location={projectLocation(project.path, home)}
            index={index}
            selected={index === active}
            current={isCurrentProject(project, currentPath)}
            onHover={() => {
              onHover(index);
            }}
            onChoose={() => {
              onChoose(project);
            }}
            onShowDetails={() => {
              onShowDetails(project);
            }}
          />
        ))
      )}
    </div>
  );
}

function ProjectRow({
  project,
  location,
  index,
  selected,
  current,
  onHover,
  onChoose,
  onShowDetails,
}: {
  project: SavedProject;
  location: string;
  index: number;
  selected: boolean;
  current: boolean;
  onHover: () => void;
  onChoose: () => void;
  onShowDetails: () => void;
}) {
  return (
    <div role="none" className="project-switcher-entry" onMouseMove={onHover}>
      <div
        id={optionId(project)}
        role="option"
        aria-selected={selected}
        aria-current={current ? "true" : undefined}
        data-index={index}
        data-testid={`project-switcher-entry-${project.slug}`}
        className="cmdk-item project-switcher-row"
        onClick={onChoose}
      >
        <span className="project-switcher-mark" aria-hidden="true">
          {current && (
            <Icon size="xs" strokeWidth={2.4}>
              <path d="m5 12 5 5 9-10" />
            </Icon>
          )}
        </span>
        <span className="cmdk-label">
          {project.slug}
          {current && <span className="sr-only"> (current project)</span>}
        </span>
        <span
          className="cmdk-detail project-switcher-location"
          title={project.path}
        >
          {location}
        </span>
      </div>

      {selected && (
        <button
          type="button"
          className="project-switcher-details"
          aria-label={`Details of ${project.slug}`}
          title="Project details"
          onClick={onShowDetails}
          data-testid={`project-switcher-details-${project.slug}`}
        >
          <Icon size="sm" strokeWidth={2}>
            <circle cx="12" cy="12" r="9" />
            <path d="M12 11v5M12 8h.01" />
          </Icon>
        </button>
      )}
    </div>
  );
}
