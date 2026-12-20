import { useState } from "react";
import type {
  LocalBackendProgressEvent,
  LocalBackendProgressStage,
  LocalBackendRuntimes,
  RuntimeKind,
  SacrumConfigStatus,
} from "../bindings";
import { Button } from "../components/atoms/Button";
import { Input } from "../components/atoms/Input";
import { Select } from "../components/atoms/Select";
import { SegmentedControl } from "../components/molecules/SegmentedControl";
import { isBackendConfigured, type Probe } from "./machineChecklist";
import { FixError, FixFooter } from "./FixParts";
import { runtimeLabel } from "./rowSummary";
import type { MachineSetup } from "./useMachineSetup";

type BackendMode = "local" | "remote";

const MODE_OPTIONS = [
  { value: "local" as const, label: "Run it on this computer" },
  { value: "remote" as const, label: "Connect to an existing backend" },
];

const STAGES: readonly LocalBackendProgressStage[] = ["pulling", "migrating", "health", "seeding"];
const STAGE_LABELS: Record<LocalBackendProgressStage, string> = {
  pulling: "Pull images",
  migrating: "Migrate database",
  health: "Health check",
  seeding: "Create account",
};

function initialMode(status: SacrumConfigStatus, runtimes: Probe<LocalBackendRuntimes>): BackendMode {
  const runsLocally = runtimes.status === "ok" && runtimes.data.saved_runtime !== null;

  return isBackendConfigured(status) && !runsLocally ? "remote" : "local";
}

function preferredRuntime(runtimes: LocalBackendRuntimes): RuntimeKind {
  return runtimes.saved_runtime ?? runtimes.options.find((option) => option.installed)?.runtime ?? "docker";
}

function LocalProgress({ progress }: { progress: LocalBackendProgressEvent | null }) {
  const current = progress ? STAGES.indexOf(progress.stage) : -1;

  return (
    <div role="status" className="space-y-2">
      <p className="text-content text-[var(--color-fg)]">{progress?.message ?? "Starting the backend containers…"}</p>
      <ol className="grid grid-cols-4 gap-2 text-secondary" aria-label="Local backend progress">
        {STAGES.map((stage, index) => (
          <li
            key={stage}
            aria-current={index === current ? "step" : undefined}
            className={index < current ? "text-[var(--color-ok)]" : index === current ? "text-[var(--color-accent)]" : "text-[var(--color-fg-mute)]"}
          >
            {STAGE_LABELS[stage]}
          </li>
        ))}
      </ol>
    </div>
  );
}

function LocalBackendForm({ runtimes, backend }: { runtimes: Probe<LocalBackendRuntimes>; backend: MachineSetup["backend"] }) {
  const [chosen, setChosen] = useState<RuntimeKind | null>(null);
  const starting = backend.localActivity.status === "working";

  if (runtimes.status === "pending") return <p className="text-content text-[var(--color-fg-mute)]">Looking for Docker and Podman…</p>;
  if (runtimes.status === "error") return <FixError message={runtimes.message} retryLabel="Check again" onRetry={backend.retry} />;

  const runtime = chosen ?? preferredRuntime(runtimes.data);
  const option = runtimes.data.options.find((candidate) => candidate.runtime === runtime);
  const installed = option?.installed === true;

  return (
    <div className="space-y-3">
      <RuntimeSelect
        runtimes={runtimes.data}
        value={runtime}
        disabled={starting || runtimes.data.saved_runtime !== null}
        onChange={setChosen}
      />

      <LocalStatus option={option} starting={starting} backend={backend} />

      <FixFooter note="Vertebrae runs the containers, creates your account and then registers this computer with it.">
        <Button variant="primary" loading={starting} disabled={!installed} onClick={() => { backend.startLocal(runtime); }}>
          {backend.adoptionPrompt ? "Adopt existing backend" : "Start local backend"}
        </Button>
      </FixFooter>
    </div>
  );
}

function RuntimeSelect({ runtimes, value, disabled, onChange }: {
  runtimes: LocalBackendRuntimes;
  value: RuntimeKind;
  disabled: boolean;
  onChange: (runtime: RuntimeKind) => void;
}) {
  return (
    <div className="grid grid-cols-[8rem_minmax(0,16rem)] items-center gap-3">
      <label htmlFor="machine-backend-runtime" className="text-content text-[var(--color-fg-soft)]">Container runtime</label>
      <Select
        id="machine-backend-runtime"
        value={value}
        disabled={disabled}
        onChange={(event) => { onChange(event.target.value as RuntimeKind); }}
        options={runtimes.options.map((candidate) => ({
          value: candidate.runtime,
          label: candidate.installed ? runtimeLabel(candidate.runtime) : `${runtimeLabel(candidate.runtime)} (not installed)`,
        }))}
      />
    </div>
  );
}

function LocalStatus({ option, starting, backend }: {
  option: LocalBackendRuntimes["options"][number] | undefined;
  starting: boolean;
  backend: MachineSetup["backend"];
}) {
  const diagnostic = option && !option.installed ? option.diagnostic : null;

  return (
    <>
      {diagnostic && <FixError message={diagnostic} retryLabel="Check again" onRetry={backend.retry} />}
      {starting && <LocalProgress progress={backend.progress} />}
      {backend.localActivity.status === "failed" && <FixError message={backend.localActivity.message} />}
      {backend.adoptionPrompt && <p className="text-content text-[var(--color-warn)]">{backend.adoptionPrompt}</p>}
    </>
  );
}

function RemoteBackendForm({ status, backend }: { status: SacrumConfigStatus; backend: MachineSetup["backend"] }) {
  const [url, setUrl] = useState(status.url);
  const [token, setToken] = useState("");
  const connecting = backend.connectActivity.status === "working";
  const needsToken = !status.has_token && token.trim() === "";

  return (
    <form
      className="space-y-3"
      onSubmit={(event) => { event.preventDefault(); backend.connect(url.trim(), token.trim()); }}
    >
      <div className="grid grid-cols-[8rem_minmax(0,24rem)] items-center gap-3">
        <label htmlFor="machine-backend-url" className="text-content text-[var(--color-fg-soft)]">Backend URL</label>
        <Input id="machine-backend-url" type="url" mono value={url} onChange={(event) => { setUrl(event.target.value); }} />

        <label htmlFor="machine-backend-token" className="text-content text-[var(--color-fg-soft)]">API token</label>
        <Input
          id="machine-backend-token"
          type="password"
          autoComplete="off"
          placeholder={status.has_token ? "Leave blank to keep the saved token" : undefined}
          value={token}
          onChange={(event) => { setToken(event.target.value); }}
        />
      </div>

      {backend.connectActivity.status === "failed" && <FixError message={backend.connectActivity.message} />}

      <FixFooter note="Saved for every project on this computer. Vertebrae then registers this computer with the backend.">
        <Button type="submit" variant="primary" loading={connecting} disabled={url.trim() === "" || needsToken}>
          Connect
        </Button>
      </FixFooter>
    </form>
  );
}

export function BackendFix({ probe, runtimes, backend }: {
  probe: Probe<SacrumConfigStatus>; runtimes: Probe<LocalBackendRuntimes>; backend: MachineSetup["backend"];
}) {
  const [mode, setMode] = useState<BackendMode | null>(null);

  if (probe.status === "pending") return null;
  if (probe.status === "error") return <FixError message={probe.message} retryLabel="Check again" onRetry={backend.retry} />;

  const shown = mode ?? initialMode(probe.data, runtimes);
  const busy = backend.localActivity.status === "working" || backend.connectActivity.status === "working";

  return (
    <div className="space-y-4">
      <SegmentedControl
        ariaLabel="Where the backend runs"
        options={MODE_OPTIONS}
        value={shown}
        disabled={busy}
        onChange={(next) => { backend.reset(); setMode(next); }}
      />

      {shown === "local"
        ? <LocalBackendForm runtimes={runtimes} backend={backend} />
        : <RemoteBackendForm status={probe.data} backend={backend} />}
    </div>
  );
}
