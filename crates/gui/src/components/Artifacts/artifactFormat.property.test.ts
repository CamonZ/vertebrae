import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  artifactFormat,
  presentationFor,
  sourceProblem,
  type ArtifactFormat,
} from "./artifactFormat";
import { jsonSyntaxProblem } from "./jsonSyntax";

const EXTENSIONS = [
  "md",
  "MD",
  "markdown",
  "json",
  "html",
  "HTM",
  "yaml",
  "yml",
  "rs",
  "txt",
] as const;

const PLAIN_FORMATS = new Map<string, ArtifactFormat>([
  ["md", "markdown"],
  ["markdown", "markdown"],
  ["html", "html"],
  ["htm", "html"],
  ["json", "json"],
]);

const DIAGRAM_EXTENSIONS = new Map<string, readonly string[]>([
  [".statechart", ["json"]],
  [".flow", ["json", "yaml", "yml"]],
]);

function expectedFormat(
  compound: string,
  extension: string | null
): ArtifactFormat {
  const kind = compound.toLowerCase();
  const ext = extension?.toLowerCase() ?? "";

  if (DIAGRAM_EXTENSIONS.get(kind)?.includes(ext)) {
    return kind === ".flow" ? "flow" : "statechart";
  }

  return PLAIN_FORMATS.get(ext) ?? "code";
}

const jsonValue = gs.oneOf<unknown>(
  gs.integers({ minValue: -1000, maxValue: 1000 }),
  gs.text({ maxSize: 6 }),
  gs.booleans(),
  gs.just(null),
  gs.arrays(gs.integers({ minValue: 0, maxValue: 9 }), { maxSize: 4 }),
  gs
    .arrays(gs.text({ maxSize: 4 }), { maxSize: 3 })
    .map((keys) =>
      Object.fromEntries(
        keys.map((key, index) => [key, [index, { nested: key }]])
      )
    )
);

describe("artifact format", () => {
  test("follows an independent table of filenames", () => {
    hegel.test(
      (tc) => {
        const folder = tc.draw(gs.sampledFrom(["", "notes/", "a.b/c/"]));
        const stem = tc.draw(gs.text({ maxSize: 12 })).replace(/[./]/g, "");
        const compound = tc.draw(
          gs.sampledFrom(["", ".statechart", ".flow", ".Flow"])
        );
        const extension = tc.draw(gs.optional(gs.sampledFrom(EXTENSIONS)));

        const filename = extension
          ? `${folder}n${stem}${compound}.${extension}`
          : `${folder}n${stem}`;
        const presentation = presentationFor(filename);

        expect(artifactFormat({ filename, metadata: null })).toBe(
          expectedFormat(compound, extension)
        );
        expect(artifactFormat({ filename, metadata: presentation })).toBe(
          expectedFormat(compound, extension)
        );
        expect(presentation).toMatchObject({
          version: 1,
          origin: "gui",
          presentation: "rendered",
        });
      },
      { testCases: 300 }
    );
  });

  test("prefers saved metadata over the filename", () => {
    const metadata = { ...presentationFor("x.md"), format: "json" };

    expect(artifactFormat({ filename: "notes.md", metadata })).toBe("json");
    expect(artifactFormat({ filename: ".md", metadata: null })).toBe("code");
  });

  test("blocks saving only sources the format cannot read", () => {
    expect(sourceProblem("markdown", "{")).toBeNull();
    expect(sourceProblem("json", '{"a": 1}')).toBeNull();
    expect(sourceProblem("json", "{")).toMatchObject({ line: 1 });
    expect(sourceProblem("statechart", '{"states": 1}')).toMatchObject({
      line: null,
    });
    expect(sourceProblem("flow", "parts: [")).not.toBeNull();
  });
});

describe("JSON syntax problems", () => {
  test("agree with JSON.parse on arbitrary text", () => {
    hegel.test(
      (tc) => {
        const text = tc.draw(
          gs.oneOf(
            gs.text({ maxSize: 24 }),
            jsonValue.map((value) => JSON.stringify(value))
          )
        );
        let parses = true;

        try {
          JSON.parse(text);
        } catch {
          parses = false;
        }

        expect(jsonSyntaxProblem(text) === null).toBe(parses);
      },
      { testCases: 300 }
    );
  });

  test("point at the line where a stray token was inserted", () => {
    hegel.test(
      (tc) => {
        const lines = JSON.stringify(tc.draw(jsonValue), null, 2).split("\n");
        const target = tc.draw(
          gs.integers({ minValue: 0, maxValue: lines.length - 1 })
        );
        const token = tc.draw(gs.sampledFrom(["@", "}", "#", "'x'"]));

        const broken = lines.map((line, index) => {
          if (index !== target) return line;

          const indent = line.length - line.trimStart().length;
          return `${line.slice(0, indent)}${token}${line.slice(indent)}`;
        });

        expect(jsonSyntaxProblem(broken.join("\n"))?.line).toBe(target + 1);
      },
      { testCases: 300 }
    );
  });

  test("report an unfinished document on its last line", () => {
    expect(jsonSyntaxProblem('{\n  "a": [1,\n  2')).toEqual({
      message: "The JSON ends before it is complete.",
      line: 3,
    });
  });
});
