import {
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { ReviewDiffAnnotation } from "../../../../hooks/useDiffComments";
import type { ReviewAnnotation } from "../../../thread/toolChange/DiffCommentThread";
import { ComparisonScores } from "../comparisonScores";
import { ScopeSignalRow, ScopedSignalChips } from "../signals/ScopeSignals";
import { syncGutterDots } from "./scoreDot";
import { FileDotRead, LineDotRead, ScoreDot } from "./ScoreDotReads";
import {
  FILE_READ_LABEL,
  lineDotLabel,
  scoreMarks,
  type DotSide,
  type ScoreMarksInput,
} from "./scoreMarks";

const READ_ONLY: ReviewAnnotation = {
  commentIds: [],
  draft: false,
  labelOnly: true,
};

const FILE_KEY = "file";

interface LinePlace {
  side: string;
  lineNumber: number;
}

interface GutterDiff {
  getLineIndex(line: number, side: DotSide): readonly number[] | undefined;
}

export interface ScoreDots {
  any: boolean;
  annotate(
    path: string,
    review: ReviewDiffAnnotation[]
  ): ReviewDiffAnnotation[];
  paint(
    root: ShadowRoot,
    diff: GutterDiff,
    path: string,
    rendered: boolean
  ): void;
  readsAt(path: string, at: LinePlace): ReactNode;
  fileDot(path: string): ReactNode;
  headerRow(path: string): ReactNode;
}

type Input = Omit<ScoreMarksInput, "scores">;

export function useScoreDots({
  files,
  sources,
  shown,
  context,
  viewFor,
}: Input): ScoreDots {
  const scores = useContext(ComparisonScores);
  const marks = useMemo(
    () => scoreMarks({ scores, files, sources, shown, context, viewFor }),
    [scores, files, sources, shown, context, viewFor]
  );
  const [open, setOpen] = useState<ReadonlyMap<string, string>>(new Map());
  const returnFocus = useRef<{ path: string; key: string } | null>(null);
  const fileDots = useRef(new Map<string, HTMLButtonElement>());

  const keepFocus = useCallback((path: string, key: string) => {
    if (key === FILE_KEY) fileDots.current.get(path)?.focus();
    else returnFocus.current = { path, key };
  }, []);

  const toggle = useCallback(
    (path: string, key: string) => {
      keepFocus(path, key);
      setOpen((current) => {
        const next = new Map(current);
        if (current.get(path) === key) next.delete(path);
        else next.set(path, key);
        return next;
      });
    },
    [keepFocus]
  );

  const close = useCallback(
    (path: string, key: string) => {
      keepFocus(path, key);
      setOpen((current) => {
        if (current.get(path) !== key) return current;
        const next = new Map(current);
        next.delete(path);
        return next;
      });
    },
    [keepFocus]
  );

  return useMemo((): ScoreDots => {
    const openKey = (path: string) => {
      const key = open.get(path);
      const own = marks.get(path);
      const exists =
        key === FILE_KEY
          ? !!own?.file
          : own?.dots.some((dot) => dot.key === key);
      return exists ? key : undefined;
    };
    const openDot = (path: string) => {
      const key = openKey(path);
      return marks.get(path)?.dots.find((dot) => dot.key === key);
    };

    return {
      any: marks.size > 0,

      annotate(path, review) {
        const dot = openDot(path);
        const slots = [
          ...(marks.get(path)?.blocks ?? []).map((block) => ({
            side: "additions" as const,
            lineNumber: block.anchor,
          })),
          ...(dot ? [{ side: dot.side, lineNumber: dot.line }] : []),
        ];
        if (!slots.length) return review;

        const slotKey = (at: LinePlace) =>
          `${at.side}:${String(at.lineNumber)}`;
        const taken = new Set(review.map(slotKey));
        const annotations = [...review];
        for (const slot of slots) {
          const key = slotKey(slot);
          if (taken.has(key)) continue;
          taken.add(key);
          annotations.push({ ...slot, metadata: READ_ONLY });
        }

        return annotations;
      },

      paint(root, diff, path, rendered) {
        const focus =
          returnFocus.current?.path === path
            ? returnFocus.current.key
            : undefined;
        const focused = syncGutterDots(
          root,
          diff,
          (marks.get(path)?.dots ?? []).map((dot) => ({
            ...dot,
            label: lineDotLabel(dot),
          })),
          openKey(path),
          {
            toggle: (key) => {
              toggle(path, key);
            },
            close: (key) => {
              close(path, key);
            },
          },
          focus
        );
        if (focused && rendered) returnFocus.current = null;
      },

      readsAt(path, at) {
        const own = marks.get(path);
        const file = shown.get(path);
        const dot = openDot(path);
        const blocks =
          at.side === "additions"
            ? (own?.blocks ?? []).filter(
                (block) => block.anchor === at.lineNumber
              )
            : [];

        return (
          <>
            {blocks.map((block) => (
              <ScopeSignalRow key={block.start} scope={block} file={file} />
            ))}
            {dot?.side === at.side && dot.line === at.lineNumber && (
              <LineDotRead
                dot={dot}
                file={file}
                onClose={() => {
                  close(path, dot.key);
                }}
              />
            )}
          </>
        );
      },

      fileDot(path) {
        if (!marks.get(path)?.file) return null;

        return (
          <ScoreDot
            label={FILE_READ_LABEL}
            open={openKey(path) === FILE_KEY}
            onToggle={() => {
              toggle(path, FILE_KEY);
            }}
            onClose={() => {
              close(path, FILE_KEY);
            }}
            buttonRef={(button) => {
              if (button) fileDots.current.set(path, button);
              else fileDots.current.delete(path);
            }}
          />
        );
      },

      headerRow(path) {
        const own = marks.get(path);
        const file = shown.get(path);
        const read = openKey(path) === FILE_KEY ? own?.file : undefined;
        if (!read && !own?.change) return null;

        return (
          <div className="signal-header-row">
            {read && (
              <FileDotRead
                score={read}
                file={file}
                onClose={() => {
                  close(path, FILE_KEY);
                }}
              />
            )}
            {own?.change && (
              <ScopedSignalChips
                signals={own.change.signals}
                entity={{ kind: "diff", path }}
                file={file}
                label="Change signals"
                tag="This change"
                moderateVisible={0}
              />
            )}
          </div>
        );
      },
    };
  }, [marks, open, shown, toggle, close]);
}
