import { useState, type ReactNode } from "react";
import { errorMessage } from "../../query";
import { InlineEditField } from "../TaskDetail/InlineEditField";
import { Toggle } from "../Toggle";
import { parseWorkflowOrder, type WorkflowFields, type WorkflowPatch } from "./workflowFields";

interface WorkflowPropertiesProps {
  fields: WorkflowFields;
  onChange: (patch: WorkflowPatch) => Promise<void> | void;
}

function PropertyRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <span className="pt-0.5 text-secondary text-[var(--color-fg-mute)]">{label}</span>
      <div className="min-w-0">{children}</div>
    </>
  );
}

function validateOrder(value: string): string | null {
  return parseWorkflowOrder(value) === null ? "Order must be a whole number" : null;
}

export function WorkflowProperties({ fields, onChange }: WorkflowPropertiesProps) {
  const [defaultError, setDefaultError] = useState<string | null>(null);

  const save = (patch: WorkflowPatch) => Promise.resolve(onChange(patch));

  const toggleDefault = (isDefault: boolean) => {
    setDefaultError(null);
    save({ isDefault }).catch((cause: unknown) => { setDefaultError(errorMessage(cause)); });
  };

  return (
    <div className="grid grid-cols-[8.5rem_minmax(0,1fr)] items-start gap-x-3 gap-y-2" data-testid="workflow-properties">
      <PropertyRow label="Factory">
        <InlineEditField
          label="Factory"
          value={fields.factoryName}
          placeholder="No factory"
          onSave={(factoryName) => save({ factoryName })}
        />
      </PropertyRow>

      <PropertyRow label="Board column">
        <InlineEditField
          label="Board column"
          value={fields.kanbanColumn}
          placeholder="No column"
          onSave={(kanbanColumn) => save({ kanbanColumn })}
        />
      </PropertyRow>

      <PropertyRow label="Order">
        <InlineEditField
          label="Order"
          value={String(fields.order)}
          allowEmpty={false}
          monospace
          validate={validateOrder}
          onSave={(order) => save({ order: parseWorkflowOrder(order) ?? fields.order })}
        />
      </PropertyRow>

      <PropertyRow label="Default">
        <div className="flex items-center gap-2 pt-0.5">
          <Toggle checked={fields.isDefault} label="Default workflow for new tasks" onChange={toggleDefault} />
          <span className="text-secondary text-[var(--color-fg-soft)]">
            {fields.isDefault ? "New tasks start here" : "Not the default for new tasks"}
          </span>
        </div>
        {defaultError && <p role="alert" className="mt-1 text-secondary text-[var(--color-err)]">{defaultError}</p>}
      </PropertyRow>
    </div>
  );
}
