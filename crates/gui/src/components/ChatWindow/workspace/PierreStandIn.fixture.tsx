import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  type ReactNode,
  type Ref,
} from "react";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import { draw, drawn } from "./scoreDots.pierre.fixture";

export const CodeView = forwardRef(function CodeView(
  props: {
    items: readonly CodeViewDiffItem[];
    options: { onPostRender?(node: HTMLElement, instance: unknown): void };
    renderCustomHeader(item: CodeViewDiffItem): ReactNode;
    renderAnnotation?(
      annotation: NonNullable<CodeViewDiffItem["annotations"]>[number],
      fileDiff: unknown,
      item: CodeViewDiffItem
    ): ReactNode;
    containerRef?: Ref<HTMLDivElement>;
  },
  ref
) {
  const rendered = () =>
    props.items.map((item) => {
      const known = drawn.get(item.id) ?? draw(item);
      drawn.set(item.id, known);
      return known;
    });

  useImperativeHandle(ref, () => ({
    scrollTo: () => {},
    getInstance: () => ({ getRenderedItems: rendered }),
  }));
  useEffect(() => {
    for (const item of rendered())
      props.options.onPostRender?.(item.element, item.instance);
  });

  return (
    <div ref={props.containerRef}>
      {props.items.map((item) => (
        <section key={item.id} aria-label={`diff ${item.id}`}>
          {props.renderCustomHeader(item)}
          {item.annotations?.map((annotation) => (
            <div key={`${annotation.side}:${String(annotation.lineNumber)}`}>
              {props.renderAnnotation?.(annotation, item.fileDiff, item)}
            </div>
          ))}
        </section>
      ))}
    </div>
  );
});
