import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type {
  AssetInstall,
  ComponentStatus,
  DaemonEnrollment,
  EnrollmentCheck,
  InstallationStatus,
  LocalChatHarnessCatalog,
  LocalChatHarnessInfo,
  LocalChatHarnessKind,
  LocalDaemonStatus,
  MachineAssets,
  SacrumConfigStatus,
  ServiceState,
} from "../bindings";
import {
  daemonBlocker,
  daemonName,
  focusRow,
  machineReadiness,
  missingTools,
  registrationTarget,
  registrationWith,
  serviceTarget,
  ROW_ORDER,
  rowState,
  type MachineSnapshot,
  type Probe,
} from "./machineChecklist";
import { rowSummary } from "./rowSummary";

type TC = hegel.TestCase;

function drawProbe<T>(tc: TC, data: () => T): Probe<T> {
  const status = tc.draw(gs.sampledFrom(["pending", "error", "ok"] as const));
  if (status === "pending") return { status };
  if (status === "error") return { status, message: "probe failed" };

  return { status, data: data() };
}

function drawComponent(tc: TC): ComponentStatus {
  return {
    installed_at_symlink: tc.draw(gs.booleans()),
    on_path: tc.draw(gs.booleans()),
    needs_refresh: tc.draw(gs.booleans()),
    symlink_path: "/home/user/.local/bin/tool",
  };
}

const SERVICE_STATES: ServiceState[] = [{ kind: "not_loaded" }, { kind: "loaded", last_exit_status: 0 }, { kind: "running", pid: 4242 }];

function drawInstallation(tc: TC): InstallationStatus {
  return {
    cli: drawComponent(tc),
    daemon: drawComponent(tc),
    gate: drawComponent(tc),
    scorer: drawComponent(tc),
    service: tc.draw(gs.sampledFrom(SERVICE_STATES)),
  };
}

function drawBackend(tc: TC): SacrumConfigStatus {
  return {
    config_path: "/home/user/.config/vertebrae/config.toml",
    config_exists: tc.draw(gs.booleans()),
    has_token: tc.draw(gs.booleans()),
    url: tc.draw(gs.sampledFrom(["", "  ", BACKEND_URL])),
  };
}

function harness(kind: LocalChatHarnessKind, available: boolean): LocalChatHarnessInfo {
  return {
    harness: kind, label: kind, available, unavailable_reason: available ? null : `${kind} missing`,
    default_model_id: null, models: [], default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true,
  };
}

function drawCatalog(tc: TC): LocalChatHarnessCatalog {
  const kinds = (["claude", "codex", "acp"] as const).filter(() => tc.draw(gs.booleans()));

  return {
    default_harness: "claude",
    default_provider: "anthropic",
    providers: [],
    harnesses: kinds.map((kind) => harness(kind, tc.draw(gs.booleans()))),
  };
}

function drawAsset(tc: TC): AssetInstall {
  return tc.draw(gs.booleans())
    ? { state: "installed", path: "/home/user/skills", files: tc.draw(gs.integers({ minValue: 0, maxValue: 50 })) }
    : { state: "failed", message: "permission denied" };
}

function drawAssets(tc: TC): MachineAssets {
  return { skills: drawAsset(tc), agent_context: drawAsset(tc) };
}

const BACKEND_URL = "http://localhost:4000";
const ENDPOINTS = [BACKEND_URL, `${BACKEND_URL}/`, "https://sacrum.example.com"];

function drawEnrollment(tc: TC): DaemonEnrollment {
  const daemon_id = "6b3f1c2e-0000-4000-8000-000000000001";
  const endpoint = tc.draw(gs.sampledFrom(ENDPOINTS));

  switch (tc.draw(gs.sampledFrom(["not_enrolled", "enrolled", "retired", "legacy"] as const))) {
    case "not_enrolled": return { state: "not_enrolled" };
    case "enrolled": return { state: "enrolled", daemon_id, endpoint };
    case "retired": return { state: "retired", daemon_id, endpoint };
    case "legacy": return { state: "legacy", daemon_id, endpoint };
  }
}

const CHECKS: EnrollmentCheck[] = [
  { result: "unverified" },
  { result: "other_account" },
  { result: "other_location" },
  { result: "unlinked", registered_name: "studio 2", can_link: true },
  { result: "unlinked", registered_name: "studio 2", can_link: false },
  { result: "verified", registered_name: "studio 2" },
];

function drawDaemon(tc: TC): LocalDaemonStatus {
  return { enrollment: drawEnrollment(tc), check: tc.draw(gs.sampledFrom(CHECKS)), computer_name: "studio" };
}

function drawSnapshot(tc: TC): MachineSnapshot {
  return {
    tools: drawProbe(tc, () => drawInstallation(tc)),
    agents: drawProbe(tc, () => drawCatalog(tc)),
    backend: drawProbe(tc, () => drawBackend(tc)),
    daemon: drawProbe(tc, () => drawDaemon(tc)),
    assets: drawProbe(tc, () => drawAssets(tc)),
  };
}

const found = (component: ComponentStatus) =>
  (component.installed_at_symlink || component.on_path) && !component.needs_refresh;

function expectedToolsOk(tools: MachineSnapshot["tools"]) {
  if (tools.status !== "ok") return tools.status === "error";

  return found(tools.data.cli) && found(tools.data.daemon) && found(tools.data.gate);
}

function expectedBackendOk(backend: MachineSnapshot["backend"]) {
  if (backend.status !== "ok") return false;

  return backend.data.config_exists && backend.data.has_token && backend.data.url.trim() !== "";
}

function expectedDaemonOk(daemon: MachineSnapshot["daemon"]) {
  if (daemon.status !== "ok") return daemon.status === "error";

  const { enrollment, check } = daemon.data;
  return enrollment.state === "enrolled"
    && enrollment.endpoint.startsWith(BACKEND_URL)
    && !check.result.startsWith("other_");
}

function expectedReadiness({ tools, backend, daemon }: MachineSnapshot) {
  if (tools.status === "pending" || backend.status === "pending") return "checking";
  if (!expectedToolsOk(tools) || !expectedBackendOk(backend)) return "needs_setup";
  if (daemon.status === "pending") return "checking";

  return expectedDaemonOk(daemon) ? "ready" : "needs_setup";
}

describe("machine setup readiness", () => {
  test("matches the reference rules for every combination of probes", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);

      expect(machineReadiness(snapshot)).toBe(expectedReadiness(snapshot));
    }, { testCases: 300 });
  });

  test("ignores agents, skills and the optional scorer", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const tools = snapshot.tools.status === "ok"
        ? {
            status: "ok" as const,
            data: {
              ...snapshot.tools.data,
              scorer: drawComponent(tc),
            },
          }
        : snapshot.tools;
      const variant: MachineSnapshot = {
        ...snapshot,
        tools,
        agents: drawProbe(tc, () => drawCatalog(tc)),
        assets: drawProbe(tc, () => drawAssets(tc)),
      };

      expect(machineReadiness(variant)).toBe(machineReadiness(snapshot));
    }, { testCases: 300 });
  });

  test("never reports ready while a required row needs setup", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const tools = rowState(snapshot, "tools");
      const backend = rowState(snapshot, "backend");
      const daemon = rowState(snapshot, "daemon");

      if (machineReadiness(snapshot) === "ready") {
        expect(backend).toBe("ready");
        expect(["ready", "error"]).toContain(tools);
        expect(["ready", "error"]).toContain(daemon);
      }
    }, { testCases: 300 });
  });
});

describe("machine setup rows", () => {
  test("the agents row is ready exactly when Claude or Codex is available", () => {
    hegel.test((tc) => {
      const catalog = drawCatalog(tc);
      const snapshot: MachineSnapshot = { ...drawSnapshot(tc), agents: { status: "ok", data: catalog } };
      const usable = catalog.harnesses.some((info) => info.harness !== "acp" && info.available);

      expect(rowState(snapshot, "agents")).toBe(usable ? "ready" : "missing");
    }, { testCases: 200 });
  });

  test("the skills row fails when either install failed", () => {
    hegel.test((tc) => {
      const assets = drawAssets(tc);
      const snapshot: MachineSnapshot = { ...drawSnapshot(tc), assets: { status: "ok", data: assets } };
      const installed = assets.skills.state === "installed" && assets.agent_context.state === "installed";

      expect(rowState(snapshot, "assets")).toBe(installed ? "ready" : "error");
    }, { testCases: 200 });
  });

  test("the tools summary names the managed directory only when every required tool lives there", () => {
    hegel.test((tc) => {
      const installation = drawInstallation(tc);
      const snapshot: MachineSnapshot = { ...drawSnapshot(tc), tools: { status: "ok", data: installation } };
      const required = [installation.cli, installation.daemon, installation.gate];
      const summary = rowSummary(snapshot, "tools", { status: "pending" }) ?? "";

      if (!required.every(found)) {
        expect(summary).toMatch(/not installed$/);
      } else if (required.every((component) => component.installed_at_symlink)) {
        expect(summary).toMatch(/ in ~\/\.local\/bin$/);
      } else {
        expect(summary).toMatch(/ on your PATH$/);
      }
    }, { testCases: 300 });
  });
});

describe("the daemon row", () => {
  test("is ready only when the configured backend confirmed the account's daemon, whatever its trailing slash", () => {
    hegel.test((tc) => {
      const daemon = drawDaemon(tc);
      const backendUrl = tc.draw(gs.sampledFrom(ENDPOINTS));
      const { enrollment, check } = daemon;
      const snapshot: MachineSnapshot = {
        ...drawSnapshot(tc),
        tools: { status: "pending" },
        backend: { status: "ok", data: { config_path: "", config_exists: true, has_token: true, url: backendUrl } },
        daemon: { status: "ok", data: daemon },
      };
      const sameBackend = enrollment.state === "enrolled"
        && enrollment.endpoint.replace(/\/$/, "") === backendUrl.replace(/\/$/, "");

      expect(rowState(snapshot, "daemon") === "ready").toBe(sameBackend && "registered_name" in check);
      if (enrollment.state === "enrolled") {
        expect(registrationWith(daemon, backendUrl)).toBe(sameBackend ? check.result : "other_backend");
      }
    }, { testCases: 300 });
  });

  test("waits on vtb-daemon and a connected backend before offering registration", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const blocker = daemonBlocker(snapshot);
      const { tools, backend } = snapshot;
      const toolMissing = tools.status === "ok" && !found(tools.data.daemon);
      const backendMissing = backend.status === "error" || (backend.status === "ok" && !expectedBackendOk(backend));

      expect(blocker).toBe(toolMissing ? "tool" : backendMissing ? "backend" : null);
      if (blocker) expect(rowState(snapshot, "daemon")).toBe("waiting");
    }, { testCases: 300 });
  });

  test("the summary tells a waiting row from an unregistered or registered one", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const summary = rowSummary(snapshot, "daemon", { status: "pending" });
      const blocker = daemonBlocker(snapshot);
      const state = rowState(snapshot, "daemon");

      if (blocker === "tool") expect(summary).toBe("Waits for vtb-daemon");
      if (blocker === "backend") expect(summary).toBe("Waits for the backend");
      const name = snapshot.daemon.status === "ok" ? daemonName(snapshot.daemon.data) : "";
      if (state === "ready") expect(summary?.split(" · ")[0]).toBe(name);
      if (state === "missing") expect(summary).not.toMatch(/^studio/);
    }, { testCases: 300 });
  });

  test("registers automatically exactly when the row needs setup", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const target = registrationTarget(snapshot);

      expect(target !== null).toBe(rowState(snapshot, "daemon") === "missing");
      if (target !== null && snapshot.backend.status === "ok") expect(target).toBe(snapshot.backend.data.url);
    }, { testCases: 300 });
  });
});

describe("progressive disclosure", () => {
  test("opens only the first row that needs the user, in checklist order", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const focus = focusRow(snapshot);
      const needing = ROW_ORDER.filter((row) => row !== "assets" && rowState(snapshot, row) === "missing");

      expect(focus).toBe(needing[0] ?? null);
    }, { testCases: 300 });
  });
});

describe("automatic steps", () => {
  test("installs exactly the tools that are neither installed nor on PATH, the optional scorer included", () => {
    hegel.test((tc) => {
      const installation = drawInstallation(tc);
      const expected = (["cli", "daemon", "gate", "scorer"] as const).filter((tool) => !found(installation[tool]));

      expect(missingTools(installation)).toEqual(expected);
    }, { testCases: 200 });
  });

  test("starts the login service only for an enrollment not known to be another's, even while it is unconfirmed", () => {
    hegel.test((tc) => {
      const snapshot = drawSnapshot(tc);
      const { tools, daemon } = snapshot;
      const notLoaded = tools.status === "ok" && tools.data.service.kind === "not_loaded";
      const registered = ["ready", "error"].includes(rowState(snapshot, "daemon")) && daemon.status === "ok";

      expect(serviceTarget(snapshot) !== null).toBe(notLoaded && registered);
      if (serviceTarget(snapshot) !== null) expect(registrationTarget(snapshot)).toBeNull();
    }, { testCases: 300 });
  });
});
