import { useRef } from "react";
import type { BranchPr, ReviewBranch } from "../../bindings";
import { useNearViewport } from "../../hooks/useNearViewport";
import { useBranchSize } from "../../hooks/useReviews";
import { formatRelative } from "../../utils/formatRelative";
import { PrMark } from "./RemoteCell";
import { sizeLabel } from "./reviewRows";
import { RowButton, TargetRow } from "./RowTarget";

export type RowState = "open" | "create" | "opening";

interface BranchRowProps {
  branch: ReviewBranch;
  pr: BranchPr | undefined;
  state: RowState;
  /** Another branch is being checked out. */
  blocked: boolean;
  showRemote: boolean;
  now: Date;
  onChoose: () => void;
}

function Size({ branch, near }: { branch: ReviewBranch; near: boolean }) {
  const { data, error } = useBranchSize(branch, near);
  const label = data ? sizeLabel(data) : error ? "Size unknown" : "Measuring…";

  return <span title={error?.message ?? label}>{label}</span>;
}

export function BranchRow({ branch, pr, state, blocked, showRemote, now, onChoose }: BranchRowProps) {
  const row = useRef<HTMLLIElement>(null);
  const near = useNearViewport(row);
  const isBusy = blocked || state === "opening";
  const name = showRemote ? `${branch.name} ${branch.remote ?? ""}` : branch.name;

  return (
    <TargetRow ref={row} id={`${branch.remote ?? ""}:${branch.name}`} className="reviews-choice" target={<RowButton name={name} disabled={isBusy} onPress={onChoose} />}>
      <span className="reviews-row-title reviews-branch-name" title={branch.name} aria-hidden="true">
        {branch.name}
        {showRemote && <span className="reviews-remote-name"> {branch.remote}</span>}
      </span>
      <span>{pr?.status === "found" && <PrMark pr={pr.pr} />}</span>
      <Size branch={branch} near={near} />
      <span className="reviews-data reviews-end">{formatRelative(branch.committed_at, now)}</span>
      {state === "opening" ? (
        <span role="status">Checking out the branch…</span>
      ) : (
        <span>{state === "open" ? "Open review" : "Create review"}</span>
      )}
    </TargetRow>
  );
}
