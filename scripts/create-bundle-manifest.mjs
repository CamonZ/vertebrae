#!/usr/bin/env node

// Build the signed manifest of one release: the three installation packages and
// what their daemon can read. docs/releases.md describes the format.

import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const MACOS = "aarch64-apple-darwin";
const LINUX = "x86_64-unknown-linux-gnu";
const BUNDLES = [
  { distribution: "desktop", target: MACOS, extension: "dmg" },
  { distribution: "headless", target: MACOS, extension: "tar.gz" },
  { distribution: "headless", target: LINUX, extension: "tar.gz" },
];
const DAEMON_FIELDS = ["readiness_probe", "chat_protocol", "storage_schema"];

const args = new Map();
for (let index = 2; index < process.argv.length; index += 2) {
  const [argument, value] = process.argv.slice(index, index + 2);
  if (!argument.startsWith("--")) throw new Error(`unexpected argument: ${argument}`);
  if (!value || value.startsWith("--")) throw new Error(`missing value for ${argument}`);
  args.set(argument.slice(2), value);
}

const channel = required("channel");
const version = required("version");
const build = required("build");
const input = required("input");
const baseUrl = required("base-url").replace(/\/$/, "");
const output = required("output");
if (!["master", "release"].includes(channel)) throw new Error("--channel must be master or release");

const publicKey = process.env.VTB_UPDATE_PUBLIC_KEY;
const signingKey = readSigningKey(process.env.VTB_UPDATE_PRIVATE_KEY, publicKey);

const manifest = {
  schema: 1,
  channel,
  version,
  build,
  generated_at: new Date().toISOString(),
  daemon: readDaemonRelease(),
  bundles: BUNDLES.map(describeBundle),
  public_key: publicKey,
};
writeFileSync(output, `${JSON.stringify({ ...manifest, signature: signText(manifestPayload(manifest)) }, null, 2)}\n`);

function required(name) {
  const value = args.get(name);
  if (!value) throw new Error(`--${name} is required`);
  return value;
}

function readSigningKey(privateKey, advertised) {
  if (!privateKey || !advertised) {
    throw new Error("VTB_UPDATE_PRIVATE_KEY and VTB_UPDATE_PUBLIC_KEY are required");
  }

  const key = createPrivateKey(privateKey);
  const derived = createPublicKey(key).export({ type: "spki", format: "der" });
  const expected = advertised.includes("BEGIN PUBLIC KEY")
    ? createPublicKey(advertised).export({ type: "spki", format: "der" })
    : Buffer.from(advertised, "base64");
  if (key.asymmetricKeyType !== "ed25519" ||
      !(expected.equals(derived) || expected.equals(derived.subarray(-32)))) {
    throw new Error("Bundle signing keys must be a matching Ed25519 key pair");
  }
  return key;
}

// Updaters decide from these numbers whether they may start the daemon, so
// every target must have built the same one, for this release.
function readDaemonRelease() {
  const [daemon, ...others] = [MACOS, LINUX].map((target) => {
    const release = JSON.parse(readFileSync(join(input, `daemon-release-${target}.json`), "utf8"));
    if (release?.document !== 1) throw new Error("unsupported daemon release document");
    if (release.version !== version || release.build !== build) {
      throw new Error(`daemon release is ${release.version} (${release.build}), expected ${version} (${build})`);
    }

    return Object.fromEntries(DAEMON_FIELDS.map((field) => {
      const value = release[field];
      if (!Number.isInteger(value) || value < 1) throw new Error(`daemon release has no valid ${field}`);
      return [field, value];
    }));
  });

  if (others.some((other) => DAEMON_FIELDS.some((field) => other[field] !== daemon[field]))) {
    throw new Error("the daemons of this release differ between targets");
  }
  return daemon;
}

function describeBundle({ distribution, target, extension }) {
  const name = `vertebrae-${distribution}-${version}-${build}-${target}.${extension}`;
  const bytes = readFileSync(join(input, name));
  const bundle = {
    distribution,
    target,
    url: `${baseUrl}/${name}`,
    sha256: createHash("sha256").update(bytes).digest("hex"),
    size: bytes.length,
  };
  return { ...bundle, signature: signText(bundlePayload(bundle)) };
}

// The artifact payload that installed updaters already verify.
function bundlePayload({ distribution, target, url, sha256, size }) {
  return `vertebrae-artifact-v1\ncomponent=${distribution}\nversion=${version}\nbuild=${build}\ntarget=${target}\nurl=${url}\nsha256=${sha256}\nsize=${size}\n`;
}

function manifestPayload({ schema, generated_at, daemon, bundles }) {
  return JSON.stringify([
    "vertebrae-bundles-v1", schema, channel, version, build, generated_at, publicKey,
    DAEMON_FIELDS.map((field) => daemon[field]),
    bundles.map(({ distribution, target, url, sha256, size, signature }) =>
      [distribution, target, url, sha256, size, signature]),
  ]);
}

function signText(text) {
  return sign(null, Buffer.from(text), signingKey).toString("base64");
}
