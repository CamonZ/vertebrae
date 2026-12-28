import { useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import type { GithubCiChain, GithubPrCheck } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { Select } from "../../components/atoms/Select";
import { CheckGlyph } from "../../components/ChatWindow/workspace/CheckGlyph";
import { GithubFailureText } from "../../components/ChatWindow/workspace/PrFailure";
import { useNow } from "../../hooks/useWorktreePr";
import type { LinkedPr } from "../../query/prLinks";
import { formatDurationMs } from "../../utils/formatDuration";
import { isAbsoluteHttpUrl, openExternalUrl } from "../../utils/openExternalUrl";
import {
  calendarDay,
  clock,
  lengthLabel,
  placeOf,
  sentencesOf,
  statusOf,
  ticksOf,
  timelineOf,
  type Bar,
  type RunRead,
  type Span,
  type Timeline,
  type TimelineGroup,
} from "./ciBars";
import { plural } from "../reviews/reviewRows";
import { useCiRuns } from "./useCiRuns";
import "./ciTimeline.css";

const lengthOfSpan = ({ start, end }: Span) => formatDurationMs(end - start);

const stretch = (from: number, to: number, axis: Span): CSSProperties => ({
  left: `${String(placeOf(from, axis))}%`,
  width: `${String(placeOf(to, axis) - placeOf(from, axis))}%`,
});

const describe = (bar: Bar) =>
  [
    `${bar.name}, ${statusOf(bar)}`,
    ...sentencesOf(bar),
    ...(bar.onChain ? ["On the chain that set the total"] : []),
  ].join(". ");

const ROW = "ci-row";

/** ↑ and ↓ go from bar to bar, over all workflows; Home and End to the ends. */
function moveOverBars(event: KeyboardEvent<HTMLElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const rows = [...event.currentTarget.querySelectorAll<HTMLButtonElement>(`.${ROW}`)];
  const at = rows.findIndex((row) => row === event.target);
  if (at < 0) return;
  const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: rows.length - 1 }[event.key];
  if (to === undefined) return;
  event.preventDefault();
  event.stopPropagation();
  rows[to]?.focus();
}

function Row({ bar, axis, tabbable, onShow }: { bar: Bar; axis: Span; tabbable: boolean; onShow: () => void }) {
  const { created, started, end, status, url } = bar;
  return (
    <li>
      <button
        type="button"
        className={ROW}
        data-chain={bar.onChain || undefined}
        tabIndex={tabbable ? 0 : -1}
        aria-label={describe(bar)}
        onFocus={onShow}
        onMouseEnter={onShow}
        onClick={() => { if (isAbsoluteHttpUrl(url)) openExternalUrl(url); }}
      >
        <span className="ci-name"><CheckGlyph status={status} /><span>{bar.name}</span></span>
        <span className="ci-track">
          {created !== null && <span className="ci-wait" style={stretch(created, Math.max(created, started ?? end), axis)} />}
          {started !== null && <span className={`ci-bar is-${status}`} style={stretch(started, end, axis)} />}
        </span>
        <span className="ci-length">{lengthLabel(bar)}</span>
      </button>
    </li>
  );
}

const Reason = ({ children }: { children: ReactNode }) => <p className="ci-note">{children}</p>;

/** Why no chain is marked, if none is. */
function NoChain({ chain, onRetry }: { chain: GithubCiChain; onRetry: () => void }) {
  switch (chain.status) {
    case "known":
      return null;
    case "unfinished":
      return <Reason>The chain that sets the total is marked when the run ends.</Reason>;
    case "unmatched":
      return <Reason>No chain is marked: {chain.reason}.</Reason>;
    case "unreadable":
      return (
        <Reason>
          No chain is marked: {chain.path} could not be read. <GithubFailureText failure={chain.failure} />{" "}
          <Button size="sm" variant="ghost" onClick={onRetry}>Try again</Button>
        </Reason>
      );
    default: {
      const unreachable: never = chain;
      return unreachable;
    }
  }
}

function Names({ names, what }: { names: readonly string[]; what: string }) {
  if (names.length === 0) return null;
  return (
    <details className="ci-note">
      <summary>{names.length} {what}</summary>
      {names.join(", ")}
    </details>
  );
}

function Attempts({ name, attempts: { shown, latest }, onChoose }: {
  name: string;
  attempts: NonNullable<TimelineGroup["attempts"]>;
  onChoose: (attempt: number | undefined) => void;
}) {
  if (latest < 2) return null;
  const options = Array.from({ length: latest }, (_, index) => latest - index).map((attempt) => ({
    value: String(attempt),
    label: attempt === latest ? `Attempt ${String(attempt)}, latest` : `Attempt ${String(attempt)}`,
  }));
  return (
    <Select
      size="chip" aria-label={`Attempt of ${name}`} options={options} value={String(shown)}
      onChange={({ target }) => { onChoose(Number(target.value) === latest ? undefined : Number(target.value)); }}
    />
  );
}

interface RunActions {
  choose: (run: string, attempt: number | undefined) => void;
  again: (run: string) => void;
}

function Group({ group, axis, tabStop, onShow, choose, again }: RunActions & {
  group: TimelineGroup;
  axis: Span | null;
  tabStop: string | undefined;
  onShow: (bar: string) => void;
}) {
  const { id, name, bars, total, going, chain, attempts, failure } = group;
  const retry = () => { again(id); };
  return (
    <section className="ci-group" aria-label={name}>
      <div className="ci-heading">
        <h3>{name}</h3>
        {total && <span className="ci-total">{lengthOfSpan(total)}{going && " so far"}</span>}
        {attempts && <Attempts name={name} attempts={attempts} onChoose={(attempt) => { choose(id, attempt); }} />}
      </div>
      {failure && (
        <Reason>
          {chain ? "That attempt could not be read" : "Only the checks’ own times are shown, without waiting or a chain"}: <GithubFailureText failure={failure} />{" "}
          <Button size="sm" variant="ghost" onClick={retry}>Try again</Button>
        </Reason>
      )}
      {chain && <NoChain chain={chain} onRetry={retry} />}
      {axis && bars.length > 0 && (
        <ol className="ci-rows">
          {bars.map((bar) => (
            <Row key={bar.id} bar={bar} axis={axis} tabbable={bar.id === tabStop} onShow={() => { onShow(bar.id); }} />
          ))}
        </ol>
      )}
      <Names names={group.untimed} what="without times" />
      <Names names={group.kept} what="not run again in this attempt" />
      <Names names={group.skipped} what="skipped" />
    </section>
  );
}

/** What the bar under the pointer or the focus says. It keeps its place. */
function Detail({ bar }: { bar: Bar | undefined }) {
  return (
    <div className="ci-detail" data-testid="ci-detail">
      {bar ? (
        <>
          <p><strong>{bar.name}</strong> {statusOf(bar)}{bar.onChain && " · on the chain that set the total"}</p>
          {sentencesOf(bar).map((sentence) => <p key={sentence}>{sentence}</p>)}
        </>
      ) : (
        <p>Point at a job, or go through them with ↑ and ↓, for its times and what it needed. Click or Enter opens it on GitHub.</p>
      )}
    </div>
  );
}

function Axis({ axis, origin }: { axis: Span; origin: number }) {
  return (
    <div className="ci-axis" aria-hidden="true">
      <div>
        {ticksOf(axis, origin).map(({ at, label }) => (
          <span key={at} className="ci-tick" style={{ left: `${String(placeOf(at, axis))}%` }}>{label}</span>
        ))}
      </div>
    </div>
  );
}

function Summary({ timeline: { total, going, groups } }: { timeline: Timeline }) {
  return (
    <div className="ci-summary">
      <p>
        {total ? (
          <>
            <strong>{lengthOfSpan(total)}</strong> from first start to {going ? "now" : "last end"}, {calendarDay(total.start)}, {clock(total.start)} to {clock(total.end)}
          </>
        ) : "No job has started."}
      </p>
      <p className="ci-legend" aria-hidden="true">
        <span><i className="ci-wait" /> waiting for a runner</span>
        <span><i className="ci-bar is-passed" /> running</span>
        {groups.some(({ chain }) => chain?.status === "known") && (
          <span data-chain><i className="ci-bar is-passed" /> <b>set the total</b></span>
        )}
      </p>
    </div>
  );
}

function Loading({ runs }: { runs: readonly RunRead[] }) {
  const loading = runs.filter(({ state }) => state === "loading").length;
  if (loading === 0) return null;
  return <p role="status" className="ci-note">Reading {plural(loading, "workflow run")}…</p>;
}

/** Where a pull request's CI time went: a bar per job on one time axis. */
export function CiTimeline({ pr, checks, truncated }: { pr: LinkedPr; checks: readonly GithubPrCheck[]; truncated: boolean }) {
  const { runs, choose, again } = useCiRuns(pr, checks);
  const [shown, setShown] = useState<string>();
  const [going, setGoing] = useState(true);
  const now = useNow(going ? 1000 : null);
  const timeline = timelineOf(checks, runs, now);
  if (timeline.going !== going) setGoing(timeline.going);

  const { groups, total, axis } = timeline;
  const bars = groups.flatMap((group) => group.bars);
  const detailed = bars.find(({ id }) => id === shown);
  const first = bars.find(Boolean);

  return (
    <div className="ci-timeline" role="group" aria-label={`CI timeline of PR #${String(pr.number)}`} onKeyDown={moveOverBars}>
      <Loading runs={runs} />
      {groups.length > 0 && <Summary timeline={timeline} />}
      {axis && <Axis axis={axis} origin={total?.start ?? axis.start} />}
      {groups.map((group) => (
        <Group
          key={group.id} group={group} axis={axis} tabStop={(detailed ?? first)?.id}
          onShow={setShown} choose={choose} again={again}
        />
      ))}
      {truncated && <p className="ci-note">Made from the first 100 checks; open the PR on GitHub for the rest.</p>}
      {bars.length > 0 && <Detail bar={detailed} />}
    </div>
  );
}
