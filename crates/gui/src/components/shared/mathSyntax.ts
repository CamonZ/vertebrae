import type { Extension as FromMarkdownExtension } from "mdast-util-from-markdown";
import type {
  Construct,
  Extension,
  State,
  TokenizeContext,
} from "micromark-util-types";
import type {} from "remark-parse";
import type { Processor } from "unified";

declare module "micromark-util-types" {
  interface TokenTypeMap {
    chatMath: "chatMath";
    chatMathData: "chatMathData";
  }
}

interface MathMatch {
  /** Offset just past the closing delimiter. */
  end: number;
  display: boolean;
}

const CLOSERS = { "\\(": "\\)", "\\[": "\\]", $$: "$$", $: "$" } as const;
type Opener = keyof typeof CLOSERS;

/** A line that ends the paragraph an expression has to close in. */
const PARAGRAPH_BREAK = /[ \t>]*(?:\r|\n|$|`{3}|~{3})/y;
/** The rest of a link label: `\[…\]` inside one is Markdown's escaped brackets. */
const REST_OF_LINK_LABEL = /(?:\\.|[^[\]\\\r\n])*\][([]/y;
const REST_OF_LINE_BLANK = /[ \t]*(?:\r|\n|$)/y;

/** Whether `source` has any delimiter worth parsing for. */
export const mayContainMath = (source: string): boolean =>
  /\$|\\[([]/.test(source);

const matchesAt = (pattern: RegExp, source: string, index: number): boolean => {
  pattern.lastIndex = index;
  return pattern.test(source);
};

function openerAt(source: string, index: number): Opener | null {
  const pair = source.slice(index, index + 2);
  if (pair === "\\(" || pair === "\\[" || pair === "$$") return pair;
  return source.charAt(index) === "$" ? "$" : null;
}

function isEscaped(source: string, index: number): boolean {
  let start = index;
  while (source.charAt(start - 1) === "\\") start--;
  return (index - start) % 2 === 1;
}

/** Whether text delimited by dollars is math; the bracket forms are explicit. */
function isMathBody(
  opener: Opener,
  body: string,
  before: string,
  after: string
): boolean {
  if (!body.trim()) return false;
  if (opener === "$$") return before !== "$" && after !== "$";
  return opener !== "$" || isDollarMath(body, before, after);
}

/** Whether `$body$` reads as math rather than prices, shell variables or a link label. */
function isDollarMath(body: string, before: string, after: string): boolean {
  if (
    body !== body.trim() ||
    /[\p{L}\p{N}]/u.test(before) ||
    /[\d$]/.test(after)
  )
    return false;
  if (body.includes("](") || /[^\\^_][-–/(,:]$/.test(body)) return false;
  if (/[A-Za-z_]/.test(after) && /^\{?[A-Za-z_]\w/.test(body)) return false;
  // "$10 or 20$": an amount followed by plain words.
  const plain = body.replace(/\\[A-Za-z]+\s*(?:\{[^{}]*\})?/g, "");
  return !(/^\d/.test(body) && /[\s,;(/][A-Za-z]{2,}/.test(plain));
}

function closerIndex(
  source: string,
  from: number,
  opener: Opener
): number | null {
  const closer = CLOSERS[opener];
  for (let i = from; i < source.length; i++) {
    if (source.startsWith(closer, i)) return i;
    const char = source.charAt(i);
    // Code spans outrank math, and so does the end of the paragraph.
    if (char === "`") return null;
    if (
      char === "\n" &&
      (opener === "$" || matchesAt(PARAGRAPH_BREAK, source, i + 1))
    )
      return null;
    if (char !== "\\") continue;
    const nested = source.slice(i, i + 2);
    if (nested === "\\[" || nested === opener) return null;
    i++;
  }
  return null;
}

/**
 * The complete math expression opening at `index`, or null. Everything that
 * reads chat Markdown decides through this, so an unfinished or ambiguous
 * delimiter stays ordinary text everywhere.
 */
export function matchMath(source: string, index: number): MathMatch | null {
  const opener = openerAt(source, index);
  if (!opener || isEscaped(source, index)) return null;
  const from = index + opener.length;
  const close = closerIndex(source, from, opener);
  if (close === null) return null;
  const body = source.slice(from, close);
  const end = close + opener.length;
  if (!isMathBody(opener, body, source.charAt(index - 1), source.charAt(end)))
    return null;
  if (opener === "\\[" && matchesAt(REST_OF_LINK_LABEL, source, end))
    return null;
  return { end, display: opener === "\\[" || opener === "$$" };
}

/** Split a matched expression into its TeX and its kind. */
export function parseMath(raw: string): { tex: string; display: boolean } {
  const size = openerAt(raw, 0)?.length ?? 0;
  return {
    tex: raw.slice(size, raw.length - size),
    display: matchMath(raw, 0)?.display ?? false,
  };
}

const isLineEnding = (code: number | null): boolean =>
  code !== null && code < -2;

/**
 * Consume the expression `matchMath` finds in `source`. Looking ahead there
 * keeps an unclosed delimiter from swallowing the blocks that follow it.
 */
function mathConstruct(source: string, flow: boolean): Construct {
  function tokenize(
    this: TokenizeContext,
    ...[effects, ok, nok]: Parameters<Construct["tokenize"]>
  ): State {
    // eslint-disable-next-line @typescript-eslint/no-this-alias -- micromark binds its context to `this`
    const context = this;
    let end = 0;

    const start: State = (code) => {
      const match = matchMath(source, context.now().offset);
      if (
        !match ||
        (flow &&
          !(match.display && matchesAt(REST_OF_LINE_BLANK, source, match.end)))
      )
        return nok(code);
      if (flow && context.interrupt) return ok(code);
      end = match.end;
      effects.enter("chatMath");
      return between(code);
    };

    const between: State = (code) => {
      if (context.now().offset >= end) {
        effects.exit("chatMath");
        return flow ? trailing(code) : ok(code);
      }
      if (code === null) return nok(code);
      if (isLineEnding(code)) {
        effects.enter("lineEnding");
        effects.consume(code);
        effects.exit("lineEnding");
        return lineStart;
      }
      effects.enter("chatMathData");
      return data(code);
    };

    const lineStart: State = (code) =>
      flow && context.parser.lazy[context.now().line]
        ? nok(code)
        : between(code);

    const data: State = (code) => {
      if (code === null || isLineEnding(code) || context.now().offset >= end) {
        effects.exit("chatMathData");
        return between(code);
      }
      effects.consume(code);
      return data;
    };

    const trailing: State = (code) => {
      if (code === null || isLineEnding(code)) return ok(code);
      effects.enter("whitespace");
      return whitespace(code);
    };

    const whitespace: State = (code) => {
      if (code === null || isLineEnding(code)) {
        effects.exit("whitespace");
        return ok(code);
      }
      effects.consume(code);
      return whitespace;
    };

    return start;
  }
  return { name: "chatMath", tokenize, concrete: flow };
}

const DOLLAR = 36;
const BACKSLASH = 92;

function mathSyntax(source: string): Extension {
  const flow = mathConstruct(source, true);
  const text = mathConstruct(source, false);
  return {
    flow: { [DOLLAR]: flow, [BACKSLASH]: flow },
    text: { [DOLLAR]: text, [BACKSLASH]: text },
  };
}

/** Math becomes `<span data-math>` holding its untouched source. */
const mathFromMarkdown: FromMarkdownExtension = {
  enter: {
    chatMath(token) {
      const value = this.sliceSerialize(token);
      this.enter(
        {
          type: "inlineCode",
          value,
          data: {
            hName: "span",
            hProperties: { dataMath: "" },
            hChildren: [{ type: "text", value }],
          },
        },
        token
      );
    },
  },
  exit: {
    chatMath(token) {
      this.exit(token);
    },
  },
};

/** Remark plugin for `\(…\)`, `$…$`, `\[…\]` and `$$…$$`. `source` is the exact text being parsed. */
export function remarkChatMath(this: Processor, source: string): void {
  const data = this.data();
  // Micromark drops a byte order mark before it counts offsets.
  (data.micromarkExtensions ??= []).push(
    mathSyntax(source.replace(/^\uFEFF/, ""))
  );
  (data.fromMarkdownExtensions ??= []).push(mathFromMarkdown);
}
