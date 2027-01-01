import { create } from "zustand";
import type { LocalBackendProgressStage } from "../bindings";

export type BackendUpdateChannel = "master" | "release";

export interface LocalBackendUpdateInfo {
  channel: BackendUpdateChannel;
  currentImageRef: string;
  currentImageCreatedAt: string | null;
  version: string;
  build: string;
  imageRef: string;
  generatedAt: string | null;
}

export interface LocalBackendUpdateResult {
  channel: string;
  version: string;
  build: string;
  imageRef: string;
  image_ref?: string;
  generatedAt?: string | null;
  generated_at?: string | null;
}

export interface LocalBackendUpdateDiagnostic {
  code: string;
  retryable: boolean;
  message: string;
}

export type BackendManagement =
  | "managed_local"
  | "adoptable_legacy"
  | "adoption_recovery_required"
  | "external"
  | "not_configured";

export type LocalBackendUpdateApplyState =
  | { status: "idle" }
  | { status: "applying" }
  | { status: "success"; result: LocalBackendUpdateResult }
  | { status: "error"; message: string };

export type LocalBackendAdoptionState =
  | { status: "idle" }
  | {
      status: "adopting";
      stage?: LocalBackendProgressStage;
      message?: string;
    }
  | { status: "success"; message: string }
  | { status: "error"; message: string; retryable: boolean };

export interface LocalBackendUpdateState {
  management: BackendManagement;
  configured: boolean;
  channel: BackendUpdateChannel | null;
  currentVersion: string | null;
  currentBuild: string | null;
  currentImageRef: string | null;
  currentImageCreatedAt: string | null;
  update: LocalBackendUpdateInfo | null;
  adoptionMessage: string | null;
  diagnostic: LocalBackendUpdateDiagnostic | null;
  error: string | null;
  checking: boolean;
  apply: LocalBackendUpdateApplyState;
  adoption: LocalBackendAdoptionState;
}

export const initialLocalBackendUpdateState: LocalBackendUpdateState = {
  management: "not_configured",
  configured: false,
  channel: null,
  currentVersion: null,
  currentBuild: null,
  currentImageRef: null,
  currentImageCreatedAt: null,
  update: null,
  adoptionMessage: null,
  diagnostic: null,
  error: null,
  checking: false,
  apply: { status: "idle" },
  adoption: { status: "idle" },
};

export const useLocalBackendUpdateStore = create<LocalBackendUpdateState>()(
  () => initialLocalBackendUpdateState
);

export function resetLocalBackendUpdateState(): void {
  useLocalBackendUpdateStore.setState(initialLocalBackendUpdateState, true);
}
