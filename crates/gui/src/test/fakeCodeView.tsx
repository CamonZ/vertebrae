import { forwardRef, useImperativeHandle, type ReactNode, type Ref } from "react";
import { vi } from "vitest";

interface Annotation { side: string; lineNumber: number; metadata: unknown }
interface CodeViewProps {
  items: { id: string; annotations?: Annotation[] }[];
  selectedLines?: unknown;
  containerRef?: Ref<HTMLDivElement>;
  className?: string;
  renderAnnotation?: (...args: unknown[]) => ReactNode;
}

/** What the diff was last given, and told to scroll to. */
export const seen = { selected: null as unknown, scrollTo: vi.fn() };

/** The diff viewer, drawing its annotations alone. */
export const CodeView = forwardRef(function CodeView(props: CodeViewProps, ref) {
  useImperativeHandle(ref, () => ({ scrollTo: seen.scrollTo, getInstance: () => undefined }));
  seen.selected = props.selectedLines;
  return (
    <div ref={props.containerRef} className={props.className}>
      {props.items.map((item) =>
        item.annotations?.map((a) => (
          <div key={`${item.id}${a.side}${String(a.lineNumber)}`} data-testid={`${item.id}:${String(a.lineNumber)}`}>
            {props.renderAnnotation?.(a, null, item)}
          </div>
        ))
      )}
    </div>
  );
});
