/**
 * Display order of one execution's harness events.
 *
 * Live views receive every event; compacted history keeps only an item's
 * final rows, so its first event may be missing. Sacrum stamps every event
 * of a logical item with `item_started_at`, the acceptance time of the
 * item's first event, so items can be placed where they first appeared.
 *
 * Only explicit turn and lifecycle boundaries split a stream into segments:
 * session and turn starts, turn inputs, turn and run ends, errors and
 * session closes. They keep their stream sequence position, so lifecycle
 * processing still sees the updates it terminates first, and nothing moves
 * across them.
 *
 * Within a segment, logical items — a tool's events by `tool_call_id`, any
 * other event by `correlation.item_id` — sort by placement, and each item's
 * updates apply in sequence. Events without an item id (usage, background
 * work, uncorrelated diagnostics) never imply a boundary: they sort at their
 * own `item_started_at`, or for legacy rows right after the event before
 * them in sequence.
 */

/** The fields of a harness event that ordering reads. */
export interface OrderedEvent {
  type: string;
  event_id: string;
  sequence?: number;
  correlation?: { turn_id?: string; item_id?: string };
  data: Record<string, unknown>;
}

/** One deduplicated event with its stored row's timestamps. */
export interface OrderRow {
  raw: OrderedEvent;
  execution: string;
  stream: string;
  createdAt: string;
  itemStartedAt?: string | null;
}

type TimestampOrder = [number, number];

const BEFORE_ALL: TimestampOrder = [Number.NEGATIVE_INFINITY, 0];
const AFTER_ALL: TimestampOrder = [Number.POSITIVE_INFINITY, 0];

/** Exact order key for an RFC 3339 timestamp, keeping sub-millisecond digits. */
export function timestampOrder(value: string): TimestampOrder {
  const fraction = /\.(\d+)/.exec(value)?.[1] ?? "";
  const seconds = Date.parse(value.replace(/\.\d+/, ""));
  return [
    Number.isNaN(seconds) ? Number.POSITIVE_INFINITY : seconds,
    Number(fraction.padEnd(9, "0").slice(0, 9)),
  ];
}

const compareTimestamps = (a: TimestampOrder, b: TimestampOrder) =>
  a[0] - b[0] || a[1] - b[1];
const latest = (a: TimestampOrder, b: TimestampOrder) =>
  compareTimestamps(a, b) < 0 ? b : a;
const earliest = (a: TimestampOrder, b: TimestampOrder) =>
  compareTimestamps(a, b) < 0 ? a : b;

const TOOL_EVENTS = new Set(["tool_call", "tool_output", "file_change"]);

/** Explicit turn and lifecycle boundaries; the only events that split segments. */
export const BOUNDARY_EVENTS = new Set([
  "session_started",
  "turn_started",
  "turn_input",
  "turn_finished",
  "run_finished",
  "error",
  "session_closed",
]);
const TURN_STARTS = new Set(["turn_started", "turn_input"]);

const nonEmpty = (value: unknown) =>
  typeof value === "string" && value.length > 0 ? value : undefined;

/**
 * The logical item an event updates, scoped to its stream, or undefined for
 * a boundary or an event without an item id.
 */
export function logicalItem(raw: OrderedEvent, stream: string) {
  if (BOUNDARY_EVENTS.has(raw.type)) return undefined;
  const toolId = TOOL_EVENTS.has(raw.type)
    ? nonEmpty(raw.data.tool_call_id)
    : undefined;
  if (toolId) return JSON.stringify(["tool", stream, toolId]);
  const itemId = nonEmpty(raw.correlation?.item_id);
  if (itemId) return JSON.stringify(["item", stream, itemId]);
  return undefined;
}

type Kind = "boundary" | "item" | "event";

interface Sequenced<T extends OrderRow> {
  row: T;
  /** Logical item, or the event itself when it has none. */
  item: string;
  kind: Kind;
  sequence: number;
}

/**
 * Each item's placement: its `item_started_at`, shared by all its events,
 * or for legacy items their earliest `created_at`.
 */
function itemPlacements(rows: readonly Sequenced<OrderRow>[]) {
  const started = new Map<string, TimestampOrder>();
  const created = new Map<string, TimestampOrder>();
  const keepEarliest = (
    map: Map<string, TimestampOrder>,
    item: string,
    value: string
  ) => {
    const order = timestampOrder(value);
    const held = map.get(item);
    map.set(item, held ? earliest(held, order) : order);
  };
  for (const { item, row } of rows) {
    if (row.itemStartedAt) keepEarliest(started, item, row.itemStartedAt);
    keepEarliest(created, item, row.createdAt);
  }
  return new Map(
    [...created].map(([item, order]) => [item, started.get(item) ?? order])
  );
}

/** Where an event sorts within its execution; compared field by field. */
interface OrderKey {
  /** Placement clamped into the event's segment between boundaries. */
  at: TimestampOrder;
  segment: number;
  /** 0 for the boundary that opens the segment, so it leads it. */
  boundary: number;
  placement: TimestampOrder;
  sequence: number;
  stream: string;
}

function compareOrderKeys(a: OrderKey, b: OrderKey) {
  return (
    compareTimestamps(a.at, b.at) ||
    a.segment - b.segment ||
    a.boundary - b.boundary ||
    compareTimestamps(a.placement, b.placement) ||
    a.sequence - b.sequence ||
    (a.stream < b.stream ? -1 : a.stream > b.stream ? 1 : 0)
  );
}

function recordFirst(
  firstSegmentOf: Map<string, number>,
  turnId: string | undefined,
  segment: number
) {
  if (turnId !== undefined && !firstSegmentOf.has(turnId))
    firstSegmentOf.set(turnId, segment);
}

/**
 * Walk one stream in sequence; each boundary opens the next segment, and
 * segments up to the next turn start belong to the current turn.
 */
function walkSegments<T extends OrderRow>(
  sorted: readonly Sequenced<T>[],
  placement: (entry: Sequenced<T>) => TimestampOrder
) {
  const windows: TimestampOrder[] = [BEFORE_ALL];
  const walked = new Map<Sequenced<T>, number>();
  const firstSegmentOf = new Map<string, number>();
  const lastSegmentOf = new Map<string, number>();
  let turnId: string | undefined;
  for (const entry of sorted) {
    if (entry.kind === "boundary") {
      const segment = windows.length;
      windows.push(
        latest(placement(entry), windows[segment - 1] ?? BEFORE_ALL)
      );
      if (TURN_STARTS.has(entry.row.raw.type)) {
        turnId = entry.row.raw.correlation?.turn_id;
        recordFirst(firstSegmentOf, turnId, segment);
      }
      if (turnId !== undefined) lastSegmentOf.set(turnId, segment);
    }
    walked.set(entry, windows.length - 1);
  }
  return { windows, walked, firstSegmentOf, lastSegmentOf };
}

/**
 * Segment an item started in, from its `item_started_at`: the last segment
 * opening at or before it, but never before its own turn's start. History
 * compaction can drop an item's first events, and this keeps the item where
 * it first appeared rather than where its surviving updates fall.
 */
function startedSegment<T extends OrderRow>(
  entry: Sequenced<T>,
  { windows, firstSegmentOf }: ReturnType<typeof walkSegments<T>>
) {
  const { itemStartedAt } = entry.row;
  if (!itemStartedAt || entry.kind === "boundary") return undefined;
  const started = timestampOrder(itemStartedAt);
  let segment = 0;
  while (
    segment + 1 < windows.length &&
    compareTimestamps(windows[segment + 1] ?? AFTER_ALL, started) <= 0
  )
    segment++;
  const turnId = entry.row.raw.correlation?.turn_id;
  const turnStart = turnId === undefined ? 0 : firstSegmentOf.get(turnId);
  return Math.max(segment, turnStart ?? 0);
}

/**
 * Each item's segment: the earliest any of its events falls in, where an
 * event correlated to an earlier turn (a late update) counts from that
 * turn's last segment, before the next turn's input, and an item that
 * started before its surviving events counts from where it started.
 */
function itemSegments<T extends OrderRow>(
  sorted: readonly Sequenced<T>[],
  walk: ReturnType<typeof walkSegments<T>>
) {
  const { walked, lastSegmentOf } = walk;
  const segmentOf = (entry: Sequenced<T>) => {
    const walk = walked.get(entry) ?? 0;
    const turnId = entry.row.raw.correlation?.turn_id;
    const owner = turnId === undefined ? undefined : lastSegmentOf.get(turnId);
    return entry.kind !== "boundary" && owner !== undefined && owner < walk
      ? owner
      : walk;
  };
  const segments = new Map<string, number>();
  for (const entry of sorted) {
    const segment = Math.min(
      segmentOf(entry),
      startedSegment(entry, walk) ?? Number.POSITIVE_INFINITY
    );
    segments.set(
      entry.item,
      Math.min(segment, segments.get(entry.item) ?? segment)
    );
  }
  return segments;
}

/**
 * Each event's placement in one stream: its item's, or for a legacy event
 * without an item the placement of the event before it in sequence.
 */
function eventPlacements<T extends OrderRow>(
  sorted: readonly Sequenced<T>[],
  placements: ReadonlyMap<string, TimestampOrder>
) {
  const placed = new Map<Sequenced<T>, TimestampOrder>();
  let previous = BEFORE_ALL;
  for (const entry of sorted) {
    if (entry.kind !== "event" || entry.row.itemStartedAt)
      previous = placements.get(entry.item) ?? BEFORE_ALL;
    placed.set(entry, previous);
  }
  return placed;
}

function streamOrderKeys<T extends OrderRow>(
  entries: Sequenced<T>[],
  placements: ReadonlyMap<string, TimestampOrder>,
  keys: Map<Sequenced<T>, OrderKey>
) {
  const sorted = [...entries].sort((a, b) => a.sequence - b.sequence);
  const placed = eventPlacements(sorted, placements);
  const placement = (entry: Sequenced<T>) => placed.get(entry) ?? BEFORE_ALL;
  const walk = walkSegments(sorted, placement);
  const segments = itemSegments(sorted, walk);

  for (const entry of sorted) {
    const segment = segments.get(entry.item) ?? 0;
    const opensAt = walk.windows[segment] ?? BEFORE_ALL;
    const closesAt = walk.windows[segment + 1] ?? AFTER_ALL;
    const boundary = entry.kind === "boundary";
    keys.set(entry, {
      at: boundary
        ? opensAt
        : latest(opensAt, earliest(placement(entry), closesAt)),
      segment,
      boundary: boundary ? 0 : 1,
      placement: placement(entry),
      sequence: entry.sequence,
      stream: entry.row.stream,
    });
  }
}

function groupBy<T>(rows: readonly T[], keyOf: (row: T) => string) {
  const groups = new Map<string, T[]>();
  for (const row of rows) {
    const group = groups.get(keyOf(row));
    if (group) group.push(row);
    else groups.set(keyOf(row), [row]);
  }
  return groups;
}

/**
 * Order in which rows must be processed: each stream's sequenced events
 * refill the positions they occupy in stream sequence, so lifecycle events
 * always follow the updates before them and precede those after them.
 */
export function sequenceHarnessRows<T extends OrderRow>(
  rows: readonly T[]
): T[] {
  const sequenced = rows.filter((row) => typeof row.raw.sequence === "number");
  const slots = groupBy(sequenced, (row) => row.stream);
  for (const group of slots.values())
    group.sort((a, b) => (b.raw.sequence ?? 0) - (a.raw.sequence ?? 0));
  return rows.map((row) =>
    typeof row.raw.sequence === "number"
      ? (slots.get(row.stream)?.pop() ?? row)
      : row
  );
}

/** Each row's display position, from {@link orderHarnessRows}. */
export function displayRanks<T extends OrderRow>(rows: readonly T[]) {
  return new Map(orderHarnessRows(rows).map((row, rank) => [row, rank]));
}

/**
 * Display order of deduplicated rows. Each execution's sequenced events
 * refill the positions they occupy, in key order; unsequenced events keep
 * their position. Display order only places items; reduce rows in
 * {@link sequenceHarnessRows} order.
 */
export function orderHarnessRows<T extends OrderRow>(rows: readonly T[]): T[] {
  const sequenced: Sequenced<T>[] = [];
  for (const row of rows) {
    const { sequence } = row.raw;
    if (typeof sequence !== "number") continue;
    const item = logicalItem(row.raw, row.stream);
    sequenced.push({
      row,
      item: item ?? JSON.stringify(["event", row.stream, row.raw.event_id]),
      kind: item
        ? "item"
        : BOUNDARY_EVENTS.has(row.raw.type)
          ? "boundary"
          : "event",
      sequence,
    });
  }

  const placements = itemPlacements(sequenced);
  const keys = new Map<Sequenced<T>, OrderKey>();
  for (const entries of groupBy(sequenced, (e) => e.row.stream).values())
    streamOrderKeys(entries, placements, keys);

  const slots = groupBy(sequenced, (entry) => entry.row.execution);
  const key = (entry: Sequenced<T>) => keys.get(entry) as OrderKey;
  for (const group of slots.values())
    group.sort((a, b) => compareOrderKeys(key(b), key(a)));
  return rows.map((row) =>
    typeof row.raw.sequence === "number"
      ? (slots.get(row.execution)?.pop()?.row ?? row)
      : row
  );
}
