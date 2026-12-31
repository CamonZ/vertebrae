import { useNavigate } from "react-router-dom";
import type { LocalDaemonStatus, ServiceState } from "../bindings";
import { Button } from "../components/atoms/Button";
import { daemonBlocker, daemonName, registrationWith, type MachineSnapshot, type Registration } from "./machineChecklist";
import { FixError, FixFooter } from "./FixParts";
import type { MachineSetup } from "./useMachineSetup";

const BLOCKER_NOTES = {
  tool: "Registers this computer once vtb-daemon is installed.",
  backend: "Registers this computer with the backend once it is connected.",
} as const;

const SERVICE_LABELS: Record<ServiceState["kind"], string> = {
  running: "Running",
  loaded: "Stopped",
  not_loaded: "Not started at login",
  worktree_stopped: "Worktree daemon stopped",
};

const UNVERIFIED_NOTE =
  "The backend did not confirm that this computer is registered with the connected account. Local chats keep working.";

const REGISTRATION_REASONS: Record<Exclude<Registration, "verified" | "unlinked" | "unverified">, string | null> = {
  not_enrolled: null,
  retired: "This computer's registration was removed, so it is registered again.",
  legacy: "This computer used an old registration, so it is registered again.",
  other_backend: "This computer is registered with another backend, so it is moved to the connected one.",
  other_account: "This computer is registered with another account, so it is registered with the connected one.",
  other_location: "This registration was copied from another computer, so this one gets its own.",
};

function DetailLine({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
  return (
    <li className="grid grid-cols-[8rem_minmax(0,1fr)] items-baseline gap-3 py-1.5">
      <span className="text-content text-[var(--color-fg)]">{label}</span>
      <span className={`truncate text-[var(--color-fg-soft)] ${mono ? "font-mono text-secondary" : "text-content"}`} title={value}>
        {value}
      </span>
    </li>
  );
}

function LinkLocation({ daemon }: { daemon: MachineSetup["daemon"] }) {
  const { activity, register } = daemon;

  return (
    <div className="space-y-2">
      <FixFooter note="Link this computer so setting it up again reuses this registration. Its daemon reconnects.">
        <Button size="sm" disabled={activity.status === "working"} onClick={register}>Link this computer</Button>
      </FixFooter>
      {activity.status === "failed" && <FixError message={activity.message} />}
    </div>
  );
}

function RegisteredDetails({ status, service, backendUrl, daemon }: {
  status: LocalDaemonStatus; service: ServiceState | null; backendUrl: string; daemon: MachineSetup["daemon"];
}) {
  const navigate = useNavigate();
  const daemonId = status.enrollment.state === "enrolled" ? status.enrollment.daemon_id : "";
  const canLink = status.check.result === "unlinked" && status.check.can_link;

  return (
    <div className="space-y-3">
      <ul aria-label="This computer's daemon">
        <DetailLine label="Name" value={daemonName(status)} />
        <DetailLine label="Daemon ID" value={daemonId} mono />
        <DetailLine label="Backend" value={backendUrl} />
        {service && <DetailLine label="Service" value={SERVICE_LABELS[service.kind]} />}
      </ul>

      {daemon.serviceActivity.status === "failed" && (
        <FixError message={daemon.serviceActivity.message} retryLabel="Try again" onRetry={daemon.startService} />
      )}

      {canLink && <LinkLocation daemon={daemon} />}

      <FixFooter note="Workflow steps sent to this daemon run on this computer.">
        <Button size="sm" onClick={() => { void navigate("/daemons"); }}>Open daemons</Button>
      </FixFooter>
    </div>
  );
}

function RegistrationProgress({ status, reason, daemon }: {
  status: LocalDaemonStatus; reason: string | null; daemon: MachineSetup["daemon"];
}) {
  if (daemon.activity.status === "failed") {
    return <FixError message={daemon.activity.message} retryLabel="Try again" onRetry={daemon.register} />;
  }

  return (
    <div role="status" className="space-y-1 text-content text-[var(--color-fg-soft)]">
      {reason && <p>{reason}</p>}
      <p>Registering this computer as <span className="text-[var(--color-fg)]">{status.computer_name}</span>…</p>
    </div>
  );
}

function RegistrationDetails({ status, service, backendUrl, daemon }: {
  status: LocalDaemonStatus; service: ServiceState | null; backendUrl: string; daemon: MachineSetup["daemon"];
}) {
  const registration = registrationWith(status, backendUrl);

  if (registration === "unverified") {
    return <FixError message={UNVERIFIED_NOTE} retryLabel="Check again" onRetry={daemon.retry} />;
  }
  if (registration === "verified" || registration === "unlinked") {
    return <RegisteredDetails status={status} service={service} backendUrl={backendUrl} daemon={daemon} />;
  }

  return <RegistrationProgress status={status} reason={REGISTRATION_REASONS[registration]} daemon={daemon} />;
}

export function DaemonFix({ snapshot, daemon }: { snapshot: MachineSnapshot; daemon: MachineSetup["daemon"] }) {
  const blocker = daemonBlocker(snapshot);
  if (blocker) return <p className="text-content text-[var(--color-fg-mute)]">{BLOCKER_NOTES[blocker]}</p>;

  const { backend, daemon: probe, tools } = snapshot;
  if (probe.status === "pending" || backend.status !== "ok") return null;
  if (probe.status === "error") return <FixError message={probe.message} retryLabel="Check again" onRetry={daemon.retry} />;

  const service = tools.status === "ok" ? tools.data.service : null;
  return <RegistrationDetails status={probe.data} service={service} backendUrl={backend.data.url} daemon={daemon} />;
}
