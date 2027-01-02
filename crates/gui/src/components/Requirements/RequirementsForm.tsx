import { useId, type ReactNode } from "react";
import type { Enforcement, ProjectPlacement, RequirementsDraft } from "../../bindings";
import { NOTE } from "../TaskDetail/placementStyles";
import { CapabilityFields } from "./CapabilityFields";
import { RepositoryFields } from "./RepositoryFields";
import { policyOf, withPolicy } from "./requirements";
import { ResourceFields } from "./ResourceFields";

function Section({ title, note, children }: { title: string; note: ReactNode; children: ReactNode }) {
  return (
    <section aria-label={title} className="space-y-2">
      <div>
        <h3 className="text-content font-medium text-[var(--color-fg)]">{title}</h3>
        <p className={NOTE}>{note}</p>
      </div>
      {children}
    </section>
  );
}

interface RuleProps {
  title: string;
  note: string;
  checked: boolean;
  disabled: boolean;
  onChange: (on: boolean) => void;
}

function Rule({ title, note, checked, disabled, onChange }: RuleProps) {
  const noteId = useId();

  return (
    <label className="flex cursor-pointer items-start gap-2">
      <input
        type="checkbox"
        className="mt-1 disabled:opacity-40"
        aria-label={title}
        aria-describedby={noteId}
        checked={checked}
        disabled={disabled}
        onChange={(event) => { onChange(event.target.checked); }}
      />
      <span>
        <span className="block text-content text-[var(--color-fg)]">{title}</span>
        <span id={noteId} className={`block ${NOTE}`}>{note}</span>
      </span>
    </label>
  );
}

interface EnforcementFieldsProps {
  enforcement: Enforcement;
  disabled: boolean;
  onChange: (enforcement: Enforcement) => void;
}

function EnforcementFields({ enforcement, disabled, onChange }: EnforcementFieldsProps) {
  return (
    <Section
      title="What Sacrum enforces"
      note="Allowing the project at a location is only permission. Until one of these is on, work may start on any connected machine, even without a checkout."
    >
      <Rule
        title="Enforce locations"
        note={
          enforcement.capabilities
            ? "Already part of enforcing requirements."
            : "Work starts only at locations that you allowed and that have a usable checkout."
        }
        checked={enforcement.locations}
        disabled={disabled}
        onChange={(locations) => { onChange({ ...enforcement, locations }); }}
      />
      <Rule
        title="Enforce requirements"
        note="The location must also be allowed, have a usable checkout, and meet everything below."
        checked={enforcement.capabilities}
        disabled={disabled}
        onChange={(capabilities) => { onChange({ ...enforcement, capabilities }); }}
      />
    </Section>
  );
}

interface RequirementsFormProps {
  draft: RequirementsDraft;
  project: ProjectPlacement;
  connectionId: string;
  disabled: boolean;
  showGaps: boolean;
  onChange: (draft: RequirementsDraft) => void;
}

export function RequirementsForm({ draft, project, connectionId, disabled, showGaps, onChange }: RequirementsFormProps) {
  const policy = policyOf(draft);
  const forTicket = draft.kind === "task";

  return (
    <div className="space-y-6">
      {draft.kind === "project" && (
        <EnforcementFields
          enforcement={draft.enforcement}
          disabled={disabled}
          onChange={(enforcement) => { onChange({ ...draft, enforcement }); }}
        />
      )}

      <Section title="Repositories" note="Each one that is ticked must be checked out on the machine.">
        <RepositoryFields
          repositories={project.repositories}
          requiredIds={policy.repository_ids}
          inheritedIds={forTicket ? (project.policy?.repository_ids ?? []) : []}
          disabled={disabled}
          connectionId={connectionId}
          projectId={forTicket ? null : project.project_id}
          onChange={(repository_ids) => { onChange(withPolicy(draft, { ...policy, repository_ids })); }}
        />
      </Section>

      <Section title="Tools, services and systems" note="A machine must meet every one of these.">
        <CapabilityFields
          requirements={policy.requirements}
          disabled={disabled}
          showGaps={showGaps}
          onChange={(requirements) => { onChange(withPolicy(draft, { ...policy, requirements })); }}
        />
      </Section>

      <Section
        title="Resources"
        note={forTicket ? "Reserved for this ticket; where the project asks for the same, the larger amount counts." : "Reserved for each ticket while it runs."}
      >
        <ResourceFields
          resources={policy.resources}
          disabled={disabled}
          showGaps={showGaps}
          onChange={(resources) => { onChange(withPolicy(draft, { ...policy, resources })); }}
        />
      </Section>
    </div>
  );
}
