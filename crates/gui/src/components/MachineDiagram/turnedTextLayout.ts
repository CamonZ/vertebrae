import { useLayoutEffect, useRef } from "react";
import { transposes, type FlowDirection } from "./orientation";
import { LINE_EM, textWidth } from "./flow/measure";

interface LabelBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

function measureLabel(text: SVGTextElement, toPartSpace: DOMMatrix) {
  const parent = text.parentNode;
  if (
    !(parent instanceof SVGGraphicsElement) ||
    !text.textContent ||
    text.getAttribute("opacity") === "0"
  )
    return;
  const parentMatrix = parent.getCTM();
  if (!parentMatrix) return;

  // SvgText keeps the parent upright. Measuring from the parent skips any
  // displacement we wrote on the text itself in the previous frame.
  const transform = toPartSpace.multiply(parentMatrix);
  const anchor = new DOMPoint(
    text.x.baseVal[0]?.value ?? 0,
    text.y.baseVal[0]?.value ?? 0
  ).matrixTransform(transform);
  const fontSize = Number(text.getAttribute("font-size")) || 18;
  const width = textWidth(text.textContent, fontSize) * Math.abs(transform.a);
  const height = fontSize * LINE_EM * Math.abs(transform.d);
  let left = anchor.x;
  switch (text.getAttribute("text-anchor")) {
    case "end":
      left -= width;
      break;
    case "middle":
      left -= width / 2;
      break;
  }
  const box = { x: left, y: anchor.y - height / 2, width, height };
  return { anchor, box, verticalScale: transform.d || 1 };
}

function freeLaneOffset(box: LabelBox, occupied: LabelBox[]) {
  const fits = (offset: number) => {
    const top = box.y + offset;
    return !occupied.some(
      (other) =>
        box.x < other.x + other.width + 3 &&
        box.x + box.width + 3 > other.x &&
        top < other.y + other.height + 2 &&
        top + box.height + 2 > other.y
    );
  };
  if (fits(0)) return 0;
  // Try the closest lane below the anchor, then the one above, moving outward.
  const spacing = box.height + 4;
  for (let lane = 1; ; lane++) {
    const distance = lane * spacing;
    if (fits(distance)) return distance;
    if (fits(-distance)) return -distance;
  }
}

function resetLabel(text: Element) {
  if (!text.hasAttribute("data-turned-label")) return;
  text.removeAttribute("transform");
  text.removeAttribute("data-turned-label");
}

/**
 * Keeps the upright labels of a turned part from overprinting each other:
 * after every render, each label that collides with one placed before it moves
 * to the nearest free lane, with a leader line back to its anchor. Station
 * labels are placed before captions on moving cards. Unturned and mirrored parts
 * keep their authored spacing, so they skip the measurement entirely.
 */
export function useTurnedTextLayout(direction: FlowDirection) {
  const part = useRef<SVGGElement>(null);
  const leaderPath = useRef<SVGPathElement>(null);
  const displaced = useRef(false);
  // Runs after every render: cards and their captions move each frame.
  useLayoutEffect(() => {
    const root = part.current;
    if (!root) return;
    if (!transposes(direction)) {
      // Turning a part back to its authored direction restores its labels.
      if (displaced.current)
        root.querySelectorAll("[data-turned-label]").forEach(resetLabel);
      displaced.current = false;
      return;
    }

    const matrix = root.getCTM?.();
    if (!leaderPath.current || !matrix) return;
    const toPartSpace = matrix.inverse();
    const occupied: LabelBox[] = [];
    // Station labels have priority over captions attached to moving cards.
    const labels = Array.from(root.querySelectorAll("text"));
    const onCard = (text: SVGTextElement) =>
      Number(text.closest(".md-card") !== null);
    labels.sort((first, second) => onCard(first) - onCard(second));

    // Measure the whole frame before writing transforms back to the DOM.
    const placements = labels.flatMap((text) => {
      const measurement = measureLabel(text, toPartSpace);
      if (!measurement) return [];
      const { anchor, box, verticalScale } = measurement;
      const offset = freeLaneOffset(box, occupied);
      occupied.push({ ...box, y: box.y + offset });
      return [{ text, anchor, offset, localOffset: offset / verticalScale }];
    });
    const leaders: string[] = [];
    for (const { text, anchor, offset, localOffset } of placements) {
      if (!offset) {
        resetLabel(text);
        continue;
      }
      text.setAttribute("transform", `translate(0 ${localOffset})`);
      text.setAttribute("data-turned-label", "");
      displaced.current = true;
      leaders.push(`M${anchor.x} ${anchor.y}v${offset}`);
    }
    leaderPath.current.setAttribute("d", leaders.join(" "));
  });
  return { part, leaderPath };
}
