#!/usr/bin/env node

import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export function configureGuiRelease({ configPath, version }) {
  const config = JSON.parse(readFileSync(configPath, "utf8"));
  config.version = version;
  writeFileSync(configPath, `${JSON.stringify(config, null, 2)}\n`);
}

function main() {
  const configPath = process.argv[2] ?? "src-tauri/tauri.conf.json";
  const version = process.env.UPDATE_VERSION;
  if (!version) throw new Error("UPDATE_VERSION is required");
  configureGuiRelease({ configPath, version });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
