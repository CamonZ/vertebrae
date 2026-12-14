import {
  act,
  render,
  renderHook,
  type RenderHookResult,
} from "@testing-library/react";
import { startTransition } from "react";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  PANEL_SLIDE_MS,
  usePanelExitTransition,
} from "./usePanelExitTransition";
import { preferReducedMotion } from "../test/panelMotion";

const FALLBACK_MS = PANEL_SLIDE_MS + 80;

type Presence = ReturnType<typeof usePanelExitTransition>;

interface Machine {
  hook: RenderHookResult<Presence, { open: boolean }>;
  open: boolean;
  reduced: boolean;
  settled: boolean;
  sinceChange: number;
}

const own = () => {
  const node = {} as EventTarget;
  return { target: node, currentTarget: node };
};

const machine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    toggle: (_tc, m) => {
      m.open = !m.open;
      m.settled = m.reduced;
      m.sinceChange = 0;
      act(() => {
        m.hook.rerender({ open: m.open });
      });
    },
    togglesWhileMotionEndPending: (_tc, m) => {
      const end = m.hook.result.current.onAnimationEnd;
      m.open = !m.open;
      m.settled = m.reduced;
      m.sinceChange = 0;
      act(() => {
        startTransition(() => {
          end(own());
        });
        flushSync(() => {
          m.hook.rerender({ open: m.open });
        });
      });
    },
    endsOwnMotion: (tc, m) => {
      const presence = m.hook.result.current;
      const end = tc.draw(gs.booleans())
        ? presence.onAnimationEnd
        : presence.motionProps.onTransitionEnd;
      m.settled = true;
      act(() => {
        end(own());
      });
    },
    childMotionEnds: (_tc, m) => {
      act(() => {
        m.hook.result.current.motionProps.onTransitionEnd({
          target: {} as EventTarget,
          currentTarget: {} as EventTarget,
        });
      });
    },
    timePasses: (tc, m) => {
      const ms = tc.draw(gs.integers({ minValue: 1, maxValue: FALLBACK_MS }));
      m.sinceChange += ms;
      if (m.sinceChange >= FALLBACK_MS) m.settled = true;
      act(() => {
        vi.advanceTimersByTime(ms);
      });
    },
  },
  invariants: {
    presence: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const { mounted, closing, motionProps } = m.hook.result.current;
        const motion = m.settled ? undefined : m.open ? "entering" : "closing";

        expect(mounted).toBe(m.open || !m.settled);
        expect(closing).toBe(motion === "closing");
        expect(motionProps["data-motion"]).toBe(motion);
        expect(motionProps.inert).toBe(motion === "closing" || undefined);
      },
    },
  },
};

beforeEach(() => vi.useFakeTimers());

afterEach(() => {
  vi.useRealTimers();
  preferReducedMotion(false);
});

test("a panel stays mounted until its own motion or the fallback ends, reverses mid-motion even with a motion end still pending, and skips motion when reduced", () => {
  hegel.test(
    (tc) => {
      const open = tc.draw(gs.booleans());
      const reduced = tc.draw(gs.booleans());
      preferReducedMotion(reduced);
      const hook = renderHook(
        ({ open }) => usePanelExitTransition(open, PANEL_SLIDE_MS),
        { initialProps: { open } }
      );

      try {
        hegel.stateful.run(tc, machine, {
          hook,
          open,
          reduced,
          settled: true,
          sinceChange: 0,
        });
      } finally {
        hook.unmount();
        vi.clearAllTimers();
      }
    },
    { testCases: 100 }
  );
}, 30_000);

test("a panel mounted by the render that opens it first commits entering", () => {
  const firstMotion: Array<string | null> = [];

  function Panel({ open }: { open: boolean }) {
    const presence = usePanelExitTransition(open, PANEL_SLIDE_MS);
    if (!open && !presence.mounted) return null;

    return (
      <aside
        ref={(node) => {
          if (node) firstMotion.push(node.getAttribute("data-motion"));
        }}
        {...presence.motionProps}
      />
    );
  }

  const view = render(<Panel open={false} />);
  view.rerender(<Panel open />);

  expect(firstMotion[0]).toBe("entering");
});
