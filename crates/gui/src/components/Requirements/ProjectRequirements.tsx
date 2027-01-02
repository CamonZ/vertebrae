import { useRef, useState } from "react";
import { useProjectPlacement } from "../../hooks/useRequirements";
import { Button } from "../atoms/Button";
import { ReadError } from "./ReadError";
import { explainEnforcement } from "./requirements";
import { RequirementsDialog } from "./RequirementsDialog";

/** What the project enforces now, and the way to change it. */
export function ProjectRequirements({ projectId }: { projectId: string }) {
  const read = useProjectPlacement(projectId);
  const [editing, setEditing] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);

  if (read.errorKind === "no_backend") return null;
  return (
    <section aria-label="Where work may run" className="flex min-w-0 flex-col items-start gap-1" data-testid="project-requirements">
      <span className="text-secondary text-[var(--color-fg-mute)]">Where work may run</span>
      {read.isLoading && <p role="status" className="text-secondary text-[var(--color-fg-mute)]">Loading…</p>}
      {read.error && !read.data && <ReadError read={read} />}
      {read.data && (
        <>
          <p className="text-content text-[var(--color-fg)]">{explainEnforcement(read.data.enforcement)}</p>
          <Button ref={trigger} type="button" size="sm" className="mt-1" aria-haspopup="dialog" onClick={() => { setEditing(true); }}>
            Edit requirements…
          </Button>
        </>
      )}

      {editing && (
        <RequirementsDialog
          projectId={projectId}
          onClose={() => {
            setEditing(false);
            trigger.current?.focus();
          }}
        />
      )}
    </section>
  );
}
