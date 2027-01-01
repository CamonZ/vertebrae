import type { UpdateProgress, UpdateStatus } from "../bindings";

export const OFFER = {
  version: "0.4.0",
  build: "bbbbbbb",
  download_bytes: 90_000_000,
};

/** What the daemon of a current installation answers, changed by `patch`. */
export function updateStatus(patch: Partial<UpdateStatus> = {}): UpdateStatus {
  return {
    version: "0.3.0",
    build: "aaaaaaa",
    disabled: null,
    available: null,
    check_error: null,
    progress: { state: "none" },
    ...patch,
  };
}

const version = OFFER.version;
const reason = "the disk is full";

/** Every state of an update. */
export const EVERY_PROGRESS: UpdateProgress[] = [
  { state: "none" },
  { state: "downloading", version, received_bytes: 1, total_bytes: 4 },
  { state: "waiting", version, reason: "workflow_step" },
  { state: "waiting", version, reason: "chat" },
  { state: "waiting", version, reason: "open_app" },
  { state: "installing", version },
  { state: "installed", version },
  { state: "failed", version, reason },
  { state: "rolled_back", version, reason },
  { state: "held", version, reason },
];
