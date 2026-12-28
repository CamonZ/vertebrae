import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { NavigationType, useLocation, useNavigate, useNavigationType } from "react-router-dom";
import type { ReviewBranch, ReviewBranches } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { SearchInput } from "../../components/molecules/SearchInput";
import { useBranchPrs } from "../../hooks/useBranchRemotes";
import { useMinuteClock } from "../../hooks/useMinuteClock";
import { useBranchBeingOpened, useFetchBranches, useOpenReview, useReviewBranches, useReviews } from "../../hooks/useReviews";
import { paneEntry } from "../../panes/paneAttributes";
import { moveRow, rowMoveOf } from "../../panes/rows";
import { REVIEWS_PATH, reviewPath } from "../../reviewRoutes";
import { isSelectedProject, projectScopeKey, useSelectedProjectScope } from "../../stores/projectSelection";
import { formatAgo } from "../../utils/formatRelative";
import { BranchRow } from "./BranchRow";
import { Notice } from "./Notice";
import { PrsMissing } from "./RemoteCell";

const sameBranch = (a: ReviewBranch | undefined, b: ReviewBranch) => a?.name === b.name && a.remote === b.remote;

/** Go to a branch's review, making it first when there is none. */
function useChooseBranch() {
  const navigate = useNavigate();
  const scope = useSelectedProjectScope();
  const { data: reviews } = useReviews();
  const opening = useOpenReview();
  const busy = useBranchBeingOpened();
  const reviewOf = (branch: ReviewBranch) => reviews?.find(({ review }) => review.branch === branch.name)?.review.id;

  const choose = (branch: ReviewBranch) => {
    const existing = reviewOf(branch);
    if (existing) {
      void navigate(reviewPath(existing));
      return;
    }
    // Runs only while this page is still open.
    opening.mutate(branch, {
      onSuccess: ({ review }) => {
        if (scope && isSelectedProject(scope)) void navigate(reviewPath(review.id));
      },
    });
  };

  return { reviewOf, choose, busy, failed: opening.error ? { message: opening.error.message, branch: opening.variables } : null };
}

type Choosing = ReturnType<typeof useChooseBranch>;
type Prs = ReturnType<typeof useBranchPrs>;

function BranchRows({ branches, showRemote = false, choosing, prs }: { branches: readonly ReviewBranch[]; showRemote?: boolean; choosing: Choosing; prs: Prs }) {
  const { reviewOf, choose, busy } = choosing;
  const now = new Date(useMinuteClock());

  return (
    <ul role="list">
      {branches.map((branch) => (
        <BranchRow
          key={`${branch.remote ?? ""}:${branch.name}`}
          branch={branch}
          pr={prs.prOf(branch)}
          state={sameBranch(busy, branch) ? "opening" : reviewOf(branch) ? "open" : "create"}
          blocked={busy !== undefined}
          showRemote={showRemote}
          now={now}
          onChoose={() => { choose(branch); }}
        />
      ))}
    </ul>
  );
}

function FetchStatus({ fetchedAt, isFetching }: { fetchedAt: string | null; isFetching: boolean }) {
  const now = new Date(useMinuteClock());
  const age = formatAgo(fetchedAt, now);
  const label = age ? `Fetched ${age}` : "Last fetch not known";

  return <span role="status" className="reviews-meta">{isFetching ? "Fetching…" : label}</span>;
}

function RemoteBranches({ data, shown, isSearching, choosing, prs }: { data: ReviewBranches; shown: readonly ReviewBranch[]; isSearching: boolean; choosing: Choosing; prs: Prs }) {
  const fetching = useFetchBranches();
  const { remotes } = data;
  const none = isSearching ? "No remote branch matches. Fetch if it was just pushed." : "Every remote branch known here is already local. Fetch to look for new ones.";

  if (remotes.length === 0) {
    return <p className="reviews-quiet">This repository has no remote, so only local branches are listed.</p>;
  }
  return (
    <section aria-label="Remote branches">
      <header className="reviews-remote">
        <h2 className="reviews-group">Remote <span className="reviews-remote-name">{remotes.join(", ")}</span></h2>
        <FetchStatus fetchedAt={data.fetched_at} isFetching={fetching.isPending} />
        <Button size="sm" variant="ghost" aria-disabled={fetching.isPending || undefined} onClick={() => { if (!fetching.isPending) fetching.mutate(); }}>Fetch</Button>
      </header>
      {fetching.error && (
        <Notice
          message={`${fetching.error.message}. Check your connection and access, then try again. The branches below may be out of date.`}
          onRetry={() => { fetching.mutate(); }}
        />
      )}
      {shown.length > 0 ? <BranchRows branches={shown} showRemote={remotes.length > 1} choosing={choosing} prs={prs} /> : <p className="reviews-quiet">{none}</p>}
    </section>
  );
}

function Branches({ data, search, choosing }: { data: ReviewBranches; search: string; choosing: Choosing }) {
  const wanted = search.trim().toLowerCase();
  const matching = (branches: readonly ReviewBranch[]) => branches.filter(({ name }) => name.toLowerCase().includes(wanted));
  const local = matching(data.local);
  const remote = matching(data.remote);
  // Every branch at once: searching asks GitHub nothing.
  const prs = useBranchPrs(useMemo(() => [...data.local, ...data.remote].map(({ name, remote }) => ({ name, remote, pr: null })), [data]));

  return (
    <>
      <PrsMissing
        lookup={prs}
        action={<Button size="sm" variant="ghost" aria-disabled={prs.isFetching || undefined} onClick={() => { if (!prs.isFetching) void prs.refetch(); }}>Try again</Button>}
      />
      <section aria-label="Local branches">
        <h2 className="reviews-group">Local</h2>
        {local.length > 0 ? <BranchRows branches={local} choosing={choosing} prs={prs} /> : <p className="reviews-quiet">{wanted ? "No local branch matches." : "No local branches yet. Make a commit, or choose a remote branch."}</p>}
      </section>
      <RemoteBranches data={data} shown={remote} isSearching={wanted !== ""} choosing={choosing} prs={prs} />
    </>
  );
}

const BRANCH_TARGETS = "[data-row-target]";

/** Lets ↑ and ↓ cross between the search and the branches. The page's pane moves between the branches themselves. */
function useSearchAndBranchKeys() {
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  const onArrow = (event: KeyboardEvent) => {
    const move = rowMoveOf(event);
    if (!list.current || event.defaultPrevented || event.nativeEvent.isComposing) return;

    if (move === "next" && event.target === search.current) {
      event.preventDefault();
      moveRow(list.current, BRANCH_TARGETS, null, "next");
    } else if (move === "previous" && event.target === list.current.querySelector(BRANCH_TARGETS)) {
      event.preventDefault();
      search.current?.focus();
    }
  };

  return { search, list, onArrow };
}

function BranchPicker() {
  const navigate = useNavigate();
  const [search, setSearch] = useState("");
  const { data, error, refetch } = useReviewBranches();
  const choosing = useChooseBranch();
  const { failed, choose } = choosing;
  const goBack = () => void navigate(REVIEWS_PATH);
  // Coming back, focus belongs to the row that was opened, not to the search.
  const isReturning = useNavigationType() === NavigationType.Pop;
  const { key: visit } = useLocation();
  const { search: searchInput, list, onArrow } = useSearchAndBranchKeys();

  // Also when a chat beside the page, or a branch on it, has focus.
  useEffect(() => {
    if (!isReturning) searchInput.current?.focus();
  }, [visit, isReturning, searchInput]);

  const onKeyDown = (event: KeyboardEvent) => {
    onArrow(event);
    if (event.key === "Escape" && !event.defaultPrevented) goBack();
  };

  return (
    <div className="list-col" onKeyDown={onKeyDown}>
      <header className="list-head reviews-head">
        <Button size="sm" variant="ghost" onClick={goBack}>← Reviews</Button>
        <h1>New review</h1>
        <SearchInput ref={searchInput} className="reviews-search" aria-label="Find a branch" placeholder="Find a branch, local or remote" autoCorrect="off" autoCapitalize="none" spellCheck={false} value={search} onChange={setSearch} {...(isReturning ? {} : paneEntry)} />
      </header>
      {failed && (
        <Notice message={`${failed.message}. Fix that and try again, or choose another branch.`} onRetry={() => { choose(failed.branch); }} />
      )}
      {error && <Notice message={`The branches could not be read: ${error.message}`} onRetry={() => void refetch()} />}
      {data && (
        <div className="reviews-row reviews-choice reviews-columns" aria-hidden="true">
          <span>Branch</span><span>Pull request</span><span>Changes</span><span className="reviews-end">Last commit</span><span />
        </div>
      )}
      <div ref={list} className="list">
        {!data && !error && <p role="status" className="reviews-quiet">Reading the branches…</p>}
        {data && <Branches data={data} search={search} choosing={choosing} />}
      </div>
    </div>
  );
}

/** Pick any branch, here or on a remote, to open or create its review. */
export function NewReviewPage() {
  const scope = useSelectedProjectScope();

  return (
    <div className="tasks-v2 reviews-page flex min-h-0 flex-1">
      <BranchPicker key={projectScopeKey(scope)} />
    </div>
  );
}
