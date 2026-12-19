import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installActionableReferenceClickRecovery } from "./actionableReferenceClickRecovery";

function pointerEvent(type: "pointerdown" | "pointerup" | "pointermove", x = 20, y = 30, metaKey = false): PointerEvent {
  const event = new MouseEvent(type, {
    bubbles: true,
    button: 0,
    buttons: type === "pointerup" ? 0 : 1,
    clientX: x,
    clientY: y,
    metaKey,
  });
  Object.defineProperties(event, { isPrimary: { value: true }, pointerId: { value: 1 }, pointerType: { value: "mouse" } });
  return event as PointerEvent;
}

function fileButton(refId?: string): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.dataset.testid = "local-file-reference-link";
  btn.dataset.actionableReference = "file";
  btn.dataset.filePath = "src/main.ts";
  if (refId) btn.dataset.fileReferenceId = refId;
  document.body.append(btn);
  return btn;
}

describe("actionable reference click recovery", () => {
  let uninstall: (() => void) | null = null;

  beforeEach(() => {
    vi.useFakeTimers();
    uninstall = installActionableReferenceClickRecovery();
  });

  afterEach(() => {
    uninstall?.();
    uninstall = null;
    vi.useRealTimers();
  });

  it("synthesizes a click for file and external URL references when native click is omitted", () => {
    const button = fileButton();
    const onBtn = vi.fn();
    button.addEventListener("click", onBtn);
    button.dispatchEvent(pointerEvent("pointerdown"));
    button.dispatchEvent(pointerEvent("pointerup"));
    expect(onBtn).not.toHaveBeenCalled();
    vi.runAllTimers();
    expect(onBtn).toHaveBeenCalledTimes(1);

    const anchor = document.createElement("a");
    anchor.dataset.actionableReference = "external-url";
    anchor.dataset.externalUrl = "https://example.com/docs";
    document.body.append(anchor);
    const onLink = vi.fn((e: MouseEvent) => { e.preventDefault(); });
    anchor.addEventListener("click", onLink);
    anchor.dispatchEvent(pointerEvent("pointerdown"));
    anchor.dispatchEvent(pointerEvent("pointerup"));
    vi.runAllTimers();
    expect(onLink).toHaveBeenCalledTimes(1);
  });

  it("cancels recovery when native click fires", () => {
    const button = fileButton();
    const onClick = vi.fn();
    button.addEventListener("click", onClick);
    button.dispatchEvent(pointerEvent("pointerdown"));
    button.dispatchEvent(pointerEvent("pointerup"));
    button.click();
    vi.runAllTimers();
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it("does not recover moved gestures, modified releases, or cross-turn releases", () => {
    const moved = fileButton();
    const onMoved = vi.fn();
    moved.addEventListener("click", onMoved);
    moved.dispatchEvent(pointerEvent("pointerdown"));
    moved.dispatchEvent(pointerEvent("pointermove", 40, 50));
    moved.dispatchEvent(pointerEvent("pointerup"));
    vi.runAllTimers();
    expect(onMoved).not.toHaveBeenCalled();

    const modified = fileButton();
    const onMod = vi.fn();
    modified.addEventListener("click", onMod);
    modified.dispatchEvent(pointerEvent("pointerdown"));
    modified.dispatchEvent(pointerEvent("pointerup", 20, 30, true));
    vi.runAllTimers();
    expect(onMod).not.toHaveBeenCalled();

    const first = fileButton("turn-one");
    const other = fileButton("turn-two");
    const c1 = vi.fn();
    const c2 = vi.fn();
    first.addEventListener("click", c1);
    other.addEventListener("click", c2);
    first.dispatchEvent(pointerEvent("pointerdown"));
    other.dispatchEvent(pointerEvent("pointerup"));
    vi.runAllTimers();
    expect(c1).not.toHaveBeenCalled();
    expect(c2).not.toHaveBeenCalled();
  });
});
