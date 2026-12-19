import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { InProcessWorker } from "../../../background/inProcessWorker.test.helpers";
import { usePreferencesStore } from "../../../stores/preferencesStore";
import { DEFAULT_DIFF_PREFERENCES } from "../../../utils/codeAppearance";
import PatchFiles from "./PatchFiles";

const diffOptions = vi.hoisted(() => [] as Record<string, unknown>[]);

vi.mock("@pierre/diffs/react", async () => {
  const { createContext } = await import("react");
  return {
    WorkerPoolContext: createContext(undefined),
    FileDiff: ({ options }: { options: Record<string, unknown> }) => {
      diffOptions.push(options);
      return <div data-testid="patch-diff" />;
    },
  };
});

const PATCH = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-x\n+y\n";

describe("PatchFiles", () => {
  beforeEach(() => {
    diffOptions.length = 0;
    usePreferencesStore.setState({
      theme: "dark", codeThemeDark: "pierre-dark", codeThemeLight: "pierre-light",
      diffPreferences: DEFAULT_DIFF_PREFERENCES,
    });
  });

  it("renders with theme/preferences and updates reactively", () => {
    render(<PatchFiles patch={PATCH} />);
    expect(diffOptions.at(-1)).toMatchObject({
      theme: { dark: "pierre-dark", light: "pierre-light" },
      themeType: "dark", preferredHighlighter: "highlights", diffStyle: "unified",
    });

    act(() => {
      usePreferencesStore.setState({ codeThemeDark: "one-dark-pro", codeThemeLight: "one-light", theme: "light" });
      usePreferencesStore.getState().setDiffPreferences({
        diffStyle: "split", diffIndicators: "classic", overflow: "wrap",
        hunkSeparators: "simple", lineNumbers: false, backgrounds: false,
      });
    });
    expect(diffOptions.at(-1)).toMatchObject({
      theme: { dark: "one-dark-pro", light: "one-light" },
      themeType: "light", diffStyle: "split", disableLineNumbers: true, disableBackground: true,
    });
  });
});

describe("PatchFiles on the background worker", () => {
  beforeEach(() => { InProcessWorker.reset(); vi.stubGlobal("Worker", InProcessWorker); });
  afterEach(() => { vi.unstubAllGlobals(); });

  it("shows placeholder while preparing, reuses worker, and retries after crash", async () => {
    const first = render(<PatchFiles patch={PATCH} />);
    expect(screen.getByTestId("diff-placeholder")).toBeInTheDocument();
    expect(await screen.findByTestId("patch-diff")).toBeInTheDocument();
    first.unmount();
    expect(InProcessWorker.instances.every((w) => !w.terminated)).toBe(true);

    InProcessWorker.crash = true;
    render(<PatchFiles patch={PATCH.replace("+y", "+z")} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("Background preparation worker failed.");
    InProcessWorker.crash = false;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByTestId("patch-diff")).toBeInTheDocument();
  });
});
