import type { MachinePreview, RequirementsPreview } from "../../bindings";
import { useNow } from "../../hooks/useWorktreePr";
import { formatAgo } from "../../utils/formatRelative";
import { Badge } from "../atoms/Badge";
import { NOTE, WARNING } from "../TaskDetail/placementStyles";
import { explainEnforcement, explainMachine, explainWarning, hasChanges } from "./requirements";

const AGE_REFRESH_MS = 15_000;

const HEADING = "text-content font-medium text-[var(--color-fg)]";

function ChangedLines({ verb, lines }: { verb: "Add" | "Remove"; lines: readonly string[] }) {
  return lines.map((line) => (
    <li key={line} className="flex gap-2">
      <span className={`w-16 shrink-0 ${verb === "Add" ? "text-[var(--color-ok)]" : "text-[var(--color-err)]"}`}>{verb}</span>
      <code className="min-w-0 break-words text-[var(--color-fg)]">{line}</code>
    </li>
  ));
}

function Changes({ preview }: { preview: RequirementsPreview }) {
  const { enforcement_before: before, enforcement: after } = preview;
  const [was, becomes] = [explainEnforcement(before), explainEnforcement(after)];

  if (!hasChanges(preview)) return <p className={NOTE}>Nothing. This is what is saved already.</p>;
  return (
    <ul className="space-y-1 text-secondary">
      {was !== becomes && (
        <li className="flex gap-2">
          <span className="w-16 shrink-0 text-[var(--color-fg-mute)]">Enforce</span>
          <span className="min-w-0">
            <span className="block text-[var(--color-fg-mute)]">Before: {was}</span>
            <span className="block text-[var(--color-fg)]">After: {becomes}</span>
          </span>
        </li>
      )}
      {was === becomes && before.locations !== after.locations && (
        <li className={NOTE}>
          Enforcing locations is switched {after.locations ? "on" : "off"}. It makes no difference while requirements are enforced.
        </li>
      )}
      <ChangedLines verb="Add" lines={preview.added} />
      <ChangedLines verb="Remove" lines={preview.removed} />
    </ul>
  );
}

function MachineRow({ machine, preview, now }: { machine: MachinePreview; preview: RequirementsPreview; now: Date }) {
  const reasons = explainMachine(machine, preview.enforcement);
  const age = machine.last_reported_at
    ? `Last reported ${formatAgo(machine.last_reported_at, now)}`
    : "Has never reported";

  return (
    <li className="space-y-0.5 border-t border-[var(--color-line)] py-2 first:border-t-0">
      <div className="flex items-center gap-2">
        <span className="min-w-0 truncate text-content text-[var(--color-fg)]">{machine.name}</span>
        <Badge intent={machine.eligible ? "success" : "warning"} dot>{machine.eligible ? "Eligible" : "Not eligible"}</Badge>
        <span className={`ml-auto shrink-0 ${NOTE}`}>{age}</span>
      </div>
      {reasons.map((reason) => (
        <p key={reason} className="break-words text-secondary text-[var(--color-fg-soft)] first-letter:uppercase">{reason}</p>
      ))}
    </li>
  );
}

/** What a draft changes, and which machines would do, before it is saved. */
export function RequirementsReview({ preview, saved }: { preview: RequirementsPreview; saved: boolean }) {
  const now = new Date(useNow(AGE_REFRESH_MS));
  const { machines, warnings, inherited } = preview;

  return (
    <div className="space-y-5">
      {!saved && (
        <section aria-label="What changes" className="space-y-2">
          <h3 className={HEADING}>What changes</h3>
          <Changes preview={preview} />
        </section>
      )}

      {inherited.length > 0 && (
        <section aria-label="From the project" className="space-y-1">
          <h3 className={HEADING}>Also required by the project</h3>
          <ul className="text-secondary text-[var(--color-fg-soft)]">
            {inherited.map((line) => <li key={line}><code>{line}</code></li>)}
          </ul>
        </section>
      )}

      <section aria-label="Machines" className="space-y-2">
        <div>
          <h3 className={HEADING}>Where work could start</h3>
          <p className={NOTE}>By each machine’s last report. Sacrum decides again when a ticket starts.</p>
        </div>
        {warnings.length > 0 && (
          <ul className="space-y-1" data-testid="requirements-warnings">
            {warnings.map((warning) => <li key={warning.kind} className={WARNING}>{explainWarning(warning)}</li>)}
          </ul>
        )}
        {machines.length === 0 && <p className={NOTE}>No machine is enrolled.</p>}
        <ul>
          {machines.map((machine) => (
            <MachineRow key={machine.daemon_id} machine={machine} preview={preview} now={now} />
          ))}
        </ul>
      </section>
    </div>
  );
}
