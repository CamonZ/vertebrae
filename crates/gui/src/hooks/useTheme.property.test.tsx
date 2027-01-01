import { usePreferencesStore, type PreferencesStore } from "../stores/preferencesStore";
import { isTauri } from "@tauri-apps/api/core";
import { act, renderHook } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, expect, test, vi } from "vitest";
import { useTheme } from "./useTheme";

const setWindowTheme = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setTheme: setWindowTheme }) }));

const DARK_SCHEME_QUERY = "(prefers-color-scheme: dark)";

type Step =
  | { kind: "theme"; theme: PreferencesStore["theme"] }
  | { kind: "system"; prefersDark: boolean };

function fakeSystem(initiallyDark: boolean) {
  let prefersDark = initiallyDark;
  const listeners = new Set<() => void>();

  vi.spyOn(window, "matchMedia").mockImplementation(
    (query) =>
      ({
        media: query,
        get matches() {
          return query === DARK_SCHEME_QUERY && prefersDark;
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
    switchTo(dark: boolean) {
      prefersDark = dark;
      for (const listener of listeners) listener();
    },
  };
}

const drawStep = (tc: hegel.TestCase): Step =>
  tc.draw(gs.booleans())
    ? { kind: "theme", theme: tc.draw(gs.sampledFrom(["light", "dark", "system"] as const)) }
    : { kind: "system", prefersDark: tc.draw(gs.booleans()) };

afterEach(() => {
  vi.restoreAllMocks();
});

test("the root and the native window follow the Theme setting and the system colour scheme", () => {
  hegel.test((tc) => {
    const model: { theme: PreferencesStore["theme"]; prefersDark: boolean } = {
      theme: "system",
      prefersDark: tc.draw(gs.booleans()),
    };
    const system = fakeSystem(model.prefersDark);
    usePreferencesStore.setState({ theme: model.theme });
    vi.mocked(isTauri).mockReturnValue(true);

    const view = renderHook(() => {
      useTheme();
    });
    const root = document.documentElement;

    try {
      const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 12 }));

      for (let index = 0; index < steps; index += 1) {
        const step = drawStep(tc);

        act(() => {
          if (step.kind === "theme") {
            model.theme = step.theme;
            usePreferencesStore.getState().setTheme(step.theme);
          } else {
            model.prefersDark = step.prefersDark;
            system.switchTo(step.prefersDark);
          }
        });

        const light =
          model.theme === "light" || (model.theme === "system" && !model.prefersDark);
        expect(root.classList.contains("light")).toBe(light);
        expect(root.classList.contains("dark")).toBe(!light);
        expect(setWindowTheme).toHaveBeenLastCalledWith(model.theme === "system" ? null : model.theme);
      }
    } finally {
      view.unmount();
      vi.restoreAllMocks();
    }
  });
});
