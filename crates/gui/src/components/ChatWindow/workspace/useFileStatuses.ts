import { useEffect, useRef, useState } from "react";
import { commands, type ComparisonRequest, type FileStatus } from "../../../bindings";

const WHOLE_BRANCH: ComparisonRequest = {
  base: null,
  target: { kind: "working_tree" },
  merge_base: true,
};
const UNMARKED: ReadonlyMap<string, FileStatus> = new Map();

async function readStatuses(worktreePath: string): Promise<ReadonlyMap<string, FileStatus>> {
  try {
    const result = await commands.loadWorktreeChanges(worktreePath, WHOLE_BRANCH);
    // A folder outside Git has no changes to mark.
    if (result.status === "error") return UNMARKED;
    return new Map(result.data.files.map(({ path, status }) => [path, status]));
  } catch {
    return UNMARKED;
  }
}

/**
 * How each file of a checkout differs from its default branch, read again on
 * every `refresh`. Requests made during a read coalesce into one more.
 */
export function useFileStatuses(worktreePath: string, refresh: number) {
  const [statuses, setStatuses] = useState(UNMARKED);
  const request = useRef<(() => void) | null>(null);

  useEffect(() => {
    let current = true;
    let reading = false;
    let asked = false;
    const read = async () => {
      asked = true;
      if (reading) return;
      reading = true;
      while (asked) {
        asked = false;
        const next = await readStatuses(worktreePath);
        if (!current) return;
        setStatuses(next);
      }
      reading = false;
    };
    request.current = () => void read();

    return () => {
      current = false;
      request.current = null;
    };
  }, [worktreePath]);
  useEffect(() => { request.current?.(); }, [worktreePath, refresh]);

  return statuses;
}
