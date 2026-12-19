import { useUIStore } from "../stores/uiStore";
import { renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useShellHeader } from "./useShellHeader";

describe("useShellHeader", () => {
  it("sets and clears the header state", () => {
    const { unmount } = renderHook(() => {
      useShellHeader("Tasks", <span>live count</span>);
    });
    expect(useUIStore.getState().chrome.pageTitle).toBe("Tasks");
    expect(useUIStore.getState().chrome.headerActions).not.toBeNull();
    unmount();
    expect(useUIStore.getState().chrome.pageTitle).toBe("");
    expect(useUIStore.getState().chrome.headerActions).toBeNull();
  });
});
