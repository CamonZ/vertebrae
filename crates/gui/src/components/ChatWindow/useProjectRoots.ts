import { useEffect, useState } from "react";
import { commands } from "../../bindings";

const NO_ROOTS: readonly string[] = [];
const MAX_PROJECTS = 32;
/** The last roots read per project, so returning to a chat renders its links once. */
const known = new Map<string, readonly string[]>();

function remember(projectPath: string, roots: readonly string[]) {
  const previous = known.get(projectPath);
  const same =
    previous?.length === roots.length &&
    previous.every((root, index) => root === roots[index]);
  const kept = same ? previous : roots;
  known.delete(projectPath);
  known.set(projectPath, kept);
  for (const oldest of known.keys()) {
    if (known.size <= MAX_PROJECTS) break;
    known.delete(oldest);
  }
  return kept;
}

/** The project's checkouts besides `projectPath` itself, read again on mount. */
export function useProjectRoots(
  projectPath: string | null | undefined
): readonly string[] {
  const [read, setRead] = useState<{
    projectPath: string;
    roots: readonly string[];
  } | null>(null);

  useEffect(() => {
    if (!projectPath) return;
    let cancelled = false;
    void commands
      .getLocalFileRoots(projectPath)
      .then((result) => {
        if (result.status !== "ok") return;
        const roots = remember(projectPath, result.data);
        if (!cancelled) setRead({ projectPath, roots });
      })
      .catch((error: unknown) => {
        if (!cancelled)
          console.warn("Could not resolve local chat worktree roots:", error);
      });
    return () => {
      cancelled = true;
    };
  }, [projectPath]);

  if (!projectPath) return NO_ROOTS;
  return read?.projectPath === projectPath
    ? read.roots
    : (known.get(projectPath) ?? NO_ROOTS);
}
