import { useLayoutEffect, type RefObject } from "react";
import { transcriptQuote, type PendingComment } from "./assistantTextComments";
import { findQuoteRange } from "./commentHighlight";

const GAP = 8;

function diffQuoteLine(comment: HTMLElement): HTMLElement | null {
  // Pierre slots annotations into the shadow row following the quoted line.
  const annotation = comment.closest<HTMLElement>('[slot^="annotation-"]');
  const row = annotation?.assignedSlot?.closest("[data-line-annotation]");
  const line = row?.previousElementSibling;
  return line instanceof HTMLElement && line.hasAttribute("data-line")
    ? line
    : null;
}

export function useCommentCardAnchor(
  cardRef: RefObject<HTMLDivElement | null>,
  chipsRef: RefObject<HTMLDivElement | null>,
  comment: PendingComment | undefined,
  transcriptOf: (
    chips: HTMLElement,
    comment: PendingComment
  ) => HTMLElement | null
) {
  useLayoutEffect(() => {
    const card = cardRef.current;
    const chips = chipsRef.current;
    if (!card || !chips || !comment) return;
    const workspace =
      chips.closest(".chat-with-changes") ?? transcriptOf(chips, comment);
    const quoted = transcriptQuote(comment);

    let surface: HTMLElement | null = null;
    let pane: Element | null = null;
    let quote: Range | null = null;
    let reveal = true;
    let frame = 0;

    const placeAboveChips = () => {
      const bounds = chips.getBoundingClientRect();
      card.style.left = `${String(bounds.left)}px`;
      card.style.maxWidth = `${String(bounds.width)}px`;
      card.style.maxHeight = `${String(Math.max(0, bounds.top - GAP * 2))}px`;
      card.style.top = `${String(bounds.top - GAP - card.offsetHeight)}px`;
    };
    const position = () => {
      if (!surface || !pane) { placeAboveChips(); return; }
      const diffLine = quoted ? null : diffQuoteLine(surface);
      const quoteRects = quote?.getClientRects?.();
      const line = diffLine?.getBoundingClientRect() ?? quoteRects?.[0];
      if (!line?.height) { placeAboveChips(); return; }

      const bounds = pane.getBoundingClientRect();
      const left = Math.max(0, bounds.left) + GAP;
      const right = Math.min(window.innerWidth, bounds.right) - GAP;
      const top = Math.max(0, bounds.top) + GAP;
      const bottom = Math.min(window.innerHeight, bounds.bottom) - GAP;
      if (right <= left || bottom <= top) { placeAboveChips(); return; }

      if (reveal) {
        reveal = false;
        if (line.top < bounds.top || line.bottom > bounds.bottom) {
          if (quoted) {
            // Center the first line itself, even inside a very long paragraph.
            pane.scrollTop += line.top - (top + bottom - line.height) / 2;
          } else {
            diffLine?.scrollIntoView?.({ block: "center" });
          }
          schedule();
          return;
        }
      }
      if (line.bottom <= bounds.top || line.top >= bounds.bottom)
        { placeAboveChips(); return; }

      card.style.maxWidth = `${String(right - left)}px`;
      card.style.maxHeight = `${String(bottom - top)}px`;
      const { width, height } = card.getBoundingClientRect();
      const above = line.top - GAP - height;
      const lastLine = quoteRects?.[quoteRects.length - 1] ?? line;
      const below = lastLine.bottom + GAP;
      const y = above >= top ? above : below;
      card.style.left = `${String(Math.max(left, Math.min(line.left, right - width)))}px`;
      card.style.top = `${String(Math.max(top, Math.min(y, bottom - height)))}px`;
    };
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(position);
    };
    const resize =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(schedule);
    const resolve = () => {
      if (!workspace) return;
      const next = quoted
        ? transcriptOf(chips, comment)
        : (Array.from(
            workspace.querySelectorAll<HTMLElement>("[data-diff-comment-id]")
          ).find((element) => element.dataset.diffCommentId === comment.id) ??
          null);
      const nextPane =
        next?.closest(
          ".changes-code-view, .evdiff-scroll, .changes-side-panel, [data-transcript-viewport]"
        ) ?? next;
      if (nextPane !== pane) {
        if (pane) resize?.unobserve(pane);
        pane = nextPane;
        if (pane) resize?.observe(pane);
      }
      surface = next;
      quote = surface && quoted ? findQuoteRange(surface, quoted) : null;
      schedule();
    };
    const mutations = new MutationObserver(resolve);
    if (workspace) {
      mutations.observe(workspace, {
        childList: true,
        subtree: true,
        characterData: true,
      });
      resize?.observe(workspace);
    }
    resize?.observe(chips);
    resize?.observe(card);
    resolve();
    cancelAnimationFrame(frame);
    position();
    window.addEventListener("scroll", schedule, {
      capture: true,
      passive: true,
    });
    window.addEventListener("resize", schedule);
    return () => {
      cancelAnimationFrame(frame);
      resize?.disconnect();
      mutations.disconnect();
      window.removeEventListener("scroll", schedule, true);
      window.removeEventListener("resize", schedule);
    };
  }, [cardRef, chipsRef, comment, transcriptOf]);
}
