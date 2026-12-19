import { PanelCode } from "../../shared/PanelCode";

interface RhaiFormatState {
  result: string;
  depth: number;
  parens: number;
  quote: "'" | '"' | "`" | null;
  lineComment: boolean;
  blockComment: boolean;
  escaped: boolean;
  lineHasContent: boolean;
}

function append(st: RhaiFormatState, value: string): void {
  if (!st.lineHasContent && value !== "\n") st.result += "  ".repeat(Math.max(st.depth, 0));
  st.result += value;
  if (value === "\n") st.lineHasContent = false;
  else if (value.trim()) st.lineHasContent = true;
}

function newline(st: RhaiFormatState): void {
  st.result = st.result.replace(/[ \t]+$/g, "");
  if (st.result && !st.result.endsWith("\n")) st.result += "\n";
  st.lineHasContent = false;
}

function stepQuoteChar(st: RhaiFormatState, ch: string): void {
  st.result += ch;
  if (ch.endsWith("\n")) st.lineHasContent = false;
  else if (ch.trim()) st.lineHasContent = true;
  if (st.escaped) st.escaped = false;
  else if (ch === "\\") st.escaped = true;
  else if (ch === st.quote) st.quote = null;
}

function stepWhitespaceOrChar(st: RhaiFormatState, ch: string): void {
  if (ch === "\n") newline(st);
  else if (/\s/.test(ch)) { if (st.lineHasContent && !st.result.endsWith(" ")) st.result += " "; }
  else append(st, ch);
}

function stepBraceOrSpace(st: RhaiFormatState, ch: string): void {
  if (ch === "{") {
    if (!st.result.trimEnd().endsWith("#") && st.lineHasContent && !/\s$/.test(st.result)) append(st, " ");
    append(st, ch);
    st.depth++;
    newline(st);
  } else if (ch === "}") {
    newline(st);
    st.depth = Math.max(0, st.depth - 1);
    append(st, ch);
  } else if (ch === ";" && st.parens === 0) {
    append(st, ch);
    newline(st);
  } else {
    stepWhitespaceOrChar(st, ch);
  }
}

function stepCodeChar(st: RhaiFormatState, ch: string, next: string | undefined): boolean {
  if (ch === "/" && (next === "/" || next === "*")) {
    append(st, ch + next);
    if (next === "/") st.lineComment = true;
    else st.blockComment = true;
    return true;
  }
  if (ch === '"' || ch === "'" || ch === "`") {
    st.quote = ch;
    append(st, ch);
  } else if (ch === "(") {
    st.parens++;
    append(st, ch);
  } else if (ch === ")") {
    st.parens = Math.max(0, st.parens - 1);
    append(st, ch);
  } else {
    stepBraceOrSpace(st, ch);
  }
  return false;
}

function stepToken(st: RhaiFormatState, ch: string, next: string | undefined): boolean {
  if (st.quote) { stepQuoteChar(st, ch); return false; }
  if (st.lineComment) {
    if (ch === "\n") { st.lineComment = false; newline(st); } else append(st, ch);
    return false;
  }
  if (st.blockComment) {
    append(st, ch);
    if (ch === "*" && next === "/") { append(st, "/"); st.blockComment = false; return true; }
    return false;
  }
  return stepCodeChar(st, ch, next);
}

/** Format block layout and indentation while preserving Rhai tokens and literals. */
// eslint-disable-next-line react-refresh/only-export-components
export function formatRhaiScript(source: string): string {
  const input = source.replace(/\r\n?/g, "\n").trim();
  if (!input) return "";
  const st: RhaiFormatState = {
    result: "", depth: 0, parens: 0, quote: null,
    lineComment: false, blockComment: false, escaped: false, lineHasContent: false,
  };
  for (let i = 0; i < input.length; i++) {
    if (stepToken(st, input[i] ?? "", input[i + 1])) i++;
  }
  return st.result.trim();
}

/** Read-only formatting never enters the editor or saved source. */
export function RhaiScript({ source }: { source: string }) {
  return (
    <div data-testid="rhai-script-highlighted">
      <PanelCode source={formatRhaiScript(source)} language="rhai" label="Rhai script" />
    </div>
  );
}
