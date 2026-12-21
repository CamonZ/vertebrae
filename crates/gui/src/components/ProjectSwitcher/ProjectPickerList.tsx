import { useEffect, useRef } from "react";
import type { SavedProject } from "../../bindings";
import { ALL_PROJECTS_LABEL } from "../../stores/conversationScope";
import { Icon } from "../atoms/Icon";
import { PICKER_LIST_ID, pickerOptionId } from "./pickerOption";
import { projectLocation, type PickerEntry } from "./projectSwitcherModel";

export function ProjectPickerList({
  entries,
  home,
  loading,
  active,
  isCurrent,
  onHover,
  onChoose,
  onShowDetails,
}: {
  entries: PickerEntry[];
  home: string | null;
  loading: boolean;
  active: number;
  isCurrent: (entry: PickerEntry) => boolean;
  onHover: (index: number) => void;
  onChoose: (entry: PickerEntry) => void;
  onShowDetails?: ((project: SavedProject) => void) | undefined;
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
      id={PICKER_LIST_ID}
      className="cmdk-list"
      role="listbox"
      aria-label="Projects"
    >
      {entries.length === 0 ? (
        <div className="cmdk-empty" role="status">
          {loading ? "Loading projects…" : "No matching projects"}
        </div>
      ) : (
        entries.map((entry, index) => (
          <EntryRow
            key={pickerOptionId(entry)}
            entry={entry}
            home={home}
            index={index}
            selected={index === active}
            current={isCurrent(entry)}
            onHover={() => {
              onHover(index);
            }}
            onChoose={() => {
              onChoose(entry);
            }}
            onShowDetails={onShowDetails}
          />
        ))
      )}
    </div>
  );
}

function describeEntry(entry: PickerEntry, home: string | null) {
  if (entry.kind === "all") {
    return {
      name: ALL_PROJECTS_LABEL,
      detail: "Conversations from every project",
      testId: "project-switcher-all-projects",
    };
  }

  const { slug, path } = entry.project;
  return {
    name: slug,
    detail: projectLocation(path, home),
    title: path,
    testId: `project-switcher-entry-${slug}`,
  };
}

function EntryRow({
  entry,
  home,
  index,
  selected,
  current,
  onHover,
  onChoose,
  onShowDetails,
}: {
  entry: PickerEntry;
  home: string | null;
  index: number;
  selected: boolean;
  current: boolean;
  onHover: () => void;
  onChoose: () => void;
  onShowDetails: ((project: SavedProject) => void) | undefined;
}) {
  const { name, detail, title, testId } = describeEntry(entry, home);

  return (
    <div
      role="none"
      className={onShowDetails && "project-switcher-entry"}
      onMouseMove={onHover}
    >
      <div
        id={pickerOptionId(entry)}
        role="option"
        aria-selected={selected}
        aria-current={current ? "true" : undefined}
        data-index={index}
        data-kind={entry.kind}
        data-testid={testId}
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
          {name}
          {current && (
            <span className="sr-only">
              {entry.kind === "all" ? " (current scope)" : " (current project)"}
            </span>
          )}
        </span>
        <span className="cmdk-detail project-switcher-location" title={title}>
          {detail}
        </span>
      </div>

      {selected && onShowDetails && entry.kind === "project" && (
        <DetailsButton project={entry.project} onShowDetails={onShowDetails} />
      )}
    </div>
  );
}

function DetailsButton({
  project,
  onShowDetails,
}: {
  project: SavedProject;
  onShowDetails: (project: SavedProject) => void;
}) {
  return (
    <button
      type="button"
      className="project-switcher-details"
      aria-label={`Details of ${project.slug}`}
      title="Project details"
      onClick={() => {
        onShowDetails(project);
      }}
      data-testid={`project-switcher-details-${project.slug}`}
    >
      <Icon size="sm" strokeWidth={2}>
        <circle cx="12" cy="12" r="9" />
        <path d="M12 11v5M12 8h.01" />
      </Icon>
    </button>
  );
}
