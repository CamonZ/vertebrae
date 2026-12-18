import { useEffect, useMemo, useRef, type Ref } from "react";
import type { WorktreeChange } from "../../../bindings";
import { STATUS_LETTER } from "./status";
import { stepRange, type WalkStep } from "./hunkWalk/walkSteps";
import type { HunkWalk } from "./hunkWalk/useHunkWalk";

/** The hunk walk's queue in source order: each file's steps under it. */
export type WalkQueue = Pick<
  HunkWalk,
  "source" | "step" | "reviewed" | "goToStep"
>;

/**
 * The sidebar's changed files. One row is in the tab order (the selected
 * file); ↑/↓ between rows is handled by Changes' key handler. During a
 * hunk walk in source order each file lists its steps, marking the
 * current and reviewed.
 */
export function ChangedFilesList({
  listRef,
  files,
  selectedPath,
  activePath,
  onJump,
  walk = null,
}: {
  listRef: Ref<HTMLElement>;
  files: readonly WorktreeChange[];
  selectedPath: string | null;
  activePath: string | null;
  onJump(path: string): void;
  walk?: WalkQueue | null;
}) {
  const byPath = useMemo(() => {
    const steps = new Map<string, WalkStep[]>();
    for (const step of walk?.source ?? [])
      steps.set(step.path, [...(steps.get(step.path) ?? []), step]);
    return steps;
  }, [walk?.source]);
  const list = useRef<HTMLDivElement>(null);
  const current = walk?.step?.id ?? null;
  useEffect(() => {
    if (current === null) return;
    list.current
      ?.querySelector('[aria-current="step"]')
      ?.scrollIntoView?.({ block: "nearest" });
  }, [current]);
  return (
    <nav
      ref={listRef}
      tabIndex={-1}
      aria-label="Changed files"
      aria-keyshortcuts="ArrowUp ArrowDown"
      className="changes-files-list"
    >
      <div ref={list}>
        <ul>
          {files.map((item) => {
            const slash = item.path.lastIndexOf("/");
            const name = item.path.slice(slash + 1);
            const directory = item.path.slice(0, slash);
            const label = item.old_path
              ? `${item.old_path} → ${item.path}`
              : item.path;
            // The current name stays first so it never truncates. The muted
            // line leads with the source: just its name for a rename in place,
            // its full path for a move.
            const oldSlash = item.old_path?.lastIndexOf("/") ?? -1;
            const sameDirectory =
              item.old_path != null &&
              item.old_path.slice(0, Math.max(oldSlash, 0)) ===
                item.path.slice(0, Math.max(slash, 0));
            const source = item.old_path
              ? sameDirectory
                ? item.old_path.slice(oldSlash + 1)
                : item.old_path
              : null;
            const muted = [
              source ? `from ${source}` : null,
              slash >= 0 ? directory : null,
            ]
              .filter(Boolean)
              .join(" · ");
            return (
              <li
                key={item.path}
                data-changes-path={item.path}
                className="changes-file-item"
              >
                <button
                  type="button"
                  className="changes-file-row"
                  aria-label={`Jump to ${item.path}`}
                  tabIndex={item.path === selectedPath ? 0 : -1}
                  aria-current={
                    activePath === item.path ? "location" : undefined
                  }
                  title={label}
                  onClick={() => { onJump(item.path); }}
                >
                  <span
                    className={`changes-file-status is-${item.status}`}
                    title={item.status}
                  >
                    {STATUS_LETTER[item.status]}
                  </span>
                  {/* One line: the name, then its source and directory
                    muted; the title has the full label. */}
                  <span className="changes-file-path">
                    <span className="changes-file-name">{name}</span>
                    {muted && (
                      <span className="changes-file-directory">{muted}</span>
                    )}
                  </span>
                  {item.totals.binary_files === 0 && (
                    <span className="changes-file-stats">
                      <span className="changes-file-added">
                        +{item.totals.additions}
                      </span>
                      <span className="changes-file-deleted">
                        −{item.totals.deletions}
                      </span>
                    </span>
                  )}
                </button>
                {byPath.has(item.path) && walk && (
                  <ol
                    aria-label={`Hunks in ${name}`}
                    className="hunk-walk-queue"
                  >
                    {byPath.get(item.path)!.map((step) => {
                      const reviewed = walk.reviewed.has(step.id);
                      return (
                        <li key={step.id}>
                          <button
                            type="button"
                            className="changes-file-row"
                            tabIndex={-1}
                            aria-current={
                              step.id === current ? "step" : undefined
                            }
                            onClick={() => { walk.goToStep(step); }}
                          >
                            <span className="hunk-walk-queue-mark">
                              {reviewed && (
                                <>
                                  <span aria-hidden>✓</span>
                                  <span className="sr-only">Reviewed</span>
                                </>
                              )}
                            </span>
                            {stepRange(step) ?? "Whole file"}
                          </button>
                        </li>
                      );
                    })}
                  </ol>
                )}
              </li>
            );
          })}
        </ul>
      </div>
    </nav>
  );
}
