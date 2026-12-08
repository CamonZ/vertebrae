import { readFileSync } from "node:fs";
import js from "@eslint/js";
import globals from "globals";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import tseslint from "typescript-eslint";

const ruleTable = (configs) =>
  Object.assign({}, ...configs.map((config) => config.rules ?? {}));
const recommendedRules = ruleTable(tseslint.configs.recommended);

// Strict lint ratchet: every rule above the previous `recommended` floor.
// New files get all of them. Files in eslint-ratchet-baseline.json predate the
// ratchet and have only their recorded rules disabled here, so editors stay
// quiet on legacy code. `npm run lint` (scripts/lint-ratchet.mjs) lints with
// the baseline ignored and fails when a recorded count grows, a new file or
// rule appears, or a count drops without the baseline being lowered.
export const ratchetRules = {
  ...Object.fromEntries(
    Object.entries(ruleTable(tseslint.configs.strictTypeChecked)).filter(
      ([name, level]) =>
        level !== "off" &&
        JSON.stringify(recommendedRules[name]) !== JSON.stringify(level),
    ),
  ),
  "@typescript-eslint/switch-exhaustiveness-check": "error",
  "@typescript-eslint/no-explicit-any": "error",
  "@typescript-eslint/no-non-null-assertion": "error",
  complexity: ["error", { max: 10 }],
  "max-depth": ["error", { max: 3 }],
  "max-lines": ["error", { max: 300, skipBlankLines: true, skipComments: true }],
};

const baseline =
  process.env.LINT_RATCHET_FULL === "1"
    ? {}
    : JSON.parse(
        readFileSync(new URL("./eslint-ratchet-baseline.json", import.meta.url), "utf8"),
      ).files;

export default tseslint.config(
  { ignores: ["dist"] },
  {
    extends: [js.configs.recommended, ...tseslint.configs.strictTypeChecked],
    files: ["**/*.{ts,tsx}"],
    languageOptions: {
      ecmaVersion: 2020,
      globals: globals.browser,
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    plugins: {
      "react-hooks": reactHooks,
      "react-refresh": reactRefresh,
    },
    rules: {
      ...reactHooks.configs.recommended.rules,
      "react-refresh/only-export-components": [
        "warn",
        { allowConstantExport: true },
      ],
      ...ratchetRules,
    },
  },
  ...Object.entries(baseline).map(([file, rules]) => ({
    files: [file],
    rules: Object.fromEntries(Object.keys(rules).map((rule) => [rule, "off"])),
  })),
);
