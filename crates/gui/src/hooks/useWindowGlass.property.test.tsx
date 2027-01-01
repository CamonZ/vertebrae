import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { isTauri } from "@tauri-apps/api/core";
import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { OPAQUE_WINDOW_QUERY, useWindowGlass, WINDOW_GLASS_ATTRIBUTE } from "./useWindowGlass";

const platform = vi.hoisted(() => ({ IS_MACOS: true }));
vi.mock("../utils/platform", () => platform);

function fakeAccessibility(initiallyOpaque: boolean) {
  let needsOpaqueWindow = initiallyOpaque;
  const listeners = new Set<() => void>();

  vi.spyOn(window, "matchMedia").mockImplementation(
    (query) =>
      ({
        media: query,
        get matches() {
          return query === OPAQUE_WINDOW_QUERY && needsOpaqueWindow;
        },
        addEventListener: (_: string, listener: () => void) => {
          listeners.add(listener);
        },
        removeEventListener: (_: string, listener: () => void) => {
          listeners.delete(listener);
        },
      }) as unknown as MediaQueryList
  );

  return {
    switchTo(opaque: boolean) {
      needsOpaqueWindow = opaque;
      for (const listener of listeners) listener();
    },
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  platform.IS_MACOS = true;
});

test("only the macOS app has glass, and never while the user asks for an opaque window", () => {
  hegel.test((tc) => {
    const isDesktop = tc.draw(gs.booleans());
    platform.IS_MACOS = tc.draw(gs.booleans());
    vi.mocked(isTauri).mockReturnValue(isDesktop);

    let needsOpaqueWindow = tc.draw(gs.booleans());
    const accessibility = fakeAccessibility(needsOpaqueWindow);
    const view = renderHook(() => {
      useWindowGlass();
    });
    const hasGlass = () => document.documentElement.hasAttribute(WINDOW_GLASS_ATTRIBUTE);

    try {
      const changes = tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));

      for (let change = 0; change <= changes; change += 1) {
        expect(hasGlass()).toBe(isDesktop && platform.IS_MACOS && !needsOpaqueWindow);

        needsOpaqueWindow = tc.draw(gs.booleans());
        act(() => {
          accessibility.switchTo(needsOpaqueWindow);
        });
      }
    } finally {
      view.unmount();
      vi.restoreAllMocks();
    }

    expect(hasGlass()).toBe(false);
  });
});
