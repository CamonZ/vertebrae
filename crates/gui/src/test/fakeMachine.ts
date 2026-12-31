import type {
  AssetInstall,
  ComponentStatus,
  EnrollmentCheck,
  InstallationStatus,
  InstallSelection,
  LocalBackendProgressEvent,
  LocalBackendRuntimeOption,
  LocalChatHarnessCatalog,
  LocalChatHarnessInfo,
  LocalDaemonStatus,
  RuntimeKind,
  SacrumConfigStatus,
} from "../bindings";
import type { ToolKey } from "../machineSetup/machineChecklist";

type Listener = (event: { payload: LocalBackendProgressEvent }) => void;

const ok = <T>(data: T) => Promise.resolve({ status: "ok" as const, data });
const fail = (message: string) => Promise.resolve({ status: "error" as const, error: { message } });

const TOOL_PATHS: Record<ToolKey, string> = {
  cli: "/Users/dev/.local/bin/vtb",
  daemon: "/Users/dev/.local/bin/vtb-daemon",
  gate: "/Users/dev/.local/bin/vtb-gate",
  scorer: "/Users/dev/.local/bin/vtb-scorer",
};

function component(tool: ToolKey, installed: boolean, needsRefresh = false): ComponentStatus {
  return { installed_at_symlink: installed, on_path: installed, needs_refresh: needsRefresh, symlink_path: TOOL_PATHS[tool] };
}

function harness(kind: "claude" | "codex", available: boolean): LocalChatHarnessInfo {
  return {
    harness: kind,
    label: kind === "claude" ? "Claude" : "Codex",
    available,
    unavailable_reason: available ? null : `${kind} was not found on PATH`,
    default_model_id: null,
    models: [],
    default_reasoning_effort: null,
    reasoning_efforts: [],
    supports_resume: true,
  };
}

export interface FakeMachineState {
  tools: Record<ToolKey, boolean>;
  staleTools: boolean;
  installError?: string;
  agents: { claude: boolean; codex: boolean };
  backend: { url: string; token: boolean; account?: string | undefined; offline?: boolean };
  runtimes: Record<RuntimeKind, boolean>;
  savedRuntime: RuntimeKind | null;
  assetsFail: boolean;
  daemon: {
    endpoint: string | null;
    registrationError: string | null;
    statusError?: string;
    takenName?: boolean;
    account?: string | undefined;
    unlinked?: boolean;
    backendLinks?: boolean;
  };
  service: { loaded: boolean; worktree?: boolean; error?: string };
}

const COMPUTER_NAME = "Dev's MacBook Pro";
export const FAKE_DAEMON_ID = "6b3f1c2e-5d4a-4f60-9c1e-2a7b8d9e0f11";

export function cleanMachine(): FakeMachineState {
  return {
    tools: { cli: false, daemon: false, gate: false, scorer: false },
    staleTools: false,
    agents: { claude: false, codex: false },
    backend: { url: "http://localhost:4000", token: false },
    runtimes: { docker: true, podman: false },
    savedRuntime: null,
    assetsFail: false,
    daemon: { endpoint: null, registrationError: null },
    service: { loaded: false },
  };
}

export function readyMachine(): FakeMachineState {
  return {
    ...cleanMachine(),
    tools: { cli: true, daemon: true, gate: true, scorer: false },
    agents: { claude: true, codex: true },
    backend: { url: "http://localhost:4000", token: true },
    daemon: { endpoint: "http://localhost:4000", registrationError: null },
    service: { loaded: true },
  };
}

export function createFakeMachine(state: FakeMachineState) {
  const listeners = new Set<Listener>();
  const installCalls: InstallSelection[] = [];
  let registerCalls = 0;
  let statusCalls = 0;
  let daemonStatusHeld: Promise<void> = Promise.resolve();
  let serviceCalls = 0;
  let finishLocalSetup: (() => void) | null = null;

  const installation = (): InstallationStatus => ({
    cli: component("cli", state.tools.cli, state.staleTools),
    daemon: component("daemon", state.tools.daemon, state.staleTools),
    gate: component("gate", state.tools.gate, state.staleTools),
    scorer: component("scorer", state.tools.scorer),
    service: state.service.loaded ? { kind: "running", pid: 4242 } : { kind: state.service.worktree ? "worktree_stopped" : "not_loaded" },
  });

  const backend = (): SacrumConfigStatus => ({
    config_path: "/Users/dev/Library/Application Support/Vertebrae/config.toml",
    config_exists: state.backend.token,
    url: state.backend.url,
    has_token: state.backend.token,
  });

  const catalog = (): LocalChatHarnessCatalog => ({
    default_harness: "claude",
    default_provider: "anthropic",
    providers: [],
    harnesses: [harness("claude", state.agents.claude), harness("codex", state.agents.codex)],
  });

  const asset = (path: string, files: number): AssetInstall =>
    state.assetsFail ? { state: "failed", message: "Permission denied" } : { state: "installed", path, files };

  const assets = () => ({
    skills: asset("/Users/dev/Library/Application Support/Vertebrae/skills", 27),
    agent_context: asset("/Users/dev/Library/Application Support/Vertebrae/agent-context", 41),
  });

  const runtimeOptions = (): LocalBackendRuntimeOption[] => (["docker", "podman"] as const).map((runtime) => ({
    runtime,
    installed: state.runtimes[runtime],
    diagnostic: state.runtimes[runtime] ? null : `${runtime} is not installed. Install it and its Compose provider.`,
  }));

  const registeredName = () => state.daemon.takenName ? `${COMPUTER_NAME} 2` : COMPUTER_NAME;

  const check = (): EnrollmentCheck => {
    if (!state.daemon.endpoint || state.backend.offline) return { result: "unverified" };
    if (state.daemon.account !== state.backend.account) return { result: "other_account" };

    const registered_name = registeredName();
    return state.daemon.unlinked
      ? { result: "unlinked", registered_name, can_link: state.daemon.backendLinks ?? true }
      : { result: "verified", registered_name };
  };

  const daemon = (): LocalDaemonStatus => ({
    enrollment: state.daemon.endpoint
      ? { state: "enrolled", daemon_id: FAKE_DAEMON_ID, endpoint: state.daemon.endpoint }
      : { state: "not_enrolled" },
    check: check(),
    computer_name: COMPUTER_NAME,
  });

  const emit = (payload: LocalBackendProgressEvent) => { listeners.forEach((listener) => { listener({ payload }); }); };

  const commands = {
    installationStatus: () => ok(installation()),
    installComponents: (selection: InstallSelection) => {
      installCalls.push(selection);
      if (state.installError) return fail(state.installError);
      (Object.keys(selection) as ToolKey[]).forEach((tool) => { if (selection[tool]) state.tools[tool] = true; });
      if (selection.daemon) state.service.loaded = true;
      return ok(installation());
    },
    getSupportedLocalChatHarnesses: () => ok(catalog()),
    sacrumConfigStatus: () => ok(backend()),
    saveSacrumSettings: (url: string, token: string) => {
      state.backend = { url, token: state.backend.token || token !== "", account: token || state.backend.account };
      return ok(backend());
    },
    localBackendRuntimes: () => ok({ saved_runtime: state.savedRuntime, options: runtimeOptions() }),
    setupLocalBackend: (_adopt: boolean, runtime: RuntimeKind | null) => {
      if (!runtime || !state.runtimes[runtime]) return fail(`${String(runtime)} is not installed`);

      return new Promise((resolve) => {
        finishLocalSetup = () => {
          state.savedRuntime = runtime;
          state.backend = { url: "http://127.0.0.1:4400", token: true };
          resolve({ status: "ok", data: { status: "ready", backend_url: "http://127.0.0.1:4400", adoption_message: null } });
        };
      });
    },
    localDaemonStatus: async () => {
      statusCalls += 1;
      await daemonStatusHeld;
      return state.daemon.statusError ? fail(state.daemon.statusError) : ok(daemon());
    },
    registerLocalDaemon: () => {
      registerCalls += 1;
      if (state.daemon.registrationError) return fail(state.daemon.registrationError);

      state.daemon.endpoint = state.backend.url;
      state.daemon.account = state.backend.account;
      state.daemon.unlinked = false;
      return ok(daemon());
    },
    startLocalDaemonService: () => {
      serviceCalls += 1;
      if (state.service.error) return fail(state.service.error);

      state.service.loaded = true;
      return ok(null);
    },
    machineAssetsStatus: () => ok(assets()),
    provisionMachineAssets: () => { state.assetsFail = false; return ok(assets()); },
    getProjects: () => ok([]),
    listBackendProjects: () => ok([]),
  };

  const events = {
    localBackendProgressEvent: {
      listen: (listener: Listener) => {
        listeners.add(listener);
        return Promise.resolve(() => { listeners.delete(listener); });
      },
    },
  };

  return {
    state,
    commands,
    events,
    installCalls,
    registerCalls: () => registerCalls,
    statusCalls: () => statusCalls,
    holdDaemonStatus: () => {
      let release = () => {};
      daemonStatusHeld = new Promise((resolve) => { release = resolve; });
      return () => { daemonStatusHeld = Promise.resolve(); release(); };
    },
    serviceCalls: () => serviceCalls,
    emit,
    finishLocalSetup: () => { finishLocalSetup?.(); },
  };
}

export type FakeMachine = ReturnType<typeof createFakeMachine>;
