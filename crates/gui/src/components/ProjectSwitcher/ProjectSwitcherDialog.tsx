import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { homeDir } from "@tauri-apps/api/path";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";
import { savedProjectsOptions } from "../../query/savedProjects";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { Icon } from "../atoms/Icon";
import { PaletteSearch } from "../CommandPalette/PaletteSearch";
import { wrapIndex } from "../CommandPalette/paletteModel";
import { activateProject, loadProjectUses } from "./projectActivation";
import {
  defaultActiveIndex,
  filterProjects,
  isCurrentProject,
  orderProjects,
  projectLocation,
  type SwitcherProject,
} from "./projectSwitcherModel";
import { AddProjectFooter } from "./AddProjectFooter";
import type { AddProjectState } from "./useAddProject";

const LIST_ID = "project-switcher-list";

async function loadHomeDirectory(): Promise<string | null> {
  try {
    const home: unknown = await homeDir();
    return typeof home === "string" ? home : null;
  } catch {
    return null;
  }
}

function optionId(project: SwitcherProject) {
  return `project-switcher-option-${project.slug}`;
}

function focusableIn(container: HTMLElement) {
  return Array.from(
    container.querySelectorAll<HTMLElement>("input, button:not(:disabled)")
  );
}

function containTab(event: React.KeyboardEvent, container: HTMLElement) {
  const focusable = focusableIn(container);
  const current = focusable.indexOf(document.activeElement as HTMLElement);
  const next = wrapIndex(current, event.shiftKey ? -1 : 1, focusable.length);

  event.preventDefault();
  focusable[next]?.focus();
}

function useSwitcherProjects(query: string) {
  const connectionId = useSelectedProjectScope()?.connection_id ?? null;
  const projects = useQuery(
    { ...savedProjectsOptions(connectionId), staleTime: 0 },
    queryClient
  );
  const home = useQuery(
    { queryKey: queryKeys.homeDirectory(), queryFn: loadHomeDirectory },
    queryClient
  );
  const [uses] = useState(loadProjectUses);

  const visible = useMemo(
    () =>
      filterProjects(
        orderProjects(projects.data ?? [], uses),
        query,
        home.data ?? null
      ),
    [home.data, projects.data, query, uses]
  );

  return { visible, home: home.data ?? null, loading: projects.isPending };
}

function useFocusHandoff(
  input: React.RefObject<HTMLInputElement | null>,
  anchor: HTMLElement | null
) {
  useEffect(() => {
    const focused = document.activeElement;
    const restore = focused && focused !== document.body ? focused : anchor;
    input.current?.focus();

    return () => {
      if (restore instanceof HTMLElement && restore.isConnected)
        restore.focus();
    };
  }, [anchor, input]);
}

function anchoredPosition(anchor: HTMLElement | null) {
  const rect = anchor?.getBoundingClientRect();
  return { top: (rect?.bottom ?? 38) + 4, left: rect?.left ?? 78 };
}

interface ProjectSwitcherDialogProps {
  anchor: HTMLElement | null;
  currentPath: string | null;
  addProject: {
    state: AddProjectState;
    pick: () => void;
    retry: () => void;
  };
  onClose: () => void;
  onSwitched: () => void;
}

export function ProjectSwitcherDialog({
  anchor,
  currentPath,
  addProject,
  onClose,
  onSwitched,
}: ProjectSwitcherDialogProps) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState<number | null>(null);
  const [switchError, setSwitchError] = useState<string | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const { visible, home, loading } = useSwitcherProjects(query);
  const active = activeIndex ?? defaultActiveIndex(visible, currentPath);
  const activeProject = visible.at(active);

  useFocusHandoff(inputRef, anchor);

  function changeQuery(next: string) {
    setQuery(next);
    setActiveIndex(null);
  }

  async function choose(project: SwitcherProject | undefined) {
    if (!project) return;
    if (isCurrentProject(project, currentPath)) {
      onClose();
      return;
    }

    setSwitchError(null);
    const result = await activateProject(project);
    if (result.status === "error") {
      setSwitchError(result.message);
      return;
    }

    onSwitched();
  }

  function onKeyDown(event: React.KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex(
        wrapIndex(active, event.key === "ArrowDown" ? 1 : -1, visible.length)
      );
    } else if (event.key === "Enter" && event.target === inputRef.current) {
      event.preventDefault();
      void choose(activeProject);
    } else if (event.key === "Tab" && dialogRef.current) {
      containTab(event, dialogRef.current);
    }
  }

  return (
    <div
      className="project-switcher-backdrop"
      data-testid="project-switcher"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="cmdk project-switcher"
        style={anchoredPosition(anchor)}
        role="dialog"
        aria-modal="true"
        aria-label="Switch project"
        onKeyDown={onKeyDown}
      >
        <PaletteSearch
          ref={inputRef}
          placeholder="Search projects by name or folder…"
          value={query}
          onQueryChange={changeQuery}
          aria-haspopup="listbox"
          aria-controls={LIST_ID}
          aria-activedescendant={activeProject && optionId(activeProject)}
          aria-label="Search projects"
          data-testid="project-switcher-input"
        />

        {switchError && (
          <p role="alert" className="project-switcher-error">
            {switchError}
          </p>
        )}

        <ProjectList
          projects={visible}
          home={home}
          loading={loading}
          active={active}
          currentPath={currentPath}
          onHover={setActiveIndex}
          onChoose={(project) => {
            void choose(project);
          }}
        />

        <AddProjectFooter {...addProject} />
      </div>
    </div>
  );
}

function ProjectList({
  projects,
  home,
  loading,
  active,
  currentPath,
  onHover,
  onChoose,
}: {
  projects: SwitcherProject[];
  home: string | null;
  loading: boolean;
  active: number;
  currentPath: string | null;
  onHover: (index: number) => void;
  onChoose: (project: SwitcherProject) => void;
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
}: {
  project: SwitcherProject;
  location: string;
  index: number;
  selected: boolean;
  current: boolean;
  onHover: () => void;
  onChoose: () => void;
}) {
  return (
    <div
      id={optionId(project)}
      role="option"
      aria-selected={selected}
      aria-current={current ? "true" : undefined}
      data-index={index}
      data-testid={`project-switcher-entry-${project.slug}`}
      className="cmdk-item project-switcher-row"
      onMouseMove={onHover}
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
  );
}
