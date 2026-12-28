import { useContext, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { useMutation } from "@tanstack/react-query";
import type { FindingKind, FindingSeverity, FindingStatus, PlacedFinding } from "../../bindings";
import { Badge } from "../../components/atoms/Badge";
import { Button } from "../../components/atoms/Button";
import { Input } from "../../components/atoms/Input";
import { MarkdownContent } from "../../components/shared/MarkdownContent";
import { useKeepFocus } from "../../hooks/useKeepFocus";
import { isOpen, lineOf } from "./findings";
import { FixFindingContext } from "./ReviewDiscussions";
import { useFindingStatus } from "./useFindingStatus";
import "../../components/ChatWindow/workspace/githubReview/githubReview.css";
import "./findings.css";

const SEVERITY = { high: "High", medium: "Medium", low: "Low" } satisfies Record<FindingSeverity, string>;
const KIND = { behaviour: "Behaviour", missing_test: "Missing test", design: "Design", other: "Other" } satisfies Record<FindingKind, string>;
const STATUS = { open: "Open", fixed: "Fixed", dismissed: "Dismissed", withdrawn: "Withdrawn" } satisfies Record<FindingStatus["kind"], string>;

/** What became of a finding, in a sentence; null while it is open. */
function outcomeOf(status: FindingStatus): string | null {
  switch (status.kind) {
    case "open":
      return null;
    case "fixed":
      return `Fixed by ${status.by}. Nothing has checked it yet.`;
    case "dismissed":
      return `Dismissed by ${status.by}: ${status.reason}`;
    case "withdrawn":
      return "Its source no longer reports it.";
  }
}

/** Only an open High finding is coloured. */
function Badges({ placed }: { placed: PlacedFinding }) {
  const { reported: { severity }, status } = placed.finding;
  const open = isOpen(placed);

  return (
    <span className="review-finding-badges">
      <Badge intent={open && severity === "high" ? "warning" : "neutral"}>{SEVERITY[severity]}</Badge>
      {!open && <Badge>{STATUS[status.kind]}</Badge>}
    </span>
  );
}

const originOf = ({ finding: { reported, source } }: PlacedFinding) => `${KIND[reported.kind]}, from ${source}`;

function Facts({ placed: { finding: { reported, status }, placement } }: { placed: PlacedFinding }) {
  const outcome = outcomeOf(status);

  return (
    <>
      <MarkdownContent text={reported.problem} />
      {reported.suggested_fix && <><strong>Suggested fix</strong><MarkdownContent text={reported.suggested_fix} /></>}
      {reported.evidence && <><strong>Evidence</strong><MarkdownContent text={reported.evidence} /></>}
      {status.kind === "open" && placement.kind === "changed" && <p className="review-meta">The code here changed since it was reported.</p>}
      {outcome && <p className="review-meta">{outcome}</p>}
      {status.kind === "fixed" && status.note && <MarkdownContent text={status.note} />}
    </>
  );
}

function DismissForm({ isSaving, onDismiss, onCancel }: { isSaving: boolean; onDismiss: (reason: string) => void; onCancel: () => void }) {
  const [draft, setDraft] = useState("");
  const reason = draft.trim();
  const input = useRef<HTMLInputElement>(null);
  // The diff may draw itself again under the reader's typing.
  useKeepFocus(input);
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    onCancel();
  };

  return (
    <form
      className="review-finding-actions"
      aria-label="Dismiss the finding"
      data-owns-escape=""
      onKeyDown={onKeyDown}
      onSubmit={(event) => {
        event.preventDefault();
        if (reason && !isSaving) onDismiss(reason);
      }}
    >
      <Input
        ref={input}
        aria-label="Why it does not apply"
        placeholder="Why it does not apply"
        autoFocus
        value={draft}
        readOnly={isSaving}
        onChange={(event) => { setDraft(event.target.value); }}
      />
      <Button size="sm" variant="secondary" type="submit" disabled={!reason || isSaving}>Dismiss</Button>
      <Button size="sm" variant="ghost" type="button" disabled={isSaving} onClick={onCancel}>Cancel</Button>
    </form>
  );
}

/** Has an agent fix a finding, in a discussion on its code. */
function FixButton({ findingId, onStarted }: { findingId: string; onStarted: (() => void) | undefined }) {
  const start = useContext(FixFindingContext);
  const fix = useMutation({
    networkMode: "always",
    mutationFn: async () => {
      const refused = await start?.(findingId);
      if (refused) throw new Error(refused);
    },
    onSuccess: () => { onStarted?.(); },
  });
  if (!start) return null;

  return (
    <>
      <Button size="sm" variant="secondary" title="Lets the agent change the code" disabled={fix.isPending} onClick={() => { fix.mutate(); }}>Fix</Button>
      {fix.error && <p role="alert" className="review-finding-refused">{fix.error.message}</p>}
    </>
  );
}

/** What a person can do with a finding: have it fixed, dismiss it, saying why, or reopen it. */
function Actions({ reviewId, placed, canFix, onFix }: { reviewId: string; placed: PlacedFinding; canFix: boolean; onFix?: (() => void) | undefined }) {
  const [form, setForm] = useState<"unopened" | "open" | "cancelled">("unopened");
  const change = useFindingStatus(reviewId, placed.finding.id);
  const isDismissing = isOpen(placed) && form === "open";

  return (
    <>
      {change.error && (
        <p role="alert" className="review-finding-error">
          {isOpen(placed) ? "It was not dismissed" : "It was not reopened"}: {change.error.message}
        </p>
      )}
      {isDismissing ? (
        <DismissForm
          isSaving={change.isPending}
          onDismiss={(reason) => { change.mutate({ kind: "dismiss", reason }); }}
          onCancel={() => {
            change.reset();
            setForm("cancelled");
          }}
        />
      ) : (
        <div className="review-finding-actions">
          {isOpen(placed) && canFix && <FixButton findingId={placed.finding.id} onStarted={onFix} />}
          {isOpen(placed) ? (
            <Button key="dismiss" size="sm" variant="secondary" autoFocus={form === "cancelled"} onClick={() => { setForm("open"); }}>Dismiss</Button>
          ) : (
            <Button key="reopen" size="sm" variant="secondary" disabled={change.isPending} onClick={() => { change.mutate({ kind: "reopen" }); }}>Reopen</Button>
          )}
        </div>
      )}
    </>
  );
}

interface FindingProps {
  reviewId: string;
  placed: PlacedFinding;
  /** It left where it was shown, and the focus it held is nowhere. */
  onFocusLost: () => void;
}

/** A finding leaves its place as it is closed or reopened: what had the focus in it is gone. */
function useFocusLeaving(onFocusLost: () => void) {
  const article = useRef<HTMLElement>(null);
  const lost = useRef(onFocusLost);
  lost.current = onFocusLost;

  // Layout cleanup still sees the focus that removing the element drops.
  useLayoutEffect(() => {
    const element = article.current;
    return () => {
      if (!element?.contains(document.activeElement)) return;
      requestAnimationFrame(() => {
        const { activeElement } = document;
        if (!activeElement || activeElement === document.body) lost.current();
      });
    };
  }, []);

  return article;
}

/** A finding on its line in the diff. */
export function FindingCard({ reviewId, placed, onFocusLost }: FindingProps) {
  const article = useFocusLeaving(onFocusLost);
  const { title } = placed.finding.reported;

  return (
    <article ref={article} className="gh-thread review-finding-card" aria-label={`Finding: ${title}`}>
      <header className="gh-thread-head"><Badges placed={placed} /><span className="gh-mute">{originOf(placed)}</span></header>
      <div className="review-finding-body">
        <h4>{title}</h4>
        <Facts placed={placed} />
      </div>
      <Actions reviewId={reviewId} placed={placed} canFix />
    </article>
  );
}

/** Where a finding is; a way there with `onOpen`. */
function Where({ placed, onOpen }: { placed: PlacedFinding; onOpen: (() => void) | null }) {
  const at = lineOf(placed);
  if (!at) return <span className="review-meta">{placed.placement.kind === "gone" ? "Its code is gone" : "About the whole change"}</span>;

  const label = `${at.path.split("/").at(-1) ?? at.path} L${String(at.line)}`;
  return onOpen
    ? <button type="button" className="review-check-open" title={at.path} onClick={onOpen}>{label}</button>
    : <span className="review-meta" title={`${at.path}, outside the diff`}>{label}</span>;
}

/** A finding as one line of a list, which opens to the rest of it. */
export function FindingRow({ reviewId, placed, onFocusLost, onOpen }: FindingProps & { onOpen: (() => void) | null }) {
  const article = useFocusLeaving(onFocusLost);
  const [unfolded, setUnfolded] = useState(false);
  const { title } = placed.finding.reported;

  return (
    <li>
      <article ref={article} aria-label={`Finding: ${title}`}>
        <div className="review-check">
          <button type="button" className="review-finding-fold" aria-expanded={unfolded} onClick={() => { setUnfolded(!unfolded); }}>
            <Badges placed={placed} />
            <span className="review-check-what">{title}</span>
          </button>
          <Where placed={placed} onOpen={onOpen} />
        </div>
        {unfolded && (
          <div className="review-finding-more">
            <div className="review-finding-body">
              <Facts placed={placed} />
              <p className="review-meta">{originOf(placed)}</p>
            </div>
            <Actions reviewId={reviewId} placed={placed} canFix={onOpen !== null} onFix={onOpen ?? undefined} />
          </div>
        )}
      </article>
    </li>
  );
}
