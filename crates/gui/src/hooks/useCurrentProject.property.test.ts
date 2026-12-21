import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { renderHook, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { queryClient } from "../query/queryClient";
import { useCurrentProject } from "./useCurrentProject";

const { getCurrentProject, getCurrentProjectPath } = vi.hoisted(() => ({
  getCurrentProject: vi.fn(),
  getCurrentProjectPath: vi.fn(),
}));

vi.mock("../bindings", () => ({
  commands: { getCurrentProject, getCurrentProjectPath },
}));

test("a restarted app reads the saved name and folder, which need not match", async () => {
  await hegel.testAsync(async (tc) => {
    const slug = tc.draw(gs.text({ alphabet: "ab-", minSize: 1, maxSize: 6 }));
    const folder = tc.draw(gs.text({ alphabet: "cd-", minSize: 1, maxSize: 6 }));
    const path = `/work/${folder}`;

    queryClient.clear();
    getCurrentProject.mockResolvedValue({ status: "ok", data: slug });
    getCurrentProjectPath.mockResolvedValue({ status: "ok", data: path });

    const view = renderHook(() => useCurrentProject());
    try {
      await waitFor(() => {
        expect(view.result.current).toEqual({ name: slug, path });
      });
    } finally {
      view.unmount();
    }
  }, { testCases: 20 });
});
