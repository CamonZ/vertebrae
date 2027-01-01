import { useContext, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { queryClient } from "../../query/queryClient";
import {
  FileReferenceNavigationContext,
  type FileReferenceNavigation,
} from "./FileReferenceNavigationContext";
import { findFileCheckout } from "./findFileCheckout";
import { parseFileDestination, type FileDestination } from "./localFileReference";

interface MarkdownFileLinkProps {
  destination: string;
  /** What to show for a destination that is not a file. */
  fallback: ReactNode;
  children: ReactNode;
}

const fileLinkKey = (checkouts: readonly string[]) => ["file-link", ...checkouts];

/** Check the files that shown links name again. */
export function recheckFileLinks(checkouts: readonly string[]) {
  void queryClient.invalidateQueries({ queryKey: fileLinkKey(checkouts) });
}

/** A Markdown link to a local file, which opens only once the file is found. */
export function MarkdownFileLink({ destination, fallback, children }: MarkdownFileLinkProps) {
  const files = useContext(FileReferenceNavigationContext);
  const target = files && parseFileDestination(destination, files.checkouts);
  if (!target) return fallback;

  return (
    <VerifiedFileLink files={files} target={target} fallback={fallback}>
      {children}
    </VerifiedFileLink>
  );
}

function VerifiedFileLink({
  files,
  target,
  fallback,
  children,
}: {
  files: FileReferenceNavigation;
  target: FileDestination;
  fallback: ReactNode;
  children: ReactNode;
}) {
  const { root, path, line, column } = target;
  const { data: checkout } = useQuery(
    {
      queryKey: [...fileLinkKey(files.checkouts), { root, path }],
      queryFn: () => findFileCheckout(path, root === null ? files.checkouts : [root]),
      staleTime: 0,
      refetchOnWindowFocus: true,
    },
    queryClient
  );
  if (!checkout) return fallback;

  const location = [path, line, line && column].filter(Boolean).join(":");
  const elsewhere = checkout === files.checkouts[0] ? "" : " in the main checkout";
  return (
    <button
      type="button"
      className="inline cursor-pointer text-left text-[var(--link-fg)] underline decoration-current/30 hover:decoration-current"
      title={`Open ${location}${elsewhere}`}
      data-testid="local-file-reference-link"
      data-actionable-reference="file"
      data-file-reference-id={JSON.stringify([root, path, line, column])}
      data-file-path={path}
      data-file-line={line ?? undefined}
      data-file-column={column ?? undefined}
      onClick={() => { files.open(target); }}
    >
      <span className="pointer-events-none">{children}</span>
    </button>
  );
}
