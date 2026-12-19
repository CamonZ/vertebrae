import { useEffect, useId, useState } from "react";
import { commands, type SharedSettings } from "../../../bindings";

export function AcpStepProviderFields({
  provider,
  model,
  onProvider,
  onModel,
}: {
  provider: string;
  model: string;
  onProvider: (value: string) => void;
  onModel: (value: string) => void;
}) {
  const id = useId();
  const [profiles, setProfiles] = useState<
    NonNullable<SharedSettings["acp_providers"]>
  >([]);
  useEffect(() => {
    let active = true;
    void commands
      .getSharedSettings()
      .then((result) => {
        if (active && result.status === "ok") setProfiles(result.data.acp_providers ?? []);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, []);
  const models = profiles.find((p) => p.id === provider)?.models ?? [];
  return (
    <>
      <label>
        ACP provider
        <input value={provider} list={`${id}-providers`} onChange={(e) => { onProvider(e.target.value); }} />
      </label>
      <datalist id={`${id}-providers`}>
        {profiles.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
      </datalist>
      <label>
        Model
        <input value={model} list={`${id}-models`} onChange={(e) => { onModel(e.target.value); }} />
      </label>
      <datalist id={`${id}-models`}>
        {models.map((modelId) => <option key={modelId} value={modelId} />)}
      </datalist>
    </>
  );
}
