import { useNavigate } from "react-router-dom";
import type { DaemonEnrollment, LocalDaemonStatus, ServiceState } from "../bindings";
import { Button } from "../components/atoms/Button";
import { daemonBlocker, daemonName, isRegisteredWith, type MachineSnapshot } from "./machineChecklist";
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

function previousRegistration(enrollment: DaemonEnrollment) {
  switch (enrollment.state) {
    case "not_enrolled": return null;
    case "enrolled": return `Moving this computer from ${enrollment.endpoint} to the connected backend.`;
    case "retired": return "This computer's registration was removed, so it is registered again.";
    case "legacy": return "This computer used an old registration, so it is registered again.";
  }
}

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

function RegisteredDetails({ status, service, backendUrl, daemon }: {
  status: LocalDaemonStatus; service: ServiceState | null; backendUrl: string; daemon: MachineSetup["daemon"];
}) {
  const navigate = useNavigate();
  const daemonId = status.enrollment.state === "enrolled" ? status.enrollment.daemon_id : "";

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

      <FixFooter note="Workflow steps sent to this daemon run on this computer.">
        <Button size="sm" onClick={() => { void navigate("/daemons"); }}>Open daemons</Button>
      </FixFooter>
    </div>
  );
}

function Registration({ status, daemon }: { status: LocalDaemonStatus; daemon: MachineSetup["daemon"] }) {
  const previous = previousRegistration(status.enrollment);

  if (daemon.activity.status === "failed") {
    return <FixError message={daemon.activity.message} retryLabel="Try again" onRetry={daemon.register} />;
  }

  return (
    <div role="status" className="space-y-1 text-content text-[var(--color-fg-soft)]">
      {previous && <p>{previous}</p>}
      <p>Registering this computer as <span className="text-[var(--color-fg)]">{status.computer_name}</span>…</p>
    </div>
  );
}

export function DaemonFix({ snapshot, daemon }: { snapshot: MachineSnapshot; daemon: MachineSetup["daemon"] }) {
  const blocker = daemonBlocker(snapshot);
  if (blocker) return <p className="text-content text-[var(--color-fg-mute)]">{BLOCKER_NOTES[blocker]}</p>;

  const { backend, daemon: probe, tools } = snapshot;
  if (probe.status === "pending" || backend.status !== "ok") return null;
  if (probe.status === "error") return <FixError message={probe.message} retryLabel="Check again" onRetry={daemon.retry} />;

  if (isRegisteredWith(probe.data, backend.data.url)) {
    const service = tools.status === "ok" ? tools.data.service : null;
    return <RegisteredDetails status={probe.data} service={service} backendUrl={backend.data.url} daemon={daemon} />;
  }

  return <Registration status={probe.data} daemon={daemon} />;
}
