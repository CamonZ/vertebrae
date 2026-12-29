import type { CommandError, ParakeetDetails, ParakeetModelSnapshot, ParakeetStatus, ParakeetTerms, Result } from "../bindings";

const SIZE = 671_607_391;

export const parakeetDetails: ParakeetDetails = {
  name: "Parakeet TDT 0.6B",
  version: "v3 (int8)",
  source: "Hugging Face · example/parakeet",
  source_url: "https://huggingface.co/example/parakeet/tree/rev-1",
  attribution: "Parakeet TDT 0.6B v3 by NVIDIA",
  download_bytes: SIZE,
  disk_bytes: SIZE,
  license_name: "Creative Commons Attribution 4.0 International (CC BY 4.0)",
  license_url: "https://creativecommons.org/licenses/by/4.0/legalcode.en",
  license_text: "Attribution 4.0 International\n\nSection 1 -- Definitions.",
  terms: { revision: "rev-1", license_digest: "digest-1" },
};

const ok = <T,>(data: T): Result<T, CommandError> => ({ status: "ok", data });

/** The native side in memory: the license decision and a scripted installer. */
export class FakeParakeet {
  status: ParakeetStatus = { state: "not_installed" };
  accepted: ParakeetTerms | null = null;
  /** Every native call that changes something, in order. */
  calls: string[] = [];
  private listeners = new Set<(event: { payload: ParakeetModelSnapshot }) => void>();

  snapshot(): ParakeetModelSnapshot {
    const { state } = this.status;
    const offersDownload = state === "not_installed" || state === "failed";
    const running = state === "downloading" || state === "verifying";
    return {
      status: this.status,
      license_accepted: this.accepted !== null,
      actions: offersDownload ? ["download"] : running ? ["cancel"] : [],
    };
  }

  become(status: ParakeetStatus) {
    this.status = status;
    this.listeners.forEach((listener) => { listener({ payload: this.snapshot() }); });
  }

  progress(percent: number) {
    this.become({ state: "downloading", downloaded_bytes: (SIZE * percent) / 100, total_bytes: SIZE });
  }

  readonly commands = {
    getParakeetDetails: () => Promise.resolve(ok(parakeetDetails)),
    getParakeetModel: () => Promise.resolve(ok(this.snapshot())),
    acceptParakeetLicense: (terms: ParakeetTerms) => {
      this.calls.push("accept");
      this.accepted = terms;
      this.become(this.status);
      return Promise.resolve(ok(null));
    },
    downloadParakeetModel: (terms: ParakeetTerms): Promise<Result<null, CommandError>> => {
      this.calls.push("download");
      if (this.accepted?.revision !== terms.revision) {
        return Promise.resolve({ status: "error", error: { message: "Accept the model license before downloading" } });
      }
      this.progress(0);
      return Promise.resolve(ok(null));
    },
    cancelParakeetModelDownload: () => {
      this.calls.push("cancel");
      this.become({ state: "not_installed" });
      return Promise.resolve(ok(null));
    },
  };

  readonly events = {
    parakeetModelSnapshot: {
      listen: (listener: (event: { payload: ParakeetModelSnapshot }) => void) => {
        this.listeners.add(listener);
        return Promise.resolve(() => { this.listeners.delete(listener); });
      },
    },
  };
}
