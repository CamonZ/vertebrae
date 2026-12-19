import { useState, useCallback, useEffect, useRef } from "react";
import type { CodeRef } from "../../bindings";
import { useCurrentProject } from "../../hooks/useCurrentProject";
import { LocalFileReferenceLink } from "../shared/LocalFileReferenceLink";
import { parseLocalFileReference } from "../shared/localFileReference";

interface CodeRefsSummaryProps {
  codeRefs: CodeRef[];
  /** Task worktrees take precedence over the globally selected project root. */
  projectRoot?: string | null;
}

function formatLineRange(
  lineStart?: number | null,
  lineEnd?: number | null,
): string | null {
  if (lineStart == null) return null;
  if (lineEnd == null || lineEnd === lineStart) return `L${String(lineStart)}`;
  return `L${String(lineStart)}-${String(lineEnd)}`;
}

function formatFullPath(codeRef: CodeRef): string {
  const lineRange = formatLineRange(codeRef.line_start, codeRef.line_end);
  return lineRange ? `${codeRef.path}:${lineRange}` : codeRef.path;
}

function CodeRefItem({
  codeRef,
  projectRoot,
}: {
  codeRef: CodeRef;
  projectRoot: string | null;
}) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout>>(undefined);
  const lineRange = formatLineRange(codeRef.line_start, codeRef.line_end);
  const parsed = projectRoot ? parseLocalFileReference(codeRef.path, projectRoot) : null;
  const fileReference = parsed
    ? { ...parsed, line: codeRef.line_start ?? parsed.line }
    : null;

  useEffect(() => () => {
    if (timerRef.current) clearTimeout(timerRef.current);
  }, []);

  const handleCopy = useCallback(
    async (e: React.MouseEvent) => {
      e.stopPropagation();
      try {
        await navigator.clipboard.writeText(formatFullPath(codeRef));
        setCopied(true);
        if (timerRef.current) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => {
          setCopied(false);
        }, 2000);
      } catch (err) {
        console.error("Failed to copy:", err);
      }
    },
    [codeRef],
  );

  const label = (
    <>
      <code className="truncate font-mono text-secondary text-[var(--color-fg-soft)]">
        {codeRef.path.split("/").pop() ?? codeRef.path}
      </code>
      {lineRange && (
        <span className="flex-shrink-0 rounded-[var(--radius-sm)] bg-[var(--color-accent-wash)] px-1 py-0.5 font-mono text-meta text-[var(--color-accent)]">
          {lineRange}
        </span>
      )}
    </>
  );

  return (
    <div className="group flex items-center justify-between gap-2 rounded-[var(--radius-sm)] bg-[var(--color-bg-2)] px-2.5 py-1.5">
      <div className="min-w-0 flex-1 flex items-center gap-2">
        <svg className="h-3 w-3 flex-shrink-0 text-[var(--color-fg-mute)]" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M10 20l4-16m4 4l4 4-4 4M6 16l-4-4 4-4" />
        </svg>
        {fileReference && projectRoot ? (
          <LocalFileReferenceLink reference={fileReference} projectRoot={projectRoot}>
            {label}
          </LocalFileReferenceLink>
        ) : (
          label
        )}
        {codeRef.name && (
          <span className="truncate text-secondary text-[var(--color-fg-mute)]">
            {codeRef.name}
          </span>
        )}
      </div>
      <button
        type="button"
        onClick={(e) => {
          void handleCopy(e);
        }}
        className="flex-shrink-0 rounded-[var(--radius-sm)] p-1 text-[var(--color-fg-mute)] opacity-0 transition-opacity hover:text-[var(--color-fg)] group-hover:opacity-100 cursor-pointer"
        title="Copy path"
        aria-label={copied ? "Copied!" : "Copy path to clipboard"}
      >
        <svg
          className={`h-3 w-3${copied ? " text-[var(--color-ok)]" : ""}`}
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={2}
            d={
              copied
                ? "M5 13l4 4L19 7"
                : "M8 16H6a2 2 0 01-2-2V6a2 2 0 012-2h8a2 2 0 012 2v2m-6 12h8a2 2 0 002-2v-8a2 2 0 00-2-2h-8a2 2 0 00-2 2v8a2 2 0 002 2z"
            }
          />
        </svg>
      </button>
    </div>
  );
}

export function CodeRefsSummary({ codeRefs, projectRoot }: CodeRefsSummaryProps) {
  const { path: currentProjectRoot } = useCurrentProject();
  const fileRoot = projectRoot ?? currentProjectRoot;

  if (codeRefs.length === 0) {
    return (
      <div className="px-4 py-3">
        <p className="text-content text-[var(--color-fg-mute)] italic">
          No code references
        </p>
      </div>
    );
  }

  return (
    <div className="space-y-1.5 px-4 py-3" data-testid="code-refs-summary">
      {codeRefs.map((ref, index) => (
        <CodeRefItem
          key={`${ref.path}-${String(index)}`}
          codeRef={ref}
          projectRoot={fileRoot}
        />
      ))}
    </div>
  );
}
