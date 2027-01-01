import { Modal } from "../../components/molecules/Modal";
import type { LocalBackendUpdateInfo } from "../../stores/localBackendUpdateStore";
import { DialogFooter, KeyValueGrid } from "./SettingsPrimitives";
import { backendImageTimestamp, channelLabel, imageDigest } from "./updateHelpers";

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
