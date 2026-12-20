import type { AssetInstall, MachineAssets } from "../bindings";
import { Button } from "../components/atoms/Button";
import type { Probe } from "./machineChecklist";
import { FixError, FixFooter } from "./FixParts";
import type { MachineSetup } from "./useMachineSetup";

function AssetLine({ label, asset }: { label: string; asset: AssetInstall }) {
  return (
    <li className="grid grid-cols-[8rem_minmax(0,1fr)_6rem] items-baseline gap-3 py-1.5">
      <span className="text-content text-[var(--color-fg)]">{label}</span>
      {asset.state === "installed" ? (
        <span className="truncate font-mono text-secondary text-[var(--color-fg-soft)]" title={asset.path}>{asset.path}</span>
      ) : (
        <span className="break-words text-content text-[var(--color-err)]">{asset.message}</span>
      )}
      <span className="text-right font-mono text-secondary text-[var(--color-fg-mute)]">
        {asset.state === "installed" ? `${String(asset.files)} files` : "—"}
      </span>
    </li>
  );
}

export function AssetsFix({ probe, assets }: { probe: Probe<MachineAssets>; assets: MachineSetup["assets"] }) {
  if (probe.status === "pending") return null;
  if (probe.status === "error") return <FixError message={probe.message} retryLabel="Install again" onRetry={assets.retry} />;

  return (
    <div className="space-y-3">
      <ul aria-label="Managed assets">
        <AssetLine label="Skills" asset={probe.data.skills} />
        <AssetLine label="Agent context" asset={probe.data.agent_context} />
      </ul>

      {assets.activity.status === "failed" && <FixError message={assets.activity.message} />}

      <FixFooter note="Agents read these when they work in your projects. Vertebrae refreshes them at every launch.">
        <Button size="sm" loading={assets.activity.status === "working"} onClick={assets.retry}>Install again</Button>
      </FixFooter>
    </div>
  );
}
