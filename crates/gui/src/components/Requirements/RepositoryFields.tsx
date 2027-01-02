import { useState } from "react";
import type { ProjectRepository } from "../../bindings";
import { useChangeRepository } from "../../hooks/useRequirements";
import { Button } from "../atoms/Button";
import { Input } from "../atoms/Input";
import { Field } from "../StepPanel/fields";
import { ERROR, NOTE } from "../TaskDetail/placementStyles";
import { VERBATIM, saveErrorMessage } from "./requirements";

const HOLDS_LOGIN = /^https?:\/\/[^/]*@/i;

interface DeclareRepositoryProps {
  connectionId: string;
  projectId: string;
  onClose: () => void;
}

/** Saved by itself: a repository must be declared before anything can require it. */
function DeclareRepository({ connectionId, projectId, onClose }: DeclareRepositoryProps) {
  const [name, setName] = useState("");
  const [origin, setOrigin] = useState("");
  const change = useChangeRepository(connectionId);
  const holdsLogin = HOLDS_LOGIN.test(origin.trim());
  const ready = name.trim() !== "" && origin.trim() !== "" && !holdsLogin;

  return (
    <form
      aria-label="Declare a repository"
      className="space-y-2 rounded-[var(--radius-md)] border border-[var(--color-line)] p-3"
      onSubmit={(event) => {
        event.preventDefault();
        // React also hands it to the panel that opened the dialog.
        event.stopPropagation();
        if (!ready || change.isPending) return;
        change.mutate(
          { kind: "declare", project_id: projectId, name: name.trim(), origin: origin.trim() },
          { onSuccess: onClose }
        );
      }}
    >
      <Field label="Name">
        {({ id }) => (
          <Input
            id={id}
            value={name}
            autoFocus
            placeholder="e.g. trade_gateway"
            {...VERBATIM}
            onChange={(event) => { setName(event.target.value); }}
          />
        )}
      </Field>
      <Field label="Git remote" error={holdsLogin ? "Leave the user name and password out of the address." : undefined}>
        {({ id, invalid, describedBy }) => (
          <Input
            id={id}
            value={origin}
            invalid={invalid}
            aria-describedby={describedBy}
            placeholder="e.g. git@github.com:team/trade_gateway.git"
            {...VERBATIM}
            onChange={(event) => { setOrigin(event.target.value); }}
          />
        )}
      </Field>
      {change.error && <p role="alert" className={ERROR}>{saveErrorMessage(change.error)}</p>}
      <div className="flex items-center justify-between gap-2">
        <p className={NOTE}>This is saved right away. It is not required until you tick it.</p>
        <span className="flex shrink-0 gap-2">
          <Button size="sm" variant="ghost" disabled={change.isPending} onClick={onClose}>Cancel</Button>
          <Button size="sm" type="submit" loading={change.isPending} disabled={!ready}>Declare</Button>
        </span>
      </div>
    </form>
  );
}

interface RepositoryFieldsProps {
  repositories: readonly ProjectRepository[];
  requiredIds: readonly string[];
  /** What the ticket's project already requires. */
  inheritedIds: readonly string[];
  disabled: boolean;
  connectionId: string;
  /** Null where none can be declared. */
  projectId: string | null;
  onChange: (ids: string[]) => void;
}

/** Which of the project's repositories must be checked out on a machine. */
export function RepositoryFields(props: RepositoryFieldsProps) {
  const { repositories, requiredIds, inheritedIds, disabled, connectionId, projectId, onChange } = props;
  const [declaring, setDeclaring] = useState(false);

  return (
    <div className="space-y-2">
      {repositories.length === 0 && (
        <p className={NOTE}>
          The project declares no repositories{projectId ? " yet." : ". Declare them in the project's requirements."}
        </p>
      )}
      {repositories.map(({ id, name, origin }) => {
        const inherited = inheritedIds.includes(id);

        return (
          <label key={id} className="flex cursor-pointer items-start gap-2">
            <input
              type="checkbox"
              className="mt-1 disabled:opacity-40"
              checked={inherited || requiredIds.includes(id)}
              disabled={disabled || inherited}
              onChange={(event) => {
                const others = requiredIds.filter((each) => each !== id);
                onChange(event.target.checked ? [...others, id] : others);
              }}
            />
            <span className="min-w-0">
              <span className="block text-content text-[var(--color-fg)]">{name}</span>
              <span className={`block break-all ${NOTE}`}>{inherited ? "Required by the project" : origin}</span>
            </span>
          </label>
        );
      })}
      {projectId && !declaring && (
        <Button size="sm" disabled={disabled} onClick={() => { setDeclaring(true); }}>Declare a repository…</Button>
      )}
      {projectId && declaring && (
        <DeclareRepository connectionId={connectionId} projectId={projectId} onClose={() => { setDeclaring(false); }} />
      )}
    </div>
  );
}
