import { Fragment, memo, useState, type ReactNode } from "react";
import { IdChip } from "../shared/HearthPrimitives";
import { KIND_LABELS } from "../WorkflowAtlas/stepKinds";
import { ToolActivityGroup } from "./toolActivity/ToolActivityGroup";
import { groupToolMessages } from "./toolActivity/grouping";
import { EventRow, ToolChanges } from "./EventRow";
import type {
  Message,
  StepKind,
  Thread as ThreadModel,
  ThreadMode,
  ThreadNavNode,
  ThreadReveal,
  ThreadStatus,
  ThreadStep,
  Turn as TurnModel,
} from "./types";
import { messageMatches, threadMatches, useThreadFindQuery } from "./find";

function StatusMark({ status }: { status?: ThreadStatus | undefined }): ReactNode {
  if (status === "running") return <span className="sth-spin" />;
  const bg = status === "err" ? "var(--err)" : status === "waiting" ? "var(--warn)" : "var(--ok)";
  return <span className="sth-status" style={{ background: bg }} />;
}

interface SharedProps {
  mode: ThreadMode;
  reveal: ThreadReveal;
  selectedEvt?: string | null | undefined;
  onSelect?: ((id: string) => void) | undefined;
  registerRef?: ((id: string, el: HTMLElement | null) => void) | undefined;
  onFocus?: ((thread: ThreadModel) => void) | undefined;
  onChildRun?: ((runId: string) => void) | undefined;
}

interface TurnProps extends SharedProps {
  turn: TurnModel;
  tindex: number;
  showSep: boolean;
  depth: number;
}

function useToolGroupKeys(groups: ReturnType<typeof groupToolMessages>) {
  const [anchors, setAnchors] = useState<ReadonlySet<string>>(() => new Set());
  const next = new Set<string>();
  const keys = groups.map((group) => {
    if (!Array.isArray(group)) return undefined;
    const anchor = group.find((call) => anchors.has(call.evt)) ?? group.at(0);
    if (!anchor) return undefined;
    next.add(anchor.evt);
    return `tools:${anchor.evt}`;
  });
  if (next.size !== anchors.size || [...next].some((id) => !anchors.has(id))) setAnchors(next);
  return keys;
}

function renderMessageRow(
  m: Message,
  i: number,
  depth: number,
  findQuery: string,
  shared: SharedProps
): ReactNode {
  if (m.type === "spawn") {
    return <Thread key={m.thread.id} thread={m.thread} depth={depth + 1} {...shared} />;
  }
  if (shared.reveal === "shallow" && m.type === "system") return null;
  const row = (
    <EventRow
      key={m.evt || i}
      {...m}
      selected={shared.selectedEvt === m.evt}
      onClick={shared.onSelect ? () => { shared.onSelect?.(m.evt); } : undefined}
      onChildRun={shared.onChildRun}
    />
  );
  return findQuery && messageMatches(m, findQuery)
    ? <div key={m.evt || i} className="evfind" data-find-match="">{row}</div>
    : row;
}

/** Memoized: mounting more of a long transcript leaves its other turns alone. */
const Turn = memo(function Turn(props: TurnProps): ReactNode {
  const { turn, tindex, showSep, depth, ...shared } = props;
  const groups = groupToolMessages(turn.messages);
  const groupKeys = useToolGroupKeys(groups);
  const findQuery = useThreadFindQuery();
  return (
    <Fragment>
      {showSep ? (
        <div className={`turn-sep ${shared.mode}`}>
          {shared.mode === "timed" ? <div /> : null}
          <div className="lab">Turn {tindex + 1}</div>
        </div>
      ) : null}
      {groups.map((m, i) =>
        Array.isArray(m) ? (
          <ToolActivityGroup
            key={groupKeys.at(i)}
            calls={m}
            renderChanges={(call) => <ToolChanges {...call} />}
            {...(shared.selectedEvt !== undefined ? { selectedEvt: shared.selectedEvt } : {})}
            {...(shared.onSelect ? { onSelect: shared.onSelect } : {})}
          />
        ) : (
          renderMessageRow(m, i, depth, findQuery, shared)
        )
      )}
    </Fragment>
  );
});

export interface ThreadProps extends Partial<SharedProps> {
  thread: ThreadModel;
  depth?: number;
  mode?: ThreadMode;
  reveal?: ThreadReveal;
  showHead?: boolean;
  interactive?: boolean;
  readOnly?: boolean;
}

function formatMeta(sum: ThreadModel["summary"]): string {
  const parts: string[] = [];
  if (sum?.turns != null) parts.push(`${String(sum.turns)} turns`);
  if (sum?.tools != null) parts.push(`${String(sum.tools)} tools`);
  if (sum?.dur) parts.push(sum.dur);
  return parts.join(" · ");
}

function NestedThread({
  thread, kind, mode, open, labelMatch, bodyTurns, registerRef, onSelect, onFocus, onToggle,
}: {
  thread: ThreadModel;
  kind: StepKind;
  mode: ThreadMode;
  open: boolean;
  labelMatch: boolean;
  bodyTurns: ReactNode;
  registerRef?: SharedProps["registerRef"];
  onSelect?: SharedProps["onSelect"];
  onFocus?: SharedProps["onFocus"];
  onToggle: () => void;
}): ReactNode {
  return (
    <div className={`thr-row ${mode}`}>
      {mode === "timed" ? <div /> : null}
      <div className={`subthread k-${kind}${open ? " open" : ""}`} ref={(el) => { registerRef?.(thread.id, el); }}>
        <div className="sth-sum" data-find-match={labelMatch ? "" : undefined} onClick={() => { onToggle(); onSelect?.(thread.id); }}>
          <span className="sth-spawn">⤷</span>
          <StatusMark status={thread.summary?.status} />
          <span className="sth-kind">{thread.spawnLabel || "Subagent"}</span>
          <span className="sth-name">{thread.label}</span>
          <span className="sth-meta">{formatMeta(thread.summary)}</span>
          <IdChip id={thread.id} />
          {onFocus ? (
            <button type="button" className="sth-focus" title="Open in focus" onClick={(e) => { e.stopPropagation(); onFocus(thread); }}>⤢</button>
          ) : null}
          <span className="sth-chev">▾</span>
        </div>
        {open ? <div className="sth-body">{bodyTurns}</div> : null}
      </div>
    </div>
  );
}

function ThreadHeadWhen({ at, rel }: { at?: string | undefined; rel?: string | undefined }): ReactNode {
  return <div className="evwhen">{at}{rel && <span className="rel">{rel}</span>}</div>;
}

function RootThreadHead({
  thread, kind, mode, selected, labelMatch, actions, onSelect,
}: {
  thread: ThreadModel;
  kind: StepKind;
  mode: ThreadMode;
  selected: boolean;
  labelMatch: boolean;
  actions?: ReactNode;
  onSelect?: SharedProps["onSelect"];
}): ReactNode {
  const st: Partial<ThreadStep> = thread.step ?? {};
  const sum = thread.summary;
  return (
    <div className={`thread-head ${mode}${selected ? " sel" : ""} k-${kind}`} data-find-match={labelMatch ? "" : undefined}>
      {mode === "timed" && <ThreadHeadWhen at={st.at} rel={st.rel} />}
      <div className="th-bar" onClick={() => { onSelect?.(thread.id); }}>
        <span className="th-tick" />
        <span className="th-arrow">→</span>
        <span className="th-name">{st.to || thread.label}</span>
        <span className="th-kind">{KIND_LABELS[kind]}</span>
        {sum?.turns != null && <span className="th-sum">{sum.turns} turns · {sum.tools} tools</span>}
        {thread.id && <IdChip id={thread.id} />}
        {actions}
        {st.runtime && <span className="th-rt">{st.runtime}</span>}
      </div>
    </div>
  );
}

const matchesLabel = (thread: ThreadModel, q: string): boolean =>
  Boolean(q) && [thread.label, thread.spawnLabel, thread.step?.to].some((v) => v?.toLowerCase().includes(q));

/** One transcript, with execution boundaries that remain deep-link targets. */
export function RunConversation({
  runId, executions, renderStepActions, ...shared
}: SharedProps & {
  runId: string;
  executions: readonly ThreadModel[];
  renderStepActions?: (executionId: string) => ReactNode;
}) {
  const query = useThreadFindQuery();
  return (
    <div className="thread" data-run-conversation={runId}>
      <div className="thread-body">
        {executions.map((execution) => (
          <Fragment key={execution.id}>
            <div data-thread-id={execution.id}>
              <RootThreadHead
                thread={execution}
                kind={execution.step?.kind ?? execution.kind ?? "llm"}
                mode={shared.mode}
                selected={shared.selectedEvt === execution.id}
                labelMatch={matchesLabel(execution, query)}
                actions={renderStepActions?.(execution.id)}
                onSelect={shared.onSelect}
              />
            </div>
            {execution.turns.map((turn, index) => (
              <Turn key={turn.id} turn={turn} tindex={index} showSep={false} depth={0} {...shared} />
            ))}
          </Fragment>
        ))}
      </div>
    </div>
  );
}

export function Thread({
  thread, depth = 0, mode = "timed", reveal = "deep", showHead = true,
  selectedEvt, onSelect, registerRef, onFocus, onChildRun,
}: ThreadProps): ReactNode {
  const nested = depth > 0;
  const [userOpen, setOpen] = useState(!nested);
  const findQuery = useThreadFindQuery();
  const open = userOpen || (nested && threadMatches(thread, findQuery));
  const labelMatch = matchesLabel(thread, findQuery);
  const kind: StepKind = thread.step?.kind ?? thread.kind ?? "llm";
  const showTurns = reveal === "deep" && thread.turns.length > 1;
  const shared: SharedProps = { mode, reveal, selectedEvt, onSelect, registerRef, onFocus, onChildRun };

  const bodyTurns = (
    <div className="thread-body">
      {thread.turns.map((t, i) => (
        <Turn key={t.id || i} turn={t} tindex={showTurns ? i : 0} showSep={showTurns} depth={depth} {...shared} />
      ))}
    </div>
  );

  if (nested) {
    return (
      <NestedThread
        thread={thread} kind={kind} mode={mode} open={open} labelMatch={labelMatch}
        bodyTurns={bodyTurns} registerRef={registerRef} onSelect={onSelect} onFocus={onFocus}
        onToggle={() => { setOpen((o) => !o); }}
      />
    );
  }

  return (
    <div className="thread" ref={(el) => { registerRef?.(thread.id, el); }}>
      {showHead && (
        <RootThreadHead
          thread={thread} kind={kind} mode={mode} selected={selectedEvt === thread.id}
          labelMatch={labelMatch} onSelect={onSelect}
        />
      )}
      {bodyTurns}
    </div>
  );
}

const navNodeFor = (th: ThreadModel, depth: number): ThreadNavNode => ({
  id: th.id,
  label: (th.step?.to || th.label) ?? "",
  kind: th.step?.kind ?? th.kind ?? "llm",
  depth,
  summary: th.summary ?? {},
});

// eslint-disable-next-line react-refresh/only-export-components
export function flattenThreads(threads: ThreadModel[], depth = 0, out: ThreadNavNode[] = []): ThreadNavNode[] {
  for (const th of threads) {
    out.push(navNodeFor(th, depth));
    const spawned = th.turns.flatMap((t) => t.messages).filter((m) => m.type === "spawn").map((m) => m.thread);
    if (spawned.length > 0) flattenThreads(spawned, depth + 1, out);
  }
  return out;
}
