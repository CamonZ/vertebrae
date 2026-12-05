import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { VertebraeModelAction } from "../../../bindings";
import { Button } from "../../atoms/Button";
import { Input } from "../../atoms/Input";
import { Field } from "../SettingsFields";
import { card } from "../settingsStyles";
import { describeModelStatus } from "./vertebraeModel";
import { useVertebraeModel } from "./useVertebraeModel";

/**
 * The vertebrae model on this machine: its state, the download, and an
 * optional folder holding the files instead. The only place in the app that
 * mentions the model.
 */
export function VertebraeModelSettings() {
  const model = useVertebraeModel();
  const { snapshot } = model;
  const savedFolder = snapshot?.local_path ?? "";
  // What the user typed or picked; until then the field shows the saved
  // folder, so a change from elsewhere never overwrites an edit.
  const [draft, setDraft] = useState<string | null>(null);
  const folder = draft ?? savedFolder;

  const heading = (
    <header>
      <h2 className="font-serif text-2xl" data-settings-anchor>
        Vertebrae model
      </h2>
      <p className="mt-2 text-content leading-6 text-[var(--color-fg-soft)]">
        The model that scores changes, run on this machine. Download it, or use
        model files you already have.
      </p>
    </header>
  );

  if (!snapshot) {
    return (
      <section className="mt-10 space-y-4">
        {heading}
        <div className={card} role="status">
          {model.error ?? "Loading the model state…"}
        </div>
      </section>
    );
  }

  const can = (action: VertebraeModelAction) =>
    !model.busy && snapshot.actions.includes(action);
  const view = describeModelStatus(snapshot.status, snapshot.size_bytes);
  const state = snapshot.status.state;
  const chosen = folder.trim();
  const applyFolder = async (path: string | null) => {
    if (await model.chooseFolder(path)) setDraft(null);
  };
  const browse = async () => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "Choose the model folder",
    });
    if (typeof selected === "string") setDraft(selected);
  };

  return (
    <section className="mt-10 space-y-4" aria-label="Vertebrae model">
      {heading}
      <div className={`${card} space-y-4`} data-testid="vertebrae-model-status">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="min-w-0 flex-1" role="status">
            <p className="text-content font-medium text-[var(--color-fg)]">
              {view.label}
            </p>
            <p
              className={[
                "mt-1 break-words text-secondary leading-5",
                state === "failed"
                  ? "text-[var(--color-err)]"
                  : "text-[var(--color-fg-soft)]",
                state === "ready" ? "font-mono" : "",
              ].join(" ")}
            >
              {view.detail}
            </p>
          </div>
          <div className="flex shrink-0 gap-2">
            {can("download") && (
              <Button variant="primary" onClick={() => void model.download()}>
                {state === "failed" ? "Retry download" : "Download"}
              </Button>
            )}
            {can("cancel") && (
              <Button onClick={() => void model.cancel()}>
                Cancel download
              </Button>
            )}
            {can("delete") && (
              <Button variant="ghost" onClick={() => void model.remove()}>
                Delete download
              </Button>
            )}
          </div>
        </div>
        {view.percent !== null && (
          <div
            role="progressbar"
            aria-label="Model download"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={view.percent}
            className="h-1 w-full overflow-hidden rounded-full bg-[var(--color-bg-2)]"
          >
            <div
              className="h-full rounded-full bg-[var(--color-accent)] transition-[width] duration-[var(--t-base)] ease-[var(--ease-default)]"
              style={{ width: `${view.percent}%` }}
            />
          </div>
        )}
        {model.error && (
          <p role="alert" className="text-secondary text-[var(--color-err)]">
            {model.error}
          </p>
        )}
      </div>

      <div className={`${card} space-y-3`}>
        <Field
          label="Local model folder"
          hint="A folder holding vertebrae-q4_k_m.gguf, heads.safetensors and heads_manifest.json. Its files are checked and used instead of the download."
        >
          {(id) => (
            <div className="flex gap-2">
              <Input
                id={id}
                aria-describedby={`${id}-hint`}
                className="font-mono"
                value={folder}
                placeholder="/path/to/vertebrae"
                disabled={!can("choose_path")}
                onChange={(event) => setDraft(event.target.value)}
              />
              <Button
                disabled={!can("choose_path")}
                onClick={() => void browse()}
              >
                Choose…
              </Button>
            </div>
          )}
        </Field>
        <div className="flex flex-wrap gap-2">
          <Button
            disabled={!can("choose_path") || !chosen}
            onClick={() => void applyFolder(chosen)}
          >
            {chosen === savedFolder ? "Check folder again" : "Use folder"}
          </Button>
          {savedFolder && (
            <Button
              variant="ghost"
              disabled={!can("choose_path")}
              onClick={() => void applyFolder(null)}
            >
              Use the download instead
            </Button>
          )}
        </div>
      </div>
    </section>
  );
}
