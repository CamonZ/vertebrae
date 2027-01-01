import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { notifyManager, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { commands, type Artifact, type ArtifactRevision, type StepEvidence } from "../bindings";
import { saveArtifact } from "../components/Artifacts/artifactSave";
import { queryClient } from "../query";
import { applyArtifactChanges } from "../query/artifactChanges";
import { PROJECT_ARTIFACT_SOURCE, type ExecutionArtifactSource } from "../query/artifactSource";
import { projectTargetForScope } from "../query/projectTarget";
import { reloadExecutionHistory } from "../query/runHistoryQueries";
import { selectProjectScope } from "../stores/projectLifecycle";
import { testProjectScope as scope } from "../test/projectScope";
import { required } from "../test/required";
import { recoverAccountConnection } from "./useAccountReconnect";
import { useArtifactPresentation } from "./useArtifactPresentation";
import { useArtifactVersion, useStepEvidence } from "./useRunHistory";

const REPORT = "report";
const AT = "2027-01-01T06:00:00Z";
const offline = { status: "error", error: { message: "offline" } } as never;
const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
);

interface Visit { id: string; runId: string }

/** Sacrum's rules: one row per write, and one write per execution. */
class Server {
  readonly visits: Visit[] = [];
  readonly versions: ArtifactRevision[] = [];
  readable = true;

  constructor() { this.write(null); }

  visit(runId: string): Visit {
    const visit = { id: `execution-${String(this.visits.length)}`, runId };
    this.visits.push(visit);
    return visit;
  }

  write(producer: string | null, body?: string) {
    if (producer !== null && this.versions.some((row) => row.producing_execution_id === producer)) return;

    const revision = this.versions.length + 1;
    this.versions.push({
      artifact_id: REPORT, revision, filename: "report.md", written_at: AT,
      body: body ?? `body ${String(revision)}`, producing_execution_id: producer,
    });
  }

  latest(): Artifact {
    const { filename, body } = required(this.versions.at(-1));
    return { id: REPORT, filename, body, logical_name: "report", created_at: AT, updated_at: AT };
  }

  evidence(id: string): StepEvidence {
    const { runId } = required(this.visits.find((visit) => visit.id === id));
    const written = this.versions.filter((row) => row.producing_execution_id === id);
    const missing = { state: "not_recorded" } as const;

    return {
      execution: {
        id, task_id: "task-1", task_run_id: runId, workflow_id: null, step_id: null, step_name: "build",
        step_type: "llm_inference", status: "completed", attempt: 1, retry_of_execution_id: null, model: null,
        model_provider: null, harness: null, duration_ms: null, inserted_at: AT, updated_at: AT,
      },
      redacted: false, config: missing, prompt: missing, session: missing, native_session_id: missing,
      routing: missing, source_revision: missing,
      artifacts: written.length > 0
        ? { state: "recorded", value: written.map(({ artifact_id, revision, filename, written_at }) => ({ artifact_id, revision, filename, written_at })) }
        : missing,
    };
  }
}

function serve(server: Server) {
  vi.spyOn(commands, "getStepEvidence").mockImplementation((_run, id) => Promise.resolve(ok(server.evidence(id))));
  vi.spyOn(commands, "getArtifactRevision").mockImplementation((_id, revision) =>
    Promise.resolve(server.readable ? ok(required(server.versions[revision - 1])) : offline)
  );
  vi.spyOn(commands, "findArtifactPresentation").mockImplementation(() => Promise.resolve(ok(server.latest())));
  vi.spyOn(commands, "updateArtifact").mockImplementation((_id, body) => {
    server.write(null, body);
    return Promise.resolve(ok(server.latest()));
  });
  vi.spyOn(commands, "listProjectNotifications").mockResolvedValue(ok({ notifications: [], has_more: false }));
}

function announce({ id, runId }: Visit) {
  applyArtifactChanges([{
    scope, artifactId: REPORT, changeType: "Updated", fileChanged: true, taskIds: [],
    filename: "report.md", logicalName: "report", presentation: null,
  }]);
  reloadExecutionHistory(scope, runId, id);
}

const settle = async () => { for (let turn = 0; turn < 20; turn++) await Promise.resolve(); };

const openVersion = (id: string, source: ExecutionArtifactSource) =>
  renderHook(() => useArtifactVersion(scope, id, source), { wrapper });

notifyManager.setScheduler(queueMicrotask);

beforeEach(() => {
  queryClient.clear();
  selectProjectScope({ scope, same_connection: false });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

test("every step keeps the version it wrote while the latest one moves on", async () => {
  await hegel.testAsync(async (tc) => {
    queryClient.clear();
    const server = new Server();
    serve(server);

    // Filled when a step writes, and never derived from what is read.
    const ledger = new Map<string, string>();
    const open = new Map<string, ReturnType<typeof openVersion>>();
    const steps = new Map<string, { current: ReturnType<typeof useStepEvidence> }>();
    const latest = renderHook(
      () => useArtifactPresentation(REPORT, PROJECT_ARTIFACT_SOURCE, projectTargetForScope(scope)),
      { wrapper }
    );

    await act(settle);

    const anyVisit = () => server.visits.length > 0 ? tc.draw(gs.sampledFrom(server.visits)) : null;
    const actions: Record<string, () => unknown> = {
      runStep: () => {
        const visit = server.visit(tc.draw(gs.sampledFrom(["run-1", "run-2"])));
        steps.set(visit.id, renderHook(
          () => useStepEvidence({ scope, runId: visit.runId }, visit.id), { wrapper }
        ).result);
        // Steps that write nothing look the same as steps from before versions existed.
        if (!tc.draw(gs.booleans())) return;
        server.write(visit.id);
        ledger.set(visit.id, required(server.versions.at(-1)).body);
        announce(visit);
      },
      replay: () => {
        const visit = anyVisit();
        if (!visit || !ledger.has(visit.id)) return;
        server.write(visit.id, "replayed");
        announce(visit);
      },
      editLatest: () => saveArtifact({ kind: "file", artifact: server.latest() }, "report.md", `edit ${String(server.versions.length)}`, scope),
      openOriginal: () => {
        const visit = anyVisit();
        const evidence = visit && steps.get(visit.id)?.current;
        if (!visit || evidence?.status !== "ready" || evidence.data.artifacts.state !== "recorded") return;
        const { artifact_id, revision } = required(evidence.data.artifacts.value[0]);
        open.set(visit.id, openVersion(artifact_id, {
          kind: "execution", runId: visit.runId, executionId: visit.id, revision,
        }));
      },
      // While versions cannot be reread, whatever reached the cache stays on screen.
      breakVersionReads: () => { server.readable = false; },
      reconnect: () => { server.readable = true; recoverAccountConnection(); },
    };

    const names = tc.draw(gs.arrays(gs.sampledFrom(Object.keys(actions)), { minSize: 1, maxSize: 20 }));
    try {
      for (const name of names) {
        await act(async () => { await required(actions[name])(); });
        await act(settle);
        for (const [id, { result: { current } }] of open)
          expect(current.status === "ready" ? current.data.body : ledger.get(id)).toBe(ledger.get(id));
        for (const [id, read] of steps)
          expect(read.current).toMatchObject({ status: "ready", data: { artifacts: { state: ledger.has(id) ? "recorded" : "not_recorded" } } });
        expect(latest.result.current.data?.body).toBe(required(server.versions.at(-1)).body);
      }

      await act(async () => { required(actions.reconnect)(); await settle(); });
      for (const [id, { result }] of open)
        expect(result.current, names.join(", ")).toMatchObject({
          status: "ready", staleReason: null, data: { body: ledger.get(id), producing_execution_id: id },
        });
    } finally {
      cleanup();
    }
  }, { testCases: 200 });
}, 60_000);

const written: ArtifactRevision = {
  artifact_id: REPORT, revision: 1, filename: "report.md", body: "first", written_at: AT,
  producing_execution_id: "execution-1",
};
const source: ExecutionArtifactSource = { kind: "execution", runId: "run-1", executionId: "execution-1", revision: 1 };

test.each<[string, Partial<ArtifactRevision>]>([
  ["another execution", { producing_execution_id: "execution-2" }],
  ["no known execution", { producing_execution_id: null }],
  ["another revision", { revision: 2 }],
  ["another artifact", { artifact_id: "notes" }],
])("a version of %s is never shown as this step's", async (_name, wrong) => {
  vi.spyOn(commands, "getArtifactRevision").mockResolvedValue(ok({ ...written, ...wrong }));

  const { result } = openVersion(REPORT, source);

  await waitFor(() => { expect(result.current.status).toBe("failed"); });
});

test("a failed reread after a reconnect keeps the version on screen", async () => {
  const read = vi.spyOn(commands, "getArtifactRevision").mockResolvedValue(ok(written));
  vi.spyOn(commands, "listProjectNotifications").mockResolvedValue(ok({ notifications: [], has_more: false }));
  const { result } = openVersion(REPORT, source);
  await waitFor(() => { expect(result.current.status).toBe("ready"); });

  read.mockResolvedValue(offline);
  act(() => { recoverAccountConnection(); });

  await waitFor(() => { expect(result.current).toMatchObject({ staleReason: "offline", data: written }); });
});
