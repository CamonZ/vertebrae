export interface SourceProblem {
  message: string;
  line: number | null;
}

export function problemText(problem: SourceProblem): string {
  return problem.line === null
    ? problem.message
    : `Line ${String(problem.line)}: ${problem.message}`;
}

const WHITESPACE = new Set([" ", "\t", "\n", "\r"]);
const ESCAPES = new Set(['"', "\\", "/", "b", "f", "n", "r", "t"]);
const NUMBER = /-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/y;
const HEX = /^[0-9a-fA-F]{4}$/;
const MAX_DEPTH = 512;

function errorOffset(text: string): number {
  let at = 0;

  const skipSpace = () => {
    while (at < text.length && WHITESPACE.has(text.charAt(at))) at += 1;
  };

  const literal = (word: string) => {
    for (const expected of word) {
      if (text.charAt(at) !== expected) return false;
      at += 1;
    }

    return true;
  };

  const number = () => {
    NUMBER.lastIndex = at;
    if (!NUMBER.test(text)) return false;

    at = NUMBER.lastIndex;
    return true;
  };

  const string = () => {
    at += 1;

    while (at < text.length) {
      const char = text.charAt(at);

      if (char === '"') {
        at += 1;
        return true;
      }

      if (char.charCodeAt(0) < 0x20) return false;

      if (char === "\\") {
        const escape = text.charAt(at + 1);

        if (escape === "u" && HEX.test(text.slice(at + 2, at + 6))) at += 6;
        else if (ESCAPES.has(escape)) at += 2;
        else return false;
      } else {
        at += 1;
      }
    }

    return false;
  };

  const sequence = (close: string, entry: () => boolean) => {
    at += 1;
    skipSpace();
    if (text.charAt(at) === close) {
      at += 1;
      return true;
    }

    for (;;) {
      if (!entry()) return false;

      skipSpace();
      const char = text.charAt(at);

      if (char === close) {
        at += 1;
        return true;
      }

      if (char !== ",") return false;
      at += 1;
    }
  };

  const value = (depth: number): boolean => {
    skipSpace();
    if (depth > MAX_DEPTH) return false;

    const char = text.charAt(at);

    if (char === "{") {
      return sequence("}", () => {
        skipSpace();
        if (text.charAt(at) !== '"' || !string()) return false;

        skipSpace();
        if (text.charAt(at) !== ":") return false;

        at += 1;
        return value(depth + 1);
      });
    }

    if (char === "[") return sequence("]", () => value(depth + 1));
    if (char === '"') return string();
    if (char === "t") return literal("true");
    if (char === "f") return literal("false");
    if (char === "n") return literal("null");

    return number();
  };

  if (value(0)) skipSpace();

  return at;
}

function describe(text: string, offset: number): string {
  if (offset >= text.length) return "The JSON ends before it is complete.";

  return `Unexpected “${text.charAt(offset)}”.`;
}

export function jsonSyntaxProblem(text: string): SourceProblem | null {
  try {
    JSON.parse(text);
    return null;
  } catch {
    const offset = errorOffset(text);
    const line = text.slice(0, offset).split("\n").length;

    return { message: describe(text, offset), line };
  }
}
