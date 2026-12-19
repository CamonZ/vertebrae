import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { chatTabSlots, type ChatTabModel } from "./chatTabs";

const IDS = ["a", "b", "c", "d", "e", "f"];

const tab = (id: string): ChatTabModel => ({
  id, title: `Chat ${id}`, attention: { state: "idle", reason: null, since: null }, isRun: false,
});

const isOrderedIn = (ids: readonly string[], order: readonly string[]) => {
  const positions = ids.map((id) => order.indexOf(id));
  return positions.every((position, index) => index === 0 || position > (positions[index - 1] ?? -1));
};

test("leaving tabs keep their old places while every shown tab appears exactly once", () => {
  hegel.test((tc) => {
    const previous = IDS.filter(() => tc.draw(gs.booleans())).map(tab);
    const picked = IDS.filter(() => tc.draw(gs.booleans()));
    const shown = (tc.draw(gs.booleans()) ? [...picked].reverse() : picked).map(tab);
    const leavingIds = new Set(previous.filter(() => tc.draw(gs.booleans())).map((t) => t.id));

    const slots = chatTabSlots(shown, previous, leavingIds);
    const live = slots.filter((slot) => !slot.leaving).map((slot) => slot.tab);
    const leaving = slots.filter((slot) => slot.leaving).map((slot) => slot.tab.id);
    const shownIds = shown.map((t) => t.id);
    const previousIds = previous.map((t) => t.id);

    expect(live).toHaveLength(shown.length);
    expect(new Set(live)).toEqual(new Set(shown));

    expect(leaving.every((id) => leavingIds.has(id) && !shownIds.includes(id))).toBe(true);
    expect(leaving).toEqual(previousIds.filter((id) => leavingIds.has(id) && !shownIds.includes(id)));

    const stayed = slots.map((slot) => slot.tab.id).filter((id) => previousIds.includes(id));
    expect(isOrderedIn(stayed, previousIds)).toBe(true);
  });
});

test("with nothing leaving, the slots are the shown tabs in order", () => {
  hegel.test((tc) => {
    const shown = IDS.filter(() => tc.draw(gs.booleans())).map(tab);
    expect(chatTabSlots(shown, shown, new Set())).toEqual(shown.map((t) => ({ tab: t, leaving: false })));
  });
});
