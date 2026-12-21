import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import type { SavedProject } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { savedProjectsOptions } from "../../query/savedProjects";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { PaletteSearch } from "../CommandPalette/PaletteSearch";
import { wrapIndex } from "../CommandPalette/paletteModel";
import { PICKER_LIST_ID, pickerOptionId } from "./pickerOption";
import { ProjectPickerList } from "./ProjectPickerList";
import { loadProjectUses } from "./projectActivation";
import {
  filterProjects,
  orderProjects,
  pickerEntries,
  type PickerEntry,
  type ProjectUses,
} from "./projectSwitcherModel";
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

function usePickerEntries(query: string, offersAllProjects: boolean) {
  const connectionId = useSelectedProjectScope()?.connection_id ?? null;
  const projects = useQuery(
    { ...savedProjectsOptions(connectionId), staleTime: 0 },
    queryClient
  );
  const home = useHomeDirectory();
  const [uses] = useState(loadProjectUses);

  const entries = useMemo(
    () =>
      pickerEntries(
        filterProjects(
          orderProjects(projects.data ?? [], uses),
          query,
          home
        ),
        query,
        offersAllProjects
      ),
    [home, offersAllProjects, projects.data, query, uses]
  );

  return {
    entries,
    uses,
    home,
    loading: projects.isPending,
  };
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

interface ProjectPickerDialogProps {
  anchor: HTMLElement | null;
  label: string;
  command?: string;
  testId: string;
  offersAllProjects?: boolean;
  isCurrent: (entry: PickerEntry) => boolean;
  defaultIndex: (
    entries: readonly PickerEntry[],
    query: string,
    uses: ProjectUses
  ) => number;
  onChoose: (entry: PickerEntry) => Promise<string | null>;
  onShowDetails?: (project: SavedProject) => void;
  onClose: () => void;
  footer: ReactNode;
}

export function ProjectPickerDialog({
  anchor,
  label,
  command,
  testId,
  offersAllProjects = false,
  isCurrent,
  defaultIndex,
  onChoose,
  onShowDetails,
  onClose,
  footer,
}: ProjectPickerDialogProps) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const { entries, uses, home, loading } = usePickerEntries(
    query,
    offersAllProjects
  );
  const active = activeIndex ?? defaultIndex(entries, query, uses);
  const activeEntry = entries.at(active);

  useFocusHandoff(inputRef, anchor);

  function changeQuery(next: string) {
    setQuery(next);
    setActiveIndex(null);
  }

  async function choose(entry: PickerEntry | undefined) {
    if (!entry) return;

    setError(null);
    setError(await onChoose(entry));
  }

  function onKeyDown(event: React.KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex(
        wrapIndex(active, event.key === "ArrowDown" ? 1 : -1, entries.length)
      );
    } else if (event.key === "Enter" && event.target === inputRef.current) {
      event.preventDefault();
      void choose(activeEntry);
    } else if (event.key === "Tab" && dialogRef.current) {
      containTab(event, dialogRef.current);
    }
  }

  return (
    <div
      className="project-switcher-backdrop"
      data-testid={testId}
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
        aria-label={label}
        onKeyDown={onKeyDown}
      >
        <PaletteSearch
          ref={inputRef}
          command={command}
          placeholder="Search projects by name or folder…"
          value={query}
          onQueryChange={changeQuery}
          aria-haspopup="listbox"
          aria-controls={PICKER_LIST_ID}
          aria-activedescendant={activeEntry && pickerOptionId(activeEntry)}
          aria-label="Search projects"
          data-testid="project-switcher-input"
        />

        {error && (
          <p role="alert" className="project-switcher-error">
            {error}
          </p>
        )}

        <ProjectPickerList
          entries={entries}
          home={home}
          loading={loading}
          active={active}
          isCurrent={isCurrent}
          onHover={setActiveIndex}
          onChoose={(entry) => {
            void choose(entry);
          }}
          onShowDetails={onShowDetails}
        />

        {footer}
      </div>
    </div>
  );
}
