import { useState } from "react";

type JsonBranchValue = readonly unknown[] | Readonly<Record<string, unknown>>;

function isBranch(value: unknown): value is JsonBranchValue {
  return typeof value === "object" && value !== null;
}

function entriesOf(value: JsonBranchValue): [string, unknown][] {
  return Array.isArray(value)
    ? value.map((child, index) => [String(index), child])
    : Object.entries(value);
}

function JsonBranch({
  name,
  value,
  depth,
}: {
  name: string | null;
  value: JsonBranchValue;
  depth: number;
}) {
  const [open, setOpen] = useState(depth < 2);
  const entries = entriesOf(value);
  const [opening, closing] = Array.isArray(value) ? ["[", "]"] : ["{", "}"];

  return (
    <details
      open={open}
      onToggle={(event) => {
        setOpen(event.currentTarget.open);
      }}
    >
      <summary className="json-tree-row">
        {name !== null && <span className="json-tree-key">{name}</span>}
        <span className="json-tree-count">
          {opening}
          {entries.length}
          {closing}
        </span>
      </summary>

      {open && (
        <ul className="json-tree-children">
          {entries.map(([key, child]) => (
            <li key={key}>
              <JsonNode name={key} value={child} depth={depth + 1} />
            </li>
          ))}
        </ul>
      )}
    </details>
  );
}

function JsonNode({
  name,
  value,
  depth,
}: {
  name: string | null;
  value: unknown;
  depth: number;
}) {
  if (isBranch(value))
    return <JsonBranch name={name} value={value} depth={depth} />;

  return (
    <div className="json-tree-row json-tree-leaf">
      {name !== null && <span className="json-tree-key">{name}</span>}
      <span className="json-tree-value">{JSON.stringify(value)}</span>
    </div>
  );
}

export function JsonTree({ value }: { value: unknown }) {
  return (
    <div className="json-tree" data-testid="artifact-json-tree">
      <JsonNode name={null} value={value} depth={0} />
    </div>
  );
}
