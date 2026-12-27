import { Modal } from "../../components/molecules/Modal";
import { GUI_UPDATE_CHANNEL, type GuiUpdateInfo, type LocalBackendUpdateInfo } from "../../stores/guiUpdateStore";
import { DialogFooter, KeyValueGrid } from "./SettingsPrimitives";
import { backendImageTimestamp, channelLabel, imageDigest, NOT_PROVIDED } from "./updateHelpers";

export function AdoptLocalBackendDialog({ message, onConfirm, onClose }: {
  message: string | null; onConfirm: () => void; onClose: () => void;
}) {
  return (
    <Modal open onClose={onClose} title="Confirm local backend adoption" variant="sheet" className="max-w-[calc(100vw-2rem)]">
      <div className="space-y-5">
        <p className="text-content leading-6 text-[var(--color-fg-soft)]">
          This is an explicit adoption of the existing backend. Vertebrae will preserve the PostgreSQL 17 volume,
          database account, and configured API token. It may reconcile the Docker container, but it will not
          initialize a project, reseed data, or replace/delete the volume.
        </p>
        {message && (
          <p className="rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 text-content leading-6 text-[var(--color-fg-soft)]">
            {message}
          </p>
        )}
        <DialogFooter
          onCancel={onClose} onConfirm={onConfirm}
          cancelTestId="settings-adopt-local-backend-cancel" confirmTestId="settings-adopt-local-backend-confirm" confirmLabel="Confirm adoption"
        />
      </div>
    </Modal>
  );
}

export function ReviewLocalBackendUpdateDialog({ update, onApprove, onClose }: {
  update: LocalBackendUpdateInfo; onApprove: (u: LocalBackendUpdateInfo) => void; onClose: () => void;
}) {
  return (
    <Modal open onClose={onClose} title="Review local backend update" variant="sheet" className="max-w-[calc(100vw-2rem)]">
      <div className="space-y-5">
        <p className="text-content leading-6 text-[var(--color-fg-soft)]">
          Review the verified local backend release before approving it. No Docker image will be downloaded or restarted until you approve.
        </p>
        <KeyValueGrid
          className="grid gap-3 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2"
          items={[
            { label: "Channel", value: channelLabel(update.channel) },
            { label: "Target version", value: update.version, mono: true },
            { label: "Build", value: update.build, mono: true },
            { label: "Image digest", value: imageDigest(update.imageRef), mono: true },
            { label: "Published", value: backendImageTimestamp(update.generatedAt), mono: true },
          ]}
        />
        <DialogFooter
          onCancel={onClose} onConfirm={() => { onApprove(update); onClose(); }}
          cancelTestId="settings-review-local-backend-update-cancel" confirmTestId="settings-review-local-backend-update-approve" confirmLabel="Approve backend update"
        />
      </div>
    </Modal>
  );
}

function hasComponentsMetadata(components: GuiUpdateInfo["components"]): boolean {
  if (!components) return false;
  return Array.isArray(components) ? components.length > 0 : Object.keys(components).length > 0;
}

function buildPreflightRows(update: GuiUpdateInfo) {
  const v = update.verification ?? {};
  const manifest = v.componentManifest ?? (hasComponentsMetadata(update.components) ? "Available" : "Not available");
  return [
    { label: "Signature", value: v.signature ?? "Verified by signed updater metadata", ok: true },
    { label: "Preflight", value: v.preflight ?? "Ready for review", ok: true },
    { label: "Compatibility", value: v.compatibility ?? NOT_PROVIDED, ok: false },
    { label: "Component metadata", value: manifest, ok: false },
  ];
}

export function ReviewUpdateDialog({ update, stale, onApprove, onClose }: {
  update: GuiUpdateInfo; stale: boolean; onApprove?: (u: GuiUpdateInfo) => void; onClose: () => void;
}) {
  return (
    <Modal open onClose={onClose} title="Review update" variant="sheet" className="max-w-[calc(100vw-2rem)]">
      <div className="space-y-5">
        <div>
          <p className="text-content leading-6 text-[var(--color-fg-soft)]">
            Review the verified release before continuing. Approving will download, verify, and install the release, restart the managed daemon if needed, and restart Vertebrae.
          </p>
          <p
            className="mt-3 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]"
            data-testid="settings-update-interruption-warning"
            role="note"
          >
            Running chats and workflow steps may be interrupted during update and restart. Stop any work you want to preserve before continuing. Saved workspace tabs and unsent drafts will be flushed before restart.
          </p>
          {stale && (
            <p className="mt-3 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]" data-testid="settings-review-stale" role="status">
              The last check failed. These details are from the last verified release and may need to be checked again before applying.
            </p>
          )}
        </div>
        <KeyValueGrid
          className="grid gap-3 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2"
          items={[
            { label: "Current version", value: update.currentVersion, mono: true },
            { label: "Target version", value: update.version, mono: true },
            { label: "Channel", value: update.channel ?? GUI_UPDATE_CHANNEL },
            { label: "Build", value: update.build ?? NOT_PROVIDED, mono: true },
          ]}
        />
        <section className="border-t border-[var(--color-line)] pt-5" aria-labelledby="settings-update-preflight-heading">
          <h3 id="settings-update-preflight-heading" className="t-label text-[var(--color-fg-mute)]">Preflight and verification</h3>
          <dl className="mt-3 divide-y divide-[var(--color-line)] rounded-[var(--radius-md)] border border-[var(--color-line)]">
            {buildPreflightRows(update).map((row) => (
              <div key={row.label} className="flex items-center justify-between gap-4 px-4 py-3">
                <dt className="text-content text-[var(--color-fg-soft)]">{row.label}</dt>
                <dd className={`text-right text-content ${row.ok ? "text-[var(--color-ok)]" : "text-[var(--color-fg)]"}`}>{row.value}</dd>
              </div>
            ))}
          </dl>
        </section>
        <DialogFooter
          onCancel={onClose} onConfirm={() => { onApprove?.(update); onClose(); }}
          cancelTestId="settings-review-update-cancel" confirmTestId="settings-review-update-approve" confirmLabel="Update and Restart"
        />
      </div>
    </Modal>
  );
}
