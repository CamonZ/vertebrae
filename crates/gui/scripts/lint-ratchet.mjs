#!/usr/bin/env node
// Strict lint ratchet for the GUI: violations of the strict ESLint rules and of
// tsconfig.strict.json may only go down. Each baseline records, per legacy
// file, how many violations it had when the ratchet was introduced.
//
//   node scripts/lint-ratchet.mjs eslint [--update]
//   node scripts/lint-ratchet.mjs tsc [--update]
//
// Check mode fails when a file or rule outside the baseline violates, when a
// recorded count grows, or when a count drops without the baseline being
// lowered. --update only lowers counts and drops clean entries; it refuses to
// record new violations. --init rewrites a baseline from scratch and exists
// only to bootstrap the ratchet; it is not a way to accept regressions.
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

const guiDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const toKey = (path) => relative(guiDir, path).split(sep).join("/");

const DESCRIPTIONS = {
  eslint:
    "Strict ESLint ratchet baseline: legacy file -> rule -> violation count. Counts may only go down; see scripts/lint-ratchet.mjs.",
  tsc: "Strict tsc ratchet baseline (tsconfig.strict.json): legacy file -> error count. Counts may only go down; see scripts/lint-ratchet.mjs.",
};

function baselinePath(tool) {
  return join(guiDir, `${tool}-ratchet-baseline.json`);
}

function readBaseline(tool) {
  return JSON.parse(readFileSync(baselinePath(tool), "utf8")).files;
}

function writeBaseline(tool, counts) {
  const files = Object.fromEntries(
    Object.keys(counts)
      .sort()
      .map((file) => [file, counts[file]]),
  );
  writeFileSync(
    baselinePath(tool),
    `${JSON.stringify({ description: DESCRIPTIONS[tool], files }, null, 2)}\n`,
  );
}

// Counts are { file: { bucket: n } }; tsc uses a single "tsc" bucket.
export function compare(current, baseline) {
  const regressions = [];
  const tightened = [];
  for (const [file, buckets] of Object.entries(current)) {
    for (const [bucket, count] of Object.entries(buckets)) {
      const allowed = baseline[file]?.[bucket] ?? 0;
      if (count > allowed) regressions.push({ file, bucket, count, allowed });
    }
  }
  for (const [file, buckets] of Object.entries(baseline)) {
    for (const [bucket, allowed] of Object.entries(buckets)) {
      const count = current[file]?.[bucket] ?? 0;
      if (count < allowed) tightened.push({ file, bucket, count, allowed });
    }
  }
  return { regressions, tightened };
}

export function lowered(current, baseline) {
  const next = {};
  for (const [file, buckets] of Object.entries(baseline)) {
    for (const [bucket, allowed] of Object.entries(buckets)) {
      const count = Math.min(current[file]?.[bucket] ?? 0, allowed);
      if (count > 0) (next[file] ??= {})[bucket] = count;
    }
  }
  return next;
}

async function eslintCounts() {
  // Lint with every strict rule active, including on baselined files.
  process.env.LINT_RATCHET_FULL = "1";
  const { ESLint } = await import("eslint");
  const { ratchetRules } = await import(join(guiDir, "eslint.config.js"));
  const eslint = new ESLint({ cwd: guiDir });
  const results = await eslint.lintFiles(["src"]);
  const counts = {};
  for (const result of results) {
    for (const message of result.messages) {
      if (message.severity !== 2 || !(message.ruleId in ratchetRules)) continue;
      const buckets = (counts[toKey(result.filePath)] ??= {});
      buckets[message.ruleId] = (buckets[message.ruleId] ?? 0) + 1;
    }
  }
  return { eslint, results, ratchetRules, counts };
}

function tscCounts() {
  const run = spawnSync(
    process.execPath,
    [join(guiDir, "node_modules/typescript/bin/tsc"), "-p", "tsconfig.strict.json", "--noEmit", "--pretty", "false"],
    { cwd: guiDir, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 },
  );
  if (run.error) throw run.error;
  const counts = {};
  const errorsByFile = {};
  const unattributed = [];
  for (const line of run.stdout.split("\n")) {
    const match = /^(.+?)\(\d+,\d+\): error TS\d+/.exec(line);
    if (!match) {
      if (/error TS\d+/.test(line)) unattributed.push(line);
      continue;
    }
    const file = toKey(join(guiDir, match[1]));
    counts[file] = { tsc: (counts[file]?.tsc ?? 0) + 1 };
    (errorsByFile[file] ??= []).push(line);
  }
  return { counts, errorsByFile, unattributed };
}

async function reportEslint(state, regressions) {
  const { eslint, results, ratchetRules } = state;
  const regressed = new Set(regressions.map(({ file, bucket }) => `${file}\0${bucket}`));
  // Show ordinary lint output plus every message for a regressed file/rule;
  // grandfathered messages within their recorded count stay hidden.
  const shown = results.map((result) => {
    const file = toKey(result.filePath);
    const messages = result.messages.filter(
      (message) =>
        !(message.ruleId in ratchetRules) || regressed.has(`${file}\0${message.ruleId}`),
    );
    const errorCount = messages.filter((message) => message.severity === 2).length;
    return {
      ...result,
      messages,
      errorCount,
      warningCount: messages.length - errorCount,
      fatalErrorCount: 0,
      fixableErrorCount: 0,
      fixableWarningCount: 0,
    };
  });
  const formatter = await eslint.loadFormatter("stylish");
  const output = await formatter.format(shown);
  if (output) console.log(output);
  return shown.some((result) => result.errorCount > 0);
}

async function main() {
  const [tool, flag] = process.argv.slice(2);
  if (!["eslint", "tsc"].includes(tool) || ![undefined, "--update", "--init"].includes(flag)) {
    console.error("usage: node scripts/lint-ratchet.mjs <eslint|tsc> [--update|--init]");
    process.exit(2);
  }
  const state = tool === "eslint" ? await eslintCounts() : tscCounts();
  if (flag === "--init") {
    writeBaseline(tool, state.counts);
    console.log(`Wrote ${tool} baseline with ${Object.keys(state.counts).length} files.`);
    return;
  }
  const baseline = readBaseline(tool);
  const { regressions, tightened } = compare(state.counts, baseline);
  let failed = false;

  if (tool === "eslint") {
    failed = await reportEslint(state, regressions);
  } else {
    for (const file of new Set(regressions.map(({ file }) => file))) {
      console.log(state.errorsByFile[file].join("\n"));
    }
    if (state.unattributed.length > 0) {
      console.log(state.unattributed.join("\n"));
      failed = true;
    }
  }

  if (regressions.length > 0) {
    failed = true;
    console.error(`\n${tool} ratchet: ${regressions.length} new strict violation group(s):`);
    for (const { file, bucket, count, allowed } of regressions) {
      console.error(`  ${file} ${bucket}: ${count} (baseline ${allowed})`);
    }
    console.error("Fix them; the baseline only records violations that predate the ratchet.");
  }
  if (tightened.length > 0) {
    if (flag === "--update" && regressions.length === 0) {
      writeBaseline(tool, lowered(state.counts, baseline));
      console.log(`${tool} ratchet: lowered ${tightened.length} baseline entr(ies).`);
    } else if (flag !== "--update") {
      failed = true;
      console.error(`\n${tool} ratchet: ${tightened.length} baseline entr(ies) improved:`);
      for (const { file, bucket, count, allowed } of tightened) {
        console.error(`  ${file} ${bucket}: ${count} (baseline ${allowed})`);
      }
      console.error(`Lock in the improvement: npm run ratchet:update (or bun run ratchet:update).`);
    }
  }
  if (failed) process.exit(1);
  if (regressions.length === 0 && tightened.length === 0) {
    console.log(`${tool} ratchet: no new strict violations.`);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
