import { useState } from "react";
import type { PlacementPolicy, ProjectPlacement, RequirementsDraft } from "../../bindings";
import { useProjectPlacement, useTaskAdditions } from "../../hooks/useRequirements";
import { Modal } from "../molecules/Modal";
import { NOTE } from "../TaskDetail/placementStyles";
import { ReadError } from "./ReadError";
import type { EditPhase } from "./requirements";
import { RequirementsEditor } from "./RequirementsEditor";

const EMPTY_POLICY: PlacementPolicy = { repository_ids: [], requirements: [], resources: [] };

function savedForProject({ project_id, enforcement, policy }: ProjectPlacement): RequirementsDraft {
  return { kind: "project", project_id, enforcement, policy: policy ?? EMPTY_POLICY };
}

interface DialogContentProps {
  projectId: string;
  onClose: () => void;
  onPhase: (phase: EditPhase) => void;
}

function ProjectContent({ projectId, ...editor }: DialogContentProps) {
  const project = useProjectPlacement(projectId);

  if (project.data && project.connectionId) {
    return (
      <RequirementsEditor
        key={project.connectionId}
        {...editor}
        saved={savedForProject(project.data)}
        project={project.data}
        connectionId={project.connectionId}
        locked={false}
      />
    );
  }
  return project.error ? <ReadError read={project} /> : <Loading />;
}

interface Ticket {
  id: string;
  name: string;
  running: boolean;
  /** What Sacrum decided about it, for what is saved now. */
  decision: string;
}

function TicketContent({ projectId, ticket, ...editor }: DialogContentProps & { ticket: Ticket }) {
  const project = useProjectPlacement(projectId);
  const additions = useTaskAdditions(ticket.id);
  const failed = [project, additions].find(({ error, data }) => error && !data);

  if (failed) return <ReadError read={failed} />;
  if (!project.data || !additions.data || !project.connectionId) return <Loading />;
  return (
    <>
      <p className={NOTE}>
        These add to the project’s requirements and never weaken them. Sacrum’s decision now: {ticket.decision}.
      </p>
      <RequirementsEditor
        key={project.connectionId}
        {...editor}
        saved={{ kind: "task", task_id: ticket.id, additions: additions.data }}
        project={project.data}
        connectionId={project.connectionId}
        locked={ticket.running}
      />
    </>
  );
}

function Loading() {
  return <p role="status" className={NOTE}>Loading requirements…</p>;
}

interface RequirementsDialogProps {
  projectId: string;
  /** Edits what this ticket needs beyond its project, instead of the project. */
  ticket?: Ticket;
  onClose: () => void;
}

export function RequirementsDialog({ projectId, ticket, onClose }: RequirementsDialogProps) {
  const [phase, setPhase] = useState<EditPhase>("clean");
  const [leaving, setLeaving] = useState(false);
  const content = { projectId, onClose, onPhase: setPhase };

  return (
    <>
      <Modal
        open
        onClose={() => {
          if (phase === "edited") setLeaving(true);
          else onClose();
        }}
        title={ticket ? `What ${ticket.name} needs from a machine` : "Where this project’s work may run"}
        variant="sheet"
        preventClose={phase === "saving" || leaving}
        className="max-w-[calc(100vw-2rem)]"
      >
        <div className="space-y-4" data-testid="requirements-dialog">
          {ticket ? <TicketContent {...content} ticket={ticket} /> : <ProjectContent {...content} />}
        </div>
      </Modal>
      <Modal
        open={leaving}
        variant="confirm"
        title="Discard your changes?"
        description="They are not saved yet."
        confirmLabel="Discard"
        cancelLabel="Keep editing"
        confirmIntent="danger"
        onClose={() => { setLeaving(false); }}
        onConfirm={onClose}
      />
    </>
  );
}
