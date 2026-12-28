import { Component, createRef, type ReactNode, type RefObject } from "react";

interface Props {
  scroller: RefObject<HTMLElement | null>;
  children: ReactNode;
}

interface Held {
  section: Element;
  top: number;
}

/**
 * The section at the top of the view. The summary's text is replaced as a
 * whole, so the one after it is held instead; the way into the code is beside
 * the others while there is room, and is held only when nothing else is.
 */
function sectionInView(scroller: HTMLElement): Element | undefined {
  const { top } = scroller.getBoundingClientRect();
  const below = [...scroller.querySelectorAll("[data-held]")].filter(
    (section) => section.getBoundingClientRect().bottom > top
  );
  return below.find((section) => section.getAttribute("data-held") === "first") ?? below.at(0);
}

/**
 * Keeps what the reader scrolled to where it is on the screen, whatever takes
 * the place of what is above it. WebKit has no scroll anchoring of its own.
 *
 * When what is above gets too short to scroll by, space makes up for the rest,
 * and goes once it is out of view.
 */
export class HeldPlace extends Component<Props> {
  private readonly space = createRef<HTMLDivElement>();

  getSnapshotBeforeUpdate(): Held | null {
    const scroller = this.props.scroller.current;
    if (!scroller || (scroller.scrollTop <= 0 && this.spaceHeight() === 0)) return null;

    const section = sectionInView(scroller);
    return section ? { section, top: section.getBoundingClientRect().top } : null;
  }

  componentDidUpdate(_props: Props, _state: unknown, held: Held | null) {
    const scroller = this.props.scroller.current;
    if (!scroller || !held?.section.isConnected) return;

    const moved = () => held.section.getBoundingClientRect().top - held.top;
    if (moved() !== 0) scroller.scrollTop += moved();
    const missing = -moved();
    // Scrolling rounds to a pixel.
    if (missing < 1) return;
    this.setSpace(this.spaceHeight() + missing);
    scroller.addEventListener("scroll", this.dropSpace, { passive: true });
  }

  private spaceHeight() {
    return Number.parseFloat(this.space.current?.style.height ?? "") || 0;
  }

  private setSpace(height: number) {
    if (this.space.current) this.space.current.style.height = `${String(height)}px`;
  }

  private readonly dropSpace = () => {
    const scroller = this.props.scroller.current;
    const height = this.spaceHeight();
    if (!scroller || scroller.scrollTop <= height) return;

    const { scrollTop } = scroller;
    scroller.removeEventListener("scroll", this.dropSpace);
    this.setSpace(0);
    scroller.scrollTop = scrollTop - height;
  };

  render() {
    return (
      <>
        <div ref={this.space} aria-hidden="true" />
        {this.props.children}
      </>
    );
  }
}
