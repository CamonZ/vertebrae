import { useState, useCallback, useEffect } from "react";
import type { ProjectScope, Section, SectionType } from "../../bindings";
import { commands } from "../../bindings";
import { EditableList } from "../EditableList";
import { InlineEditField } from "./InlineEditField";
import { SectionGroup as SharedSectionGroup } from "../molecules/SectionGroup";
import { Chip } from "../atoms/Chip";
import { Button } from "../atoms/Button";
import { updateTaskSectionsInQueryCache } from "../../query";

interface TaskSectionsProps {
  scope: ProjectScope;
  sections: Section[];
  taskId: string;
}

const SECTION_META: Record<SectionType, { label: string; short: string; icon: string }> = {
  goal: { label: "Goal", short: "Goal", icon: "\u{1F3AF}" },
  context: { label: "Context", short: "Context", icon: "\u{1F4DD}" },
  current_behavior: { label: "Current Behavior", short: "Current", icon: "\u{1F4DD}" },
  desired_behavior: { label: "Desired Behavior", short: "Desired", icon: "\u{1F4DD}" },
  checklist_item: { label: "Checklist Items", short: "Checklist", icon: "\u{1F4CB}" },
  constraint: { label: "Constraints", short: "Constraint", icon: "\u{26A0}" },
  testing_criterion: { label: "Testing Criteria", short: "Test", icon: "\u{2705}" },
  anti_pattern: { label: "Anti-Patterns", short: "Anti", icon: "\u{1F6AB}" },
  failure_test: { label: "Failure Tests", short: "Fail", icon: "\u{1F4DD}" },
};

const SECTION_TYPES: SectionType[] = [
  "goal", "context", "current_behavior", "desired_behavior", "checklist_item",
  "constraint", "testing_criterion", "anti_pattern", "failure_test",
];

function groupSectionsByType(sections: Section[]): Map<SectionType, Section[]> {
  const grouped = new Map<SectionType, Section[]>();
  for (const section of sections) {
    const list = grouped.get(section.type);
    if (list) list.push(section);
    else grouped.set(section.type, [section]);
  }
  for (const list of grouped.values()) list.sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
  return grouped;
}

function SectionGroup({
  scope, type, sections, defaultOpen = false, taskId, isAddingNew = false, onAddComplete,
}: {
  scope: ProjectScope; type: SectionType; sections: Section[]; defaultOpen?: boolean;
  taskId: string; isAddingNew?: boolean; onAddComplete: () => void;
}) {
  const [isOpen, setIsOpen] = useState(defaultOpen || isAddingNew);
  const meta = SECTION_META[type];

  useEffect(() => { if (isAddingNew) setIsOpen(true); }, [isAddingNew]);

  const handleToggleDone = useCallback(async (index: number) => {
    const section = sections.at(index);
    if (!section) return;
    try {
      const res = await commands.toggleChecklistItemDone(scope, taskId, section.order ?? 0);
      if (res.status === "error") console.error("Failed to toggle done:", res.error.message);
      else updateTaskSectionsInQueryCache(taskId, res.data, "upsert", scope);
    } catch (err) {
      console.error("Failed to toggle done:", err);
    }
  }, [scope, taskId, sections]);

  const handleDeleteSection = useCallback(async (index: number) => {
    const section = sections.at(index);
    if (!section) return;
    try {
      const res = await commands.removeSection(scope, taskId, type, section.order ?? 0);
      if (res.status === "error") console.error("Failed to delete section:", res.error.message);
      else updateTaskSectionsInQueryCache(taskId, res.data, "remove", scope);
    } catch (err) {
      console.error("Failed to delete section:", err);
    }
  }, [scope, taskId, type, sections]);

  const handleAddSection = useCallback(async (content: string) => {
    const res = await commands.addSection(scope, taskId, type, content);
    if (res.status === "error") throw new Error(res.error.message);
    updateTaskSectionsInQueryCache(taskId, res.data, "upsert", scope);
    onAddComplete();
  }, [scope, taskId, type, onAddComplete]);

  const handleEditSection = useCallback(async (index: number, content: string) => {
    const section = sections.at(index);
    if (!section) return;
    const res = await commands.editSection(scope, taskId, section.type, section.order ?? 0, content);
    if (res.status === "error") throw new Error(res.error.message);
    updateTaskSectionsInQueryCache(taskId, res.data, "upsert", scope);
  }, [scope, taskId, sections]);

  const lowerLabel = meta.label.toLowerCase();

  return (
    <SharedSectionGroup
      open={isOpen}
      onOpenChange={setIsOpen}
      ariaLabel={`Toggle ${meta.label} section`}
      icon={<span aria-hidden="true">{meta.icon}</span>}
      label={meta.label}
      count={sections.length}
    >
      {isOpen && (
        <>
          <EditableList
            items={sections.map((s) => s.content)}
            emptyText={`No ${lowerLabel}`}
            placeholder={`Add ${lowerLabel}...`}
            onAdd={handleAddSection}
            onEdit={handleEditSection}
            onDelete={(index) => { void handleDeleteSection(index); }}
            variant={type === "checklist_item" ? "step" : "bullet"}
            itemStates={sections.map((s) => ({ done: s.done ?? false }))}
            onToggleDone={(index) => { void handleToggleDone(index); }}
          />
          {isAddingNew && (
            <div className="mt-2 p-2 bg-[var(--color-bg-2)] rounded-[var(--radius-md)]">
              <InlineEditField
                value=""
                placeholder={`Add ${lowerLabel}...`}
                onSave={handleAddSection}
                onCancel={onAddComplete}
                allowEmpty={false}
                startInEditMode
                clearOnSave
                compact
              />
            </div>
          )}
        </>
      )}
    </SharedSectionGroup>
  );
}

export function TaskSections({ scope, sections, taskId }: TaskSectionsProps) {
  const [showTypeSelector, setShowTypeSelector] = useState(false);
  const [addingToType, setAddingToType] = useState<SectionType | null>(null);

  const groupedSections = groupSectionsByType(sections);
  const displayTypes = SECTION_TYPES.filter((t) => groupedSections.has(t) || t === addingToType);
  const handleAddComplete = useCallback(() => { setAddingToType(null); }, []);

  return (
    <div className="flex flex-col h-full">
      <div className="border-b border-[var(--color-line)] p-4">
        {showTypeSelector ? (
          <div className="space-y-3">
            <div className="flex items-center justify-between">
              <span className="text-content font-medium text-[var(--color-fg)]">Select type:</span>
              <button
                type="button"
                onClick={() => { setShowTypeSelector(false); }}
                className="p-1 rounded-[var(--radius-sm)] text-[var(--color-fg-mute)] hover:bg-[var(--color-bg-2)] hover:text-[var(--color-fg)] transition-colors cursor-pointer"
                title="Cancel"
              >
                <svg className="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
                </svg>
              </button>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {SECTION_TYPES.map((type) => (
                <Chip key={type} variant="filter" onClick={() => { setAddingToType(type); setShowTypeSelector(false); }}>
                  {SECTION_META[type].short}
                </Chip>
              ))}
            </div>
          </div>
        ) : (
          <Button
            variant="secondary"
            fullWidth
            onClick={() => { setShowTypeSelector(true); }}
            disabled={addingToType !== null}
            iconLeft={<svg className="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24"><path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 4v16m8-8H4" /></svg>}
          >
            Add Section
          </Button>
        )}
      </div>

      <div className="flex-1 overflow-auto">
        {displayTypes.length === 0 ? (
          <div className="px-4 py-6 text-center text-content text-[var(--color-fg-mute)]">No sections defined</div>
        ) : (
          <div>
            {displayTypes.map((type) => (
              <SectionGroup
                scope={scope}
                key={type}
                type={type}
                sections={groupedSections.get(type) ?? []}
                defaultOpen={type === "goal" || type === "checklist_item"}
                taskId={taskId}
                isAddingNew={addingToType === type}
                onAddComplete={handleAddComplete}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
