import type { ReactNode } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import type { ParakeetDetails } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { card } from "../../components/settings/settingsStyles";
import { formatSize } from "../../components/settings/vertebraeModel/vertebraeModel";
import { openExternalUrl } from "../../utils/openExternalUrl";
import { KeyValueGrid } from "../settings/SettingsPrimitives";
import { ParakeetInstall } from "./ParakeetInstall";
import { useParakeetModel } from "./useParakeetModel";

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-8 space-y-4" aria-label={title}>
      <h2 className="font-serif text-2xl">{title}</h2>
      {children}
    </section>
  );
}

function ExternalLink({ url, children }: { url: string; children: ReactNode }) {
  return (
    <a
      href={url}
      className="text-content text-[var(--color-accent)] underline underline-offset-2"
      onClick={(event) => {
        event.preventDefault();
        openExternalUrl(url);
      }}
    >
      {children}
    </a>
  );
}

function ModelSection({ details }: { details: ParakeetDetails }) {
  return (
    <Section title="Model">
      <div className={`${card} space-y-5`}>
        <KeyValueGrid
          className="grid gap-5 sm:grid-cols-2"
          items={[
            { label: "Model", value: details.name },
            { label: "Version", value: details.version },
            { label: "Download size", value: formatSize(details.download_bytes), mono: true },
            { label: "Size on disk", value: formatSize(details.disk_bytes), mono: true },
            { label: "Source", value: details.source, breakAll: true },
            { label: "Revision", value: details.terms.revision, mono: true, breakAll: true },
            { label: "Attribution", value: details.attribution },
            { label: "Processing", value: "On this computer. Your audio is never uploaded." },
          ]}
        />
        <ExternalLink url={details.source_url}>View the model files</ExternalLink>
      </div>
    </Section>
  );
}

function LicenseSection({ details }: { details: ParakeetDetails }) {
  return (
    <Section title="License">
      <p className="text-content text-[var(--color-fg-soft)]">{details.license_name}</p>
      {/* Focusable, so the keyboard can scroll it. */}
      <div
        role="region"
        aria-label="License terms"
        tabIndex={0}
        className={`${card} max-h-80 overflow-y-auto whitespace-pre-wrap break-words text-content leading-6`}
      >
        {details.license_text}
      </div>
      <ExternalLink url={details.license_url}>Read this license at its source</ExternalLink>
    </Section>
  );
}

/** Back to where the page was opened from; Settings when that is unknown. */
function useLeave() {
  const navigate = useNavigate();
  const { key } = useLocation();
  return () => {
    void (key === "default" ? navigate("/settings") : navigate(-1));
  };
}

/** Review the speech model and its license, then download it. */
export function ParakeetPage() {
  const model = useParakeetModel();
  const leave = useLeave();
  const { details, snapshot } = model;

  return (
    <main className="h-full overflow-y-auto" data-testid="parakeet-page">
      <div className="mx-auto max-w-4xl px-6 py-8 lg:px-12 lg:py-10">
        <header className="flex items-start justify-between gap-4 border-b border-[var(--color-line)] pb-7">
          <div className="max-w-2xl">
            <h1 className="font-serif text-4xl text-[var(--color-fg)]">Set up dictation</h1>
            <p className="mt-3 text-content leading-7 text-[var(--color-fg-soft)]">
              Dictation turns speech into text you can edit before you send it. It needs a speech
              model on this computer. You can keep typing without it.
            </p>
          </div>
          <Button variant="ghost" onClick={leave}>Back</Button>
        </header>
        {details && snapshot ? (
          <>
            <ModelSection details={details} />
            <LicenseSection details={details} />
            <Section title="Download">
              <ParakeetInstall
                details={details}
                snapshot={snapshot}
                busy={model.busy}
                error={model.error}
                onDownload={(agreed) => { void model.download(details, agreed); }}
                onCancel={() => { void model.cancel(); }}
                onDecline={leave}
              />
            </Section>
          </>
        ) : (
          <p className={`${card} mt-8 text-content`} role={model.error ? "alert" : "status"}>
            {model.error ?? "Loading the speech model…"}
          </p>
        )}
      </div>
    </main>
  );
}
