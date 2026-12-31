import { useIsMutating, useMutation, useMutationState, useQuery, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type InstallSelection,
  type LocalBackendProgressEvent,
  type LocalDaemonStatus,
  type RuntimeKind,
} from "../bindings";
import { errorMessage, unwrapCommand } from "../query/commandResult";
import { queryKeys } from "../query/queryKeys";
import {
  canProbeDaemon,
  machineReadiness,
  missingTools,
  registrationTarget,
  serviceTarget,
  type MachineSnapshot,
  type Probe,
  type ToolKey,
} from "./machineChecklist";

export type Activity =
  | { status: "idle" }
  | { status: "working" }
  | { status: "failed"; message: string };

const keys = queryKeys.machine;
const IDLE: Activity = { status: "idle" };
const WORKING: Activity = { status: "working" };
const REGISTER_KEY = [...keys.daemon, "register"] as const;
const SERVICE_KEY = [...keys.daemon, "service"] as const;
const INSTALL_KEY = [...keys.tools, "install"] as const;
const ADOPTION_PROMPT = "An existing local backend was found. Adopt it to keep its database.";

const KEEP_FAILURES = { retryOnMount: false } as const;

const toolsQuery = { queryKey: keys.tools, queryFn: () => unwrapCommand(commands.installationStatus()), ...KEEP_FAILURES };
const agentsQuery = { queryKey: keys.agents, queryFn: () => unwrapCommand(commands.getSupportedLocalChatHarnesses()) };
const backendQuery = { queryKey: keys.backend, queryFn: () => unwrapCommand(commands.sacrumConfigStatus()), ...KEEP_FAILURES };
const daemonQuery = (enabled: boolean) => ({
  queryKey: keys.daemon,
  queryFn: () => unwrapCommand(commands.localDaemonStatus()),
  enabled,
  ...KEEP_FAILURES,
});
const assetsQuery = { queryKey: keys.assets, queryFn: () => unwrapCommand(commands.machineAssetsStatus()) };
const runtimesQuery = { queryKey: keys.runtimes, queryFn: () => unwrapCommand(commands.localBackendRuntimes()) };

export function toProbe<T>(query: UseQueryResult<T>): Probe<T> {
  if (query.isSuccess) return { status: "ok", data: query.data };
  if (query.isError) return { status: "error", message: errorMessage(query.error) };

  return { status: "pending" };
}

function toActivity(mutation: { isPending: boolean; error: unknown }): Activity {
  if (mutation.isPending) return WORKING;
  if (mutation.error) return { status: "failed", message: errorMessage(mutation.error) };

  return IDLE;
}

function useReadinessProbes() {
  const tools = toProbe(useQuery(toolsQuery));
  const backend = toProbe(useQuery(backendQuery));
  const daemon = useQuery(daemonQuery(canProbeDaemon({ tools, backend })));

  return { tools, backend, daemon };
}

export function useMachineReadiness() {
  const { tools, backend, daemon } = useReadinessProbes();

  return machineReadiness({ tools, backend, daemon: toProbe(daemon) });
}

export function useLocalRuntimes() {
  return toProbe(useQuery(runtimesQuery));
}

function useLocalBackendProgress(listening: boolean) {
  const [progress, setProgress] = useState<LocalBackendProgressEvent | null>(null);

  useEffect(() => {
    if (!listening) return;

    let cancelled = false;
    let unlisten: (() => void) | undefined;

    setProgress(null);
    void events.localBackendProgressEvent
      .listen((event) => { if (!cancelled) setProgress(event.payload); })
      .then((cleanup) => { if (cancelled) cleanup(); else unlisten = cleanup; });

    return () => { cancelled = true; unlisten?.(); };
  }, [listening]);

  return listening ? progress : null;
}

function useBackendSetup() {
  const client = useQueryClient();
  const [adoptionPrompt, setAdoptionPrompt] = useState<string | null>(null);
  const [credentialRevision, setCredentialRevision] = useState(0);
  const savedToken = useRef<string | null>(null);

  const refreshBackend = () => Promise.all([
    client.invalidateQueries({ queryKey: keys.backend }),
    client.invalidateQueries({ queryKey: keys.runtimes }),
  ]);

  // Another account can own the same URL. The old answer stays until the new one
  // arrives, because a pending check would unmount the page that asked.
  const recheckRegistration = () => client.invalidateQueries({ queryKey: keys.daemon, exact: true });

  // A blank token keeps the saved one.
  const noteSavedToken = (token: string) => {
    if (token === "" || token === savedToken.current) return;

    savedToken.current = token;
    setCredentialRevision((revision) => revision + 1);
  };

  const startLocal = useMutation({
    mutationFn: ({ runtime, adopt }: { runtime: RuntimeKind; adopt: boolean }) =>
      unwrapCommand(commands.setupLocalBackend(adopt, runtime)),
    onSuccess: async (result) => {
      if (result.status === "adoption_required") {
        setAdoptionPrompt(result.adoption_message ?? ADOPTION_PROMPT);
        return;
      }

      setAdoptionPrompt(null);
      savedToken.current = null;
      await refreshBackend();
      await recheckRegistration();
    },
  });

  const connect = useMutation({
    mutationFn: ({ url, token }: { url: string; token: string }) =>
      unwrapCommand(commands.saveSacrumSettings(url, token)),
    onSuccess: async (status, { token }) => {
      noteSavedToken(token);
      client.setQueryData(keys.backend, status);
      await recheckRegistration();
    },
  });

  const progress = useLocalBackendProgress(startLocal.isPending);
  const resetBoth = () => { startLocal.reset(); connect.reset(); };

  return {
    startLocal: (runtime: RuntimeKind) => { connect.reset(); startLocal.mutate({ runtime, adopt: adoptionPrompt !== null }); },
    connect: (url: string, token: string) => { startLocal.reset(); connect.mutate({ url, token }); },
    reset: resetBoth,
    retry: () => { resetBoth(); void refreshBackend(); },
    adoptionPrompt,
    credentialRevision,
    recheckRegistration,
    progress,
    localActivity: toActivity(startLocal),
    connectActivity: toActivity(connect),
  };
}

export type BackendSetup = ReturnType<typeof useBackendSetup>;

const selectionOf = (tools: readonly ToolKey[]): InstallSelection => ({
  cli: tools.includes("cli"),
  daemon: tools.includes("daemon"),
  gate: tools.includes("gate"),
  scorer: tools.includes("scorer"),
});

function useMutationActivity(mutationKey: readonly string[]): Activity {
  const latest = useMutationState({ filters: { mutationKey }, select: (mutation) => mutation.state }).at(-1);

  return latest ? toActivity({ isPending: latest.status === "pending", error: latest.error }) : IDLE;
}

function useRunOnce(target: string | null, mutationKey: readonly string[], run: () => void, held = false) {
  const attempted = useRef<string | null>(null);
  const latestRun = useRef(run);
  const running = useIsMutating({ mutationKey }) > 0;

  useEffect(() => { latestRun.current = run; });

  useEffect(() => {
    if (!target) attempted.current = null;
    if (!target || held || running || attempted.current === target) return;

    attempted.current = target;
    latestRun.current();
  }, [target, held, running]);
}

function useAutomaticSteps(snapshot: MachineSnapshot, backend: BackendSetup, steps: {
  installTools: (tools: ToolKey[]) => void; register: () => void; startService: () => void;
}) {
  const missing = snapshot.tools.status === "ok" ? missingTools(snapshot.tools.data) : [];

  useRunOnce(missing.length > 0 ? missing.join(",") : null, INSTALL_KEY, () => { steps.installTools(missing); });

  // Until a connection finishes rechecking, the daemon status describes the previous credential.
  const url = registrationTarget(snapshot);
  const registration = url && `${String(backend.credentialRevision)} ${url}`;
  useRunOnce(registration, REGISTER_KEY, steps.register, backend.connectActivity.status === "working");

  useRunOnce(serviceTarget(snapshot), SERVICE_KEY, steps.startService);
}

export function useMachineSetup() {
  const client = useQueryClient();
  const tools = useQuery(toolsQuery);
  const agents = useQuery(agentsQuery);
  const backend = useQuery(backendQuery);
  const daemon = useQuery(daemonQuery(canProbeDaemon({ tools: toProbe(tools), backend: toProbe(backend) })));
  const assets = useQuery(assetsQuery);
  const backendSetup = useBackendSetup();
  const refreshTools = () => client.invalidateQueries({ queryKey: keys.tools });

  const installTools = useMutation({
    mutationKey: INSTALL_KEY,
    mutationFn: (selection: InstallSelection) => unwrapCommand(commands.installComponents(selection)),
    onSuccess: (status) => { client.setQueryData(keys.tools, status); },
    onError: refreshTools,
  });

  const registerDaemon = useMutation<LocalDaemonStatus, Error, number>({
    mutationKey: REGISTER_KEY,
    mutationFn: () => unwrapCommand(commands.registerLocalDaemon()),
    onSuccess: async (status, sentRevision) => {
      // A token saved in the meantime can belong to another account.
      if (sentRevision === backendSetup.credentialRevision) client.setQueryData(keys.daemon, status);
      else await backendSetup.recheckRegistration();

      await refreshTools();
    },
  });

  const startService = useMutation({
    mutationKey: SERVICE_KEY,
    mutationFn: () => unwrapCommand(commands.startLocalDaemonService()),
    onSettled: refreshTools,
  });

  const provisionAssets = useMutation({
    mutationFn: () => unwrapCommand(commands.provisionMachineAssets()),
    onSuccess: (status) => { client.setQueryData(keys.assets, status); },
  });

  const snapshot: MachineSnapshot = {
    tools: toProbe(tools),
    agents: toProbe(agents),
    backend: toProbe(backend),
    daemon: toProbe(daemon),
    assets: toProbe(assets),
  };

  const register = () => { registerDaemon.mutate(backendSetup.credentialRevision); };

  const installMissing = () => {
    const missing = tools.data ? missingTools(tools.data) : [];
    if (missing.length > 0) installTools.mutate(selectionOf(missing));
  };

  useAutomaticSteps(snapshot, backendSetup, {
    installTools: (missing) => { installTools.mutate(selectionOf(missing)); },
    register,
    startService: () => { startService.mutate(); },
  });

  const installActivity = useMutationActivity(INSTALL_KEY);
  const registerActivity = useMutationActivity(REGISTER_KEY);
  const serviceActivity = useMutationActivity(SERVICE_KEY);

  return {
    snapshot,
    tools: {
      install: installMissing,
      retry: () => { void tools.refetch(); },
      activity: tools.isFetching && !tools.isPending ? WORKING : installActivity,
    },
    agents: {
      recheck: () => { void agents.refetch(); },
      activity: agents.isFetching && !agents.isPending ? WORKING : IDLE,
    },
    backend: backendSetup,
    daemon: {
      register,
      startService: () => { startService.mutate(); },
      retry: () => { void daemon.refetch(); },
      activity: registerActivity.status === "idle" ? serviceActivity : registerActivity,
      serviceActivity,
    },
    assets: {
      retry: () => { provisionAssets.mutate(); },
      activity: toActivity(provisionAssets),
    },
  };
}

export type MachineSetup = ReturnType<typeof useMachineSetup>;
