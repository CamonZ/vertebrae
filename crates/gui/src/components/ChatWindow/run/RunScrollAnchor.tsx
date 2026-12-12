import { Component, type ReactNode, type RefObject } from "react";
import type { Thread } from "../../thread/types";

interface Props {
  viewport: RefObject<HTMLDivElement | null>;
  pinned: RefObject<boolean>;
  threads: readonly Thread[];
  children: ReactNode;
}

type Anchor = { row: Element; offset: number };

function visibleRow(container: HTMLElement, bounds: DOMRect) {
  const selected = container.querySelector(".tool-activity-call.sel");
  if (selected) {
    const rect = selected.getBoundingClientRect();
    if (rect.bottom > bounds.top && rect.top < bounds.bottom) return selected;
  }

  return container.ownerDocument
    .elementFromPoint(
      bounds.left + bounds.width / 2,
      bounds.top + bounds.height / 2
    )
    ?.closest("[data-evt]");
}

export class RunScrollAnchor extends Component<Props> {
  getSnapshotBeforeUpdate(previous: Props): Anchor | null {
    const { viewport, pinned, threads } = this.props;
    const container = viewport.current;
    if (!container || pinned.current || previous.threads === threads)
      return null;

    const bounds = container.getBoundingClientRect();
    if (!bounds.height) return null;

    const row = visibleRow(container, bounds);
    if (!row || !container.contains(row)) return null;
    return { row, offset: row.getBoundingClientRect().top - bounds.top };
  }

  componentDidUpdate(_previous: Props, _state: unknown, anchor: Anchor | null) {
    const container = this.props.viewport.current;
    if (!container || !anchor || !container.contains(anchor.row)) return;

    const offset =
      anchor.row.getBoundingClientRect().top -
      container.getBoundingClientRect().top;
    container.scrollTop = Math.round(
      container.scrollTop + offset - anchor.offset
    );
  }

  render() {
    return this.props.children;
  }
}
