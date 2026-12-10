import type { ReviewCodeEntity } from "../../bindings";

export type CodeEntity = ReviewCodeEntity;

type RangedEntity = Extract<CodeEntity, { start: number }>;

const ENTITY_ORIGIN = "entity:";

const isRanged = (entity: CodeEntity): entity is RangedEntity =>
  entity.kind === "function" ||
  entity.kind === "block";

export function entityKey(entity: CodeEntity): string {
  return JSON.stringify(
    isRanged(entity)
      ? [entity.kind, entity.path, entity.start, entity.end]
      : [entity.kind, entity.path]
  );
}

export const sameEntity = (a: CodeEntity, b: CodeEntity) =>
  entityKey(a) === entityKey(b);

const lines = ({ path, start, end }: RangedEntity) =>
  `${path}:L${String(start)}-L${String(end)}`;

export function entityName(entity: CodeEntity): string {
  switch (entity.kind) {
    case "block":
      return `block at ${lines(entity)}`;
    case "function":
      return entity.name
        ? `function ${entity.name} at ${lines(entity)}`
        : `function at ${lines(entity)}`;
    case "file":
      return `file ${entity.path}`;
    case "diff":
      return `the whole change to ${entity.path}`;
  }
}

const READ: Record<CodeEntity["kind"], string> = {
  function:
    "Read the whole function from the working directory before judging: the diff shows only its changed lines.",
  block:
    "Read the whole block from the working directory before judging: the diff shows only its changed lines.",
  file: "Read the whole file from the working directory before judging, including code this change did not touch.",
  diff: "Read the whole file and every changed line of it before judging, not only the lines this discussion is anchored to.",
};

export const entityContext = (entity: CodeEntity) => ({
  scope: entityName(entity),
  read: READ[entity.kind],
});

type Fields = Record<string, unknown>;

const isLine = (value: unknown) =>
  typeof value === "number" && Number.isInteger(value) && value >= 0;

const isRange = ({ start, end }: Fields) => isLine(start) && isLine(end);

const isName = ({ name }: Fields) =>
  name === undefined || name === null || typeof name === "string";

const VALID_FIELDS = new Map<unknown, (fields: Fields) => boolean>([
  ["block", isRange],
  ["function", (fields) => isRange(fields) && isName(fields)],
  ["file", () => true],
  ["diff", () => true],
]);

function isCodeEntity(value: unknown): value is CodeEntity {
  if (typeof value !== "object" || value === null) return false;

  const fields = value as Fields;
  const valid = VALID_FIELDS.get(fields.kind);

  return typeof fields.path === "string" && !!valid?.(fields);
}

export function entityFromOrigin(
  originRef: string | null | undefined
): CodeEntity | undefined {
  if (!originRef?.startsWith(ENTITY_ORIGIN)) return undefined;

  try {
    const value: unknown = JSON.parse(originRef.slice(ENTITY_ORIGIN.length));

    return isCodeEntity(value) ? value : undefined;
  } catch {
    return undefined;
  }
}
