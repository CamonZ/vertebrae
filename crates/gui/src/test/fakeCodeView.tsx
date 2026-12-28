import { Fragment, forwardRef, useImperativeHandle, type ReactNode, type Ref } from "react";
import { vi } from "vitest";

interface Annotation { side: string; lineNumber: number; metadata: unknown }
interface CodeViewProps {
  items: { id: string; annotations?: Annotation[] }[];
  selectedLines?: unknown;
  containerRef?: Ref<HTMLDivElement>;
  className?: string;
  renderAnnotation?: (...args: unknown[]) => ReactNode;
  renderCustomHeader?: (item: unknown) => ReactNode;
  renderCodeViewHeader?: () => ReactNode;
  onSelectedLinesChange?: (lines: null) => void;
}

/** What the diff was last given, and told to scroll to. */
export const seen = {
  selected: null as unknown,
  scrollTo: vi.fn(),
  /** What Pierre does on a second press on the selected line's number. */
  unselect: (): void => undefined,
};

/** The diff viewer, drawing its headings and annotations alone. */
export const CodeView = forwardRef(function CodeView(props: CodeViewProps, ref) {
  useImperativeHandle(ref, () => ({ scrollTo: seen.scrollTo, getInstance: () => undefined }));
  seen.selected = props.selectedLines;
  seen.unselect = () => { props.onSelectedLinesChange?.(null); };
  return (
    <div ref={props.containerRef} className={props.className}>
      {props.renderCodeViewHeader?.()}
      {props.items.map((item) => (
        <Fragment key={item.id}>
          {props.renderCustomHeader?.(item)}
          {item.annotations?.map((a) => (
            <div key={`${a.side}${String(a.lineNumber)}`} data-testid={`${item.id}:${String(a.lineNumber)}`}>
              {props.renderAnnotation?.(a, null, item)}
            </div>
          ))}
        </Fragment>
      ))}
    </div>
  );
});
