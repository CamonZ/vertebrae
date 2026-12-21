import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
} from "react";
import {
  File,
  EditProvider,
  WorkerPoolContext,
  type EditorFactory,
} from "@pierre/diffs/react";
import { getFiletypeFromFileName } from "@pierre/diffs";
import { useResolvedLanguage } from "./CodeSnippet";
import { Editor } from "@pierre/diffs/edit";
import { usePierreThemeOptions } from "../../hooks/useCodeAppearance";
import { diffWorkerPool } from "../thread/toolChange/diffWorkerPool";
import type { PanelCodeProps } from "./PanelCode";

type PanelEditor = ReturnType<EditorFactory<undefined, undefined>>;

function endOf(source: string) {
  const lines = source.split("\n");

  return { lineNumber: lines.length, character: lines.at(-1)?.length ?? 0 };
}

function trackingFactory(target: { current: PanelEditor | null }): EditorFactory<undefined, undefined> {
  return (type, editorOptions, key) => {
    const created = new Editor(type, editorOptions, key);
    target.current = created as PanelEditor;

    return created;
  };
}

function hasFocus(host: HTMLDivElement | null) {
  return host?.querySelector("diffs-container")?.shadowRoot?.activeElement?.getAttribute("role") === "textbox";
}
const style = {
  "--diffs-font-family": "var(--font-mono)",
  "--diffs-font-size": "var(--text-code)",
  "--diffs-line-height": "1.6",
} as CSSProperties;

/** Rhai uses the documented JS lexical approximation, never Rust. */
function panelLanguage(language: PanelCodeProps["language"]) {
  return language === "rhai" ? "javascript" : language;
}

export default function PierrePanelCode({
  source,
  language,
  filename,
  label,
  onChange,
  error,
  autoFocus = false,
}: PanelCodeProps) {
  const inferred = filename ? getFiletypeFromFileName(filename) : null;
  const requested = inferred && inferred !== "markdown" ? inferred : panelLanguage(language);
  const lang = useResolvedLanguage(requested);
  const editable = !!onChange;
  const theme = usePierreThemeOptions();
  const host = useRef<HTMLDivElement>(null);
  const editor = useRef<PanelEditor | null>(null);
  const latest = useRef(source);
  latest.current = source;

  const [createEditor] = useState(() => trackingFactory(editor));

  const focusEnd = () => { editor.current?.focus(endOf(latest.current)); };
  // Never feed per-keystroke source back into Pierre: that resets edit history.
  const [initialFile] = useState(() => ({
    name: label,
    contents: source,
    lang: requested,
  }));
  const file = useMemo(
    () => (editable ? initialFile : { name: label, contents: source, lang }),
    [editable, initialFile, label, source, lang]
  );
  const options = useMemo(
    () => ({
      ...theme,
      disableFileHeader: true,
      overflow: editable ? ("scroll" as const) : ("wrap" as const),
    }),
    [theme, editable]
  );

  // Pierre names its shadow-DOM textbox from file.name. Error descriptions
  // must also live on that textbox; ID references cannot cross shadow roots.
  useEffect(() => {
    if (!editable) return;
    const element = host.current?.querySelector("diffs-container");
    const shadow = element?.shadowRoot;
    if (!shadow) return;
    const update = () => {
      const input = shadow.querySelector('[role="textbox"]');
      if (!input) return;
      input.setAttribute("aria-invalid", String(!!error));
      if (error) input.setAttribute("aria-description", error);
      else input.removeAttribute("aria-description");
    };
    // These editors live in forms: Tab/Shift+Tab navigate to adjacent fields.
    // Pierre still supports indentation through Cmd/Ctrl+[ and Cmd/Ctrl+].
    const navigate = (event: Event) => {
      if (
        event instanceof KeyboardEvent &&
        event.key === "Tab" &&
        !event.altKey &&
        !event.ctrlKey &&
        !event.metaKey &&
        event.target instanceof Element &&
        event.target.closest('[role="textbox"]')
      ) {
        event.stopPropagation();
      }
    };
    shadow.addEventListener("keydown", navigate, true);
    const observer = new MutationObserver(update);
    observer.observe(shadow, { childList: true, subtree: true });
    update();
    return () => {
      observer.disconnect();
      shadow.removeEventListener("keydown", navigate, true);
    };
  }, [editable, error]);

  useEffect(() => {
    if (!autoFocus) return;

    let frame = 0;

    const attempt = (tries: number) => {
      focusEnd();
      if (hasFocus(host.current) || tries === 0) return;
      frame = requestAnimationFrame(() => { attempt(tries - 1); });
    };

    attempt(120);

    return () => { cancelAnimationFrame(frame); };
  }, [autoFocus]);

  const focusFromBlankArea = (event: MouseEvent<HTMLDivElement>) => {
    if (event.target instanceof Element && event.target.closest("diffs-container")) return;

    event.preventDefault();
    focusEnd();
  };

  return (
    <div ref={host} className={editable ? "flex-1 cursor-text" : undefined} onMouseDown={editable ? focusFromBlankArea : undefined}>
      <WorkerPoolContext.Provider value={diffWorkerPool}>
        <EditProvider createEditor={createEditor}>
          <File
            file={file}
            options={options}
            style={style}
            edit={editable}
            onEditChange={(event) => onChange?.(event.file.contents)}
            onEditComplete={() => "accept"}
          />
        </EditProvider>
      </WorkerPoolContext.Provider>
    </div>
  );
}
