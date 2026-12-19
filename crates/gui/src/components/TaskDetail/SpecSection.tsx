import { useMemo } from "react";
import type { Section, SectionType } from "../../bindings";
import { InlineEditField } from "./InlineEditField";
import { Text } from "../atoms/Text";

interface SpecSectionProps {
  description: string | null;
  sections: Section[];
  onDescriptionChange?: ((value: string) => Promise<void>) | undefined;
}

const LIST_SECTIONS: ReadonlyArray<[SectionType, string]> = [
  ["constraint", "Constraints"],
  ["context", "Context"],
  ["current_behavior", "Current Behavior"],
  ["desired_behavior", "Desired Behavior"],
];

const TRAILING_SECTIONS: ReadonlyArray<[SectionType, string]> = [
  ["anti_pattern", "Anti Patterns"],
  ["failure_test", "Negative Tests"],
];

function SubLabel({ children }: { children: string }) {
  return (
    <Text variant="eyebrow" color="faint" as="h4">
      {children}
    </Text>
  );
}

function SectionList({ label, items }: { label: string; items: Section[] }) {
  if (items.length === 0) return null;

  return (
    <div className="space-y-1.5">
      <SubLabel>{label}</SubLabel>
      <ul className="space-y-1">
        {items.map((item, i) => (
          <li
            key={`${item.type}-${String(item.order ?? i)}`}
            className="flex items-start gap-2 text-content text-[var(--color-fg-soft)]"
          >
            <span className="mt-1.5 h-1.5 w-1.5 flex-shrink-0 rounded-full bg-[var(--color-fg-faint)]" />
            <span>{item.content}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function ChecklistItems({ items }: { items: Section[] }) {
  if (items.length === 0) return null;

  return (
    <div className="space-y-1.5">
      <SubLabel>Checklist Items</SubLabel>
      <ul className="space-y-1">
        {items.map((item, i) => {
          const done = item.done === true;
          return (
            <li
              key={`${item.type}-${String(item.order ?? i)}`}
              className="flex items-start gap-2 text-content text-[var(--color-fg-soft)]"
            >
              <span
                className={`mt-0.5 flex h-4 w-4 flex-shrink-0 items-center justify-center rounded-[var(--radius-xs)] border ${
                  done
                    ? "border-[var(--color-accent)] bg-[var(--color-accent)] text-[var(--color-bg)]"
                    : "border-[var(--color-line-strong)] text-transparent"
                }`}
                aria-hidden="true"
              >
                <svg className="h-3 w-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2.5} d="M5 13l4 4L19 7" />
                </svg>
              </span>
              <span className={done ? "text-[var(--color-fg-mute)] line-through" : undefined}>
                {item.content}
              </span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

export function SpecSection({
  description,
  sections,
  onDescriptionChange,
}: SpecSectionProps) {
  const byType = useMemo(() => {
    const map = new Map<SectionType, Section[]>();
    for (const s of sections) {
      const list = map.get(s.type);
      if (list) list.push(s);
      else map.set(s.type, [s]);
    }
    return map;
  }, [sections]);

  const goals = byType.get("goal") ?? [];

  return (
    <div className="space-y-4 pb-2" data-testid="spec-section">
      {goals.length > 0 && (
        <div className="space-y-1.5">
          <SubLabel>Goal</SubLabel>
          {goals.map((goal, i) => (
            <p
              key={`goal-${String(goal.order ?? i)}`}
              className="text-content text-[var(--color-fg)] leading-relaxed"
            >
              {goal.content}
            </p>
          ))}
        </div>
      )}

      <div className="space-y-1.5">
        <SubLabel>Description</SubLabel>
        {onDescriptionChange ? (
          <InlineEditField
            value={description || ""}
            placeholder="Click to add description"
            multiline
            rows={3}
            onSave={onDescriptionChange}
            displayPadding="p-0"
            renderDisplay={(v) => (
              <p className="t-prose whitespace-pre-wrap text-[var(--color-fg-soft)]">
                {v}
              </p>
            )}
          />
        ) : (
          <p className="t-prose whitespace-pre-wrap text-[var(--color-fg-soft)]">
            {description || (
              <span className="italic text-[var(--color-fg-mute)]">
                No description
              </span>
            )}
          </p>
        )}
      </div>

      {LIST_SECTIONS.map(([type, label]) => (
        <SectionList key={type} label={label} items={byType.get(type) ?? []} />
      ))}
      <ChecklistItems items={byType.get("checklist_item") ?? []} />
      {TRAILING_SECTIONS.map(([type, label]) => (
        <SectionList key={type} label={label} items={byType.get(type) ?? []} />
      ))}
    </div>
  );
}
