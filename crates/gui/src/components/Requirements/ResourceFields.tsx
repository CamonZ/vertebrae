import type { ResourceQuantity } from "../../bindings";
import { Button } from "../atoms/Button";
import { Input } from "../atoms/Input";
import { NumberInput } from "../atoms/NumberInput";
import { Select } from "../atoms/Select";
import { ACCELERATOR, VERBATIM, isAmount, isNamedResource } from "./requirements";

const NAMES = [
  { value: "cpu_cores", label: "CPU cores" },
  { value: "memory_mib", label: "Memory (MiB)" },
  { value: "disk_mib", label: "Disk space (MiB)" },
  { value: ACCELERATOR, label: "Accelerators" },
];

interface ResourceFieldsProps {
  resources: readonly ResourceQuantity[];
  disabled: boolean;
  showGaps: boolean;
  onChange: (resources: ResourceQuantity[]) => void;
}

/** How much of a machine each ticket reserves. */
export function ResourceFields({ resources, disabled, showGaps, onChange }: ResourceFieldsProps) {
  const used = resources.map(({ name }) => name);
  const free = NAMES.find(({ value }) => value === ACCELERATOR || !used.includes(value));

  return (
    <div className="space-y-2">
      {resources.map((resource, index) => {
        const label = `Resource ${String(index + 1)}`;
        const isAccelerator = resource.name.startsWith(ACCELERATOR);
        const replace = (change: Partial<ResourceQuantity>) => {
          onChange(resources.map((each, at) => (at === index ? { ...each, ...change } : each)));
        };

        return (
          <div key={index} className="flex items-center gap-2">
            <span className="w-44 shrink-0">
              <Select
                aria-label={`${label}: kind`}
                value={isAccelerator ? ACCELERATOR : resource.name}
                disabled={disabled}
                options={NAMES.map((option) => ({
                  ...option,
                  disabled: option.value !== ACCELERATOR && option.value !== resource.name && used.includes(option.value),
                }))}
                onChange={(event) => { replace({ name: event.target.value }); }}
              />
            </span>
            {isAccelerator && (
              <span className="min-w-0 flex-1">
                <Input
                  aria-label={`${label}: accelerator`}
                  value={resource.name.slice(ACCELERATOR.length)}
                  placeholder="e.g. cuda"
                  invalid={showGaps && !isNamedResource(resource.name)}
                  disabled={disabled}
                  {...VERBATIM}
                  onChange={(event) => { replace({ name: `${ACCELERATOR}${event.target.value}` }); }}
                />
              </span>
            )}
            <span className="w-36">
              <NumberInput
                aria-label={`${label}: amount`}
                value={resource.amount === 0 ? "" : String(resource.amount)}
                min={1}
                invalid={showGaps && !isAmount(resource.amount)}
                disabled={disabled}
                onValueChange={(text) => { replace({ amount: Number(text) || 0 }); }}
              />
            </span>
            <Button
              size="sm"
              variant="ghost"
              className="ml-auto"
              aria-label={`Remove ${label}`}
              disabled={disabled}
              onClick={() => { onChange(resources.filter((_, at) => at !== index)); }}
            >
              Remove
            </Button>
          </div>
        );
      })}
      {free && (
        <Button size="sm" disabled={disabled} onClick={() => { onChange([...resources, { name: free.value, amount: 0 }]); }}>
          Reserve a resource
        </Button>
      )}
    </div>
  );
}
