import { required } from "../test/required";
import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { closeEntry, normalizeWorkspace, type ChatPane, type ChatWorkspaceLayout } from "./chatWorkspace";

const chat = (index: number): ChatPane => ({
  id: `e${String(index)}`,
  sessionId: `s${String(index)}`,
});

function expectedActive(kept: boolean[], active: number): string | null {
  if (kept[active]) return chat(active).id;

  const left = kept.slice(0, active).lastIndexOf(true);
  const right = kept.indexOf(true, active + 1);
  const neighbour = left >= 0 ? left : right;

  return neighbour >= 0 ? chat(neighbour).id : null;
}

it("removing the active chat activates its nearest kept neighbour, left first", () => {
  hegel.test((tc) => {
    const kept = tc.draw(gs.arrays(gs.booleans(), { minSize: 1, maxSize: 10 }));
    const active = tc.draw(
      gs.integers({ minValue: 0, maxValue: kept.length - 1 })
    );

    const order = kept.map((_, index) => chat(index));
    const keptIds = new Set(
      order.filter((_, index) => kept[index]).map((pane) => pane.id)
    );

    const next = normalizeWorkspace(
      { order, activeId: chat(active).id },
      (pane) => keptIds.has(pane.id)
    );

    expect(next.order.map((pane) => pane.id)).toEqual([...keptIds]);
    expect(next.activeId).toBe(expectedActive(kept, active));
  });
});

it("closing active tabs preserves the remaining order and is inert once empty", () => {
  hegel.test((tc) => {
    const count = tc.draw(gs.integers({ minValue: 1, maxValue: 12 }));
    const active = tc.draw(gs.integers({ minValue: 0, maxValue: count - 1 }));
    const original = Array.from({ length: count }, (_, index) => chat(index));
    const remaining = [...original];
    let actual: ChatWorkspaceLayout = { order: original, activeId: chat(active).id };
    let position = active;

    while (remaining.length > 0) {
      const [closed] = remaining.splice(position, 1);
      position = Math.min(position, remaining.length - 1);
      actual = closeEntry(actual, required(closed).id);

      expect(actual.order).toEqual(remaining);
      expect(actual.activeId).toBe(remaining[position]?.id ?? null);
    }

    expect(closeEntry(actual, chat(active).id)).toBe(actual);
  });
});
