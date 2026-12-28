import { useState, type ReactNode } from "react";
import type { ChangeSize, Outline, OutlineCommit, ReviewIntent } from "../../bindings";
import { MarkdownContent } from "../../components/shared/MarkdownContent";
import { shortSha } from "../../utils/gitRef";
import { plural } from "../reviews/reviewRows";

/** A longer text is folded, so that what to check stays in reach. */
const LONG_LINES = 16;
const LONG_CHARACTERS = 1200;
const COMMITS_SHOWN = 10;

const isLong = (text: string) => text.length > LONG_CHARACTERS || text.split("\n").length > LONG_LINES;

function Folded({ long, all, children }: { long: boolean; all: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  if (!long) return children;

  return (
    <>
      <div className={open ? undefined : "review-folded"}>{children}</div>
      <button type="button" className="review-check-open" aria-expanded={open} onClick={() => { setOpen(!open); }}>
        {open ? "Show less" : all}
      </button>
    </>
  );
}

const from = (intent: ReviewIntent) => {
  switch (intent.kind) {
    case "pull_request":
      return `From pull request #${String(intent.number)}`;
    case "ticket":
      return intent.key ? `From ticket ${intent.key}` : "From its ticket";
    case "commits":
      return "From the commit messages";
  }
};

function Messages({ commits }: { commits: readonly OutlineCommit[] }) {
  return (
    <ul role="list">
      {commits.map(({ id, subject, body }) => (
        <li key={id} className="review-message">
          <h3>{subject}</h3>
          {body && <MarkdownContent text={body} />}
        </li>
      ))}
    </ul>
  );
}

function Said({ title, text }: { title: string; text: string }) {
  return (
    <>
      <h2>{title}</h2>
      {text && <Folded long={isLong(text)} all="Show all"><MarkdownContent text={text} /></Folded>}
    </>
  );
}

function What({ intent, commits }: { intent: ReviewIntent; commits: readonly OutlineCommit[] }) {
  switch (intent.kind) {
    case "pull_request":
      return <Said title={intent.title} text={intent.description} />;
    case "ticket":
      return <Said title={intent.title} text={intent.goal} />;
    case "commits": {
      const length = commits.map(({ subject, body }) => `${subject}\n${body}`).join("\n");
      return <Folded long={isLong(length)} all="Show all"><Messages commits={commits} /></Folded>;
    }
  }
}

/** The summary until a story is written: what the author said, whose words they are, and the way to a story. */
export function KnownSummary({ intent, commits, action }: {
  intent: ReviewIntent | undefined;
  commits: readonly OutlineCommit[];
  /** How a story is asked for, or why it cannot be. */
  action: ReactNode;
}) {
  const isKnown = intent && (intent.kind !== "commits" || commits.length > 0);
  if (intent && !isKnown && !action) return null;

  return (
    <section className="review-summary" aria-label="Summary">
      <div className="review-source">
        {!intent && <p role="status" className="review-meta">Looking for what the branch is for…</p>}
        {isKnown && <p className="review-meta">{from(intent)}</p>}
        {action}
      </div>
      {isKnown && <What intent={intent} commits={commits} />}
    </section>
  );
}

function Lines({ size: { additions, deletions } }: { size: ChangeSize }) {
  return <span>{additions + deletions > 0 && `+${String(additions)} −${String(deletions)}`}</span>;
}

/** How much there is to read, and where. */
export function ChangeSizes({ outline: { size, areas } }: { outline: Outline }) {
  if (size.files === 0) return null;

  return (
    <section className="review-size" aria-label="Size" data-held="first">
      <header>
        <h2>Size</h2>
        <span className="review-number">
          {plural(size.files, "file")} · {plural(size.chunks, "chunk")} <Lines size={size} />
        </span>
      </header>
      <ul role="list" aria-label="By area">
        {areas.map((area) => (
          <li key={area.path} className="review-area">
            <span title={area.path}>{area.path || "Top level"}</span>
            <span>{plural(area.size.files, "file")}</span>
            <span>{plural(area.size.chunks, "chunk")}</span>
            <Lines size={area.size} />
          </li>
        ))}
      </ul>
    </section>
  );
}

export function Commits({ outline: { commits, commits_left_out: leftOut } }: { outline: Outline }) {
  const [all, setAll] = useState(false);
  if (commits.length === 0) return null;
  const total = commits.length + leftOut;
  const shown = all ? commits : commits.slice(-COMMITS_SHOWN);

  return (
    <section className="review-commit-list" aria-label="Commits" data-held="first">
      <header>
        <h2>Commits</h2>
        <span className="review-number">{total}</span>
      </header>
      <ol role="list">
        {shown.map(({ id, subject }) => (
          <li key={id}>
            <span className="review-number">{shortSha(id)}</span>
            <span>{subject}</span>
          </li>
        ))}
      </ol>
      {commits.length > COMMITS_SHOWN && (
        <button type="button" className="review-check-open" aria-expanded={all} onClick={() => { setAll(!all); }}>
          {all ? `Show the last ${String(COMMITS_SHOWN)}` : `Show ${leftOut > 0 ? `the last ${String(commits.length)}` : `all ${String(total)}`}`}
        </button>
      )}
    </section>
  );
}
