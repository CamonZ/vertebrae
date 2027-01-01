import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { commands, type Artifact } from "../bindings";
import { queryKeys } from "../query";
import { PROJECT_ARTIFACT_SOURCE, type LatestArtifactSource } from "../query/artifactSource";
import { projectTargetForScope } from "../query/projectTarget";
import { testProjectScope as scope } from "../test/projectScope";
import { useArtifactPresentation } from "./useArtifactPresentation";

const IDS = ["report", "notes"] as const;
const RUNS = ["run-1", "run-2", "project"] as const;
const target = projectTargetForScope(scope);

interface Opened {
  id: string;
  source: LatestArtifactSource;
}

function artifact(id: string, body: string): Artifact {
  return { id, filename: `${id}.md`, body, created_at: null, updated_at: null };
}

/** Each subject holds its own body, so any fall-through shows the wrong one. */
function drawHeld(tc: hegel.TestCase, subject: string): Map<string, Artifact> {
  return new Map(
    IDS.filter(() => tc.draw(gs.booleans())).map((id) => [id, artifact(id, `${id} from ${subject}`)])
  );
}

function drawOpened(tc: hegel.TestCase): Opened {
  const run = tc.draw(gs.sampledFrom([null, ...RUNS]));

  return {
    id: tc.draw(gs.sampledFrom(IDS)),
    source: run === null ? PROJECT_ARTIFACT_SOURCE : { kind: "run", runId: run },
  };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("reads each artifact only from its selected source, or reports it missing", () =>
  hegel.testAsync(
    async (tc) => {
      const project = drawHeld(tc, "the project");
      const listed = drawHeld(tc, "a newer project list");
      const runs = new Map(RUNS.map((run) => [run as string, drawHeld(tc, run)]));

      vi.spyOn(commands, "findArtifactPresentation").mockImplementation((id) =>
        Promise.resolve({ status: "ok", data: project.get(id) ?? null })
      );
      vi.spyOn(commands, "getRunArtifact").mockImplementation((run, id) =>
        Promise.resolve({ status: "ok", data: runs.get(run)?.get(id) ?? null })
      );

      const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
      client.setQueryData(queryKeys.artifacts.project(scope), [...listed.values()]);

      const expected = ({ id, source }: Opened) =>
        source.kind === "run"
          ? (runs.get(source.runId)?.get(id) ?? null)
          : (listed.get(id) ?? project.get(id) ?? null);

      const { result, rerender, unmount } = renderHook(
        ({ id, source }: Opened) => useArtifactPresentation(id, source, target),
        {
          initialProps: drawOpened(tc),
          wrapper: ({ children }: { children: ReactNode }) => (
            <QueryClientProvider client={client}>{children}</QueryClientProvider>
          ),
        }
      );

      try {
        for (let step = tc.draw(gs.integers({ minValue: 1, maxValue: 8 })); step > 0; step--) {
          const opened = drawOpened(tc);
          rerender(opened);

          if (result.current.isSuccess) expect(result.current.data).toEqual(expected(opened));
          await waitFor(() => { expect(result.current.isSuccess).toBe(true); }, { interval: 1 });
          expect(result.current.data).toEqual(expected(opened));
        }
      } finally {
        unmount();
        client.clear();
      }
    },
    { testCases: 100 }
  ), 30_000);
