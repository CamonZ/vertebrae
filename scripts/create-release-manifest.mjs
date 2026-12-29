#!/usr/bin/env node

// Build the signed channel pointer for component update clients. Every
// component entry is signed independently, then the complete pointer is signed
// again.
// Artifact filenames include the version/build/target and are never reused.

import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { writeFile } from "node:fs/promises";

const args = new Map();
const extraComponents = [];
const legacyComponents = ["gui", "cli", "daemon", "gate", "scorer"];
for (let index = 2; index < process.argv.length; index += 1) {
  const argument = process.argv[index];
  if (!argument.startsWith("--")) throw new Error(`unexpected argument: ${argument}`);
  const value = process.argv[++index];
  if (!value || value.startsWith("--")) throw new Error(`missing value for ${argument}`);
  if (argument === "--component") {
    const separator = value.indexOf("=");
    const name = value.slice(0, separator);
    if (separator < 0 || !/^[a-z][a-z0-9-]*$/.test(name) || separator === value.length - 1) {
      throw new Error("--component must be name=path");
    }
    extraComponents.push([name, value.slice(separator + 1)]);
  } else {
    args.set(argument.slice(2), value);
  }
}

const channel = args.get("channel");
const version = args.get("version");
const build = args.get("build");
const target = args.get("target");
const output = args.get("output");
const baseUrl = args.get("base-url");
const privateKey = process.env.VTB_UPDATE_PRIVATE_KEY;
const publicKey = process.env.VTB_UPDATE_PUBLIC_KEY;
if (!channel || !["master", "release"].includes(channel)) throw new Error("--channel must be master or release");
if (!version || !build || !target || !output || !baseUrl || !privateKey || !publicKey) {
  throw new Error("--version, --build, --target, --base-url, --output, VTB_UPDATE_PRIVATE_KEY, and VTB_UPDATE_PUBLIC_KEY are required");
}

const format = args.get("format") ?? "v2";
if (!["v2", "legacy-four", "legacy-five"].includes(format)) {
  throw new Error(`unsupported manifest format: ${format}`);
}
const signingKey = createPrivateKey(privateKey);
const signingPublicKey = createPublicKey(signingKey).export({ type: "spki", format: "der" });
const advertisedKey = publicKey.includes("BEGIN PUBLIC KEY")
  ? createPublicKey(publicKey).export({ type: "spki", format: "der" })
  : Buffer.from(publicKey, "base64");
if (signingKey.asymmetricKeyType !== "ed25519" ||
    !(advertisedKey.equals(signingPublicKey) || advertisedKey.equals(signingPublicKey.subarray(-32)))) {
  throw new Error("Component signing keys must be a matching Ed25519 key pair");
}

const names = format === "legacy-four" ? legacyComponents.slice(0, 4) : legacyComponents;
const inputs = names.map((name) => [name, args.get(name)]);
if (format === "v2") {
  const daemonRelease = args.get("daemon-release");
  if (!daemonRelease) throw new Error("--daemon-release is required");
  checkDaemonRelease(JSON.parse(readFileSync(daemonRelease, "utf8")));
  inputs.push(["daemon-release", daemonRelease], ...extraComponents);
}
const components = Object.create(null);
for (const [name, path] of inputs) {
  if (!path) throw new Error(`missing artifact for ${name}`);
  if (Object.hasOwn(components, name)) throw new Error(`duplicate component: ${name}`);
  const bytes = readFileSync(path);
  const metadata = {
    version,
    build,
    target,
    url: `${baseUrl.replace(/\/$/, "")}/${path.split(/[\\/]/).pop()}`,
    sha256: createHash("sha256").update(bytes).digest("hex"),
    size: bytes.length,
    signature: "",
    public_key: publicKey,
  };
  metadata.signature = sign(null, Buffer.from(signaturePayload(name, metadata)), signingKey).toString("base64");
  components[name] = metadata;
}

const manifest = {
  schema: format === "v2" ? 2 : 1,
  channel,
  generated_at: new Date().toISOString(),
  components,
  signature: null,
  public_key: publicKey,
};
manifest.signature = sign(null, Buffer.from(manifestPayload(manifest)), signingKey).toString("base64");
const manifestJson = `${JSON.stringify(manifest, null, 2)}\n`;
if (Buffer.byteLength(manifestJson) > 1024 * 1024) {
  throw new Error("Component manifest exceeds the updater's 1 MiB size limit");
}
await writeFile(output, manifestJson);

// What `vtb-daemon release-info` printed must describe this release: updaters
// decide from it whether they may start the daemon.
function checkDaemonRelease(release) {
  if (release?.document !== 1) throw new Error("unsupported daemon release document");
  if (release.version !== version || release.build !== build) {
    throw new Error(`daemon release is ${release.version} (${release.build}), expected ${version} (${build})`);
  }
  for (const field of ["readiness_probe", "chat_protocol", "storage_schema"]) {
    if (!Number.isInteger(release[field]) || release[field] < 1) {
      throw new Error(`daemon release has no valid ${field}`);
    }
  }
}

function signaturePayload(component, artifact) {
  return `vertebrae-artifact-v1\ncomponent=${component}\nversion=${artifact.version}\nbuild=${artifact.build}\ntarget=${artifact.target}\nurl=${artifact.url}\nsha256=${artifact.sha256}\nsize=${artifact.size}\n`;
}

function manifestPayload(value) {
  if (value.schema === 2) {
    const entries = Object.keys(value.components).sort().map((name) => {
      const artifact = value.components[name];
      return [
        name, artifact.version, artifact.build, artifact.target, artifact.url,
        artifact.sha256, artifact.size, artifact.signature, artifact.public_key,
      ];
    });
    return JSON.stringify(["vertebrae-manifest-v2", value.schema, value.channel, value.generated_at, value.public_key, entries]);
  }
  let payload = `vertebrae-manifest-v1\nschema=${value.schema}\nchannel=${value.channel}\ngenerated_at=${value.generated_at}\n`;
  for (const component of legacyComponents) {
    const artifact = value.components[component];
    if (artifact) payload += signaturePayload(component, artifact);
  }
  return payload;
}
