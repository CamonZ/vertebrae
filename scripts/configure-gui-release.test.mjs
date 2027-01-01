import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { configureGuiRelease } from "./configure-gui-release.mjs";

test("writes the GUI version and keeps the rest of the configuration", async () => {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-gui-release-"));
  const configPath = join(directory, "tauri.conf.json");
  const config = { version: "0.1.0", bundle: { active: true } };
  await writeFile(configPath, JSON.stringify(config));

  try {
    configureGuiRelease({ configPath, version: "1.2.3" });

    assert.deepEqual(JSON.parse(await readFile(configPath, "utf8")), {
      ...config,
      version: "1.2.3",
    });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
