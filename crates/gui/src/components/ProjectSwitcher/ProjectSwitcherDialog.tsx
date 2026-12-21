import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { SavedProject } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { savedProjectsOptions } from "../../query/savedProjects";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { PaletteSearch } from "../CommandPalette/PaletteSearch";
import { wrapIndex } from "../CommandPalette/paletteModel";
import { loadProjectUses } from "./projectActivation";
import {
  defaultActiveIndex,
  filterProjects,
  isCurrentProject,
  orderProjects,
} from "./projectSwitcherModel";
import { useUIStore } from "../../stores/uiStore";
import { useStartAddProject } from "../AddProject/useStartAddProject";
import { LIST_ID, optionId, ProjectList } from "./ProjectList";
import { SwitcherFooter } from "./SwitcherFooter";
import { useActivateProject } from "./useActivateProject";
import { useHomeDirectory } from "./useHomeDirectory";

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
  const home = useHomeDirectory();
  const [uses] = useState(loadProjectUses);

  const visible = useMemo(
    () =>
      filterProjects(
        orderProjects(projects.data ?? [], uses),
        query,
        home
      ),
    [home, projects.data, query, uses]
  );

  return { visible, home, loading: projects.isPending };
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
  onClose: () => void;
}

export function ProjectSwitcherDialog({
  anchor,
  currentPath,
  onClose,
}: ProjectSwitcherDialogProps) {
  const activate = useActivateProject();
  const startAddProject = useStartAddProject();
  const openProject = useUIStore((state) => state.openProject);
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

  async function choose(project: SavedProject | undefined) {
    if (!project) return;
    if (isCurrentProject(project, currentPath)) {
      onClose();
      return;
    }

    setSwitchError(null);
    const result = await activate(project);
    if (result.status === "error") {
      setSwitchError(result.message);
      return;
    }

    onClose();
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
          onShowDetails={(project) => {
            onClose();
            openProject(project);
          }}
        />

        <SwitcherFooter
          onAddProject={() => {
            onClose();
            void startAddProject();
          }}
        />
      </div>
    </div>
  );
}
