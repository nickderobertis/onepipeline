// scripts/nx-config.mjs restates how Nx resolves `nx.json`'s `extends`; this holds it to
// the installed Nx's own `readNxJson`, on this workspace and on the cases a restatement
// could get wrong, so an Nx upgrade that changes the merge fails here first.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { nxConfigPath, readNxConfig } from "../../scripts/nx-config.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const { readNxJson } = createRequire(join(root, "package.json"))("nx/src/config/nx-json.js");

function workspace(t, files) {
  const dir = mkdtempSync(join(process.env.ONEPIPELINE_NODE_SCRATCH_DIR ?? tmpdir(), "nx-config-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const [path, value] of Object.entries(files)) {
    mkdirSync(join(dir, path, ".."), { recursive: true });
    writeFileSync(join(dir, path), typeof value === "string" ? value : JSON.stringify(value));
  }
  return dir;
}

test("this workspace's configuration is what Nx reads, and its editable file is nx.base.json", () => {
  assert.deepEqual(readNxConfig(root), readNxJson(root));
  assert.equal(nxConfigPath(root), join(root, "nx.base.json"));
});

test("an extended configuration merges as Nx merges it, nx.json winning each top-level key whole", (t) => {
  const dir = workspace(t, {
    "nx.json": { extends: "./config/base.json", defaultBase: "entry", namedInputs: { kept: ["a"] } },
    "config/base.json": { defaultBase: "base", namedInputs: { dropped: ["b"] }, targetDefaults: { lint: { cache: true } } },
  });
  const merged = readNxConfig(dir);
  assert.deepEqual(merged, readNxJson(dir));
  assert.equal(merged.defaultBase, "entry");
  assert.deepEqual(merged.namedInputs, { kept: ["a"] }, "a key nx.json keeps replaces the base's whole value");
  assert.deepEqual(merged.targetDefaults, { lint: { cache: true } });
  assert.equal(nxConfigPath(dir), join(dir, "config/base.json"));
  assert.equal(nxConfigPath(`${dir}/./`), join(dir, "config/base.json"), "a relative or unnormalised root resolves alike");
});

test("an nx.json that extends nothing is the configuration and the editable file", (t) => {
  const dir = workspace(t, { "nx.json": { defaultBase: "main" } });
  assert.deepEqual(readNxConfig(dir), readNxJson(dir));
  assert.equal(nxConfigPath(dir), join(dir, "nx.json"));
});

test("a configuration that is not an object, or an extends that is no module path, is refused", (t) => {
  for (const [files, said] of [
    [{ "nx.json": "[]" }, /nx\.json is not a JSON object/],
    [{ "nx.json": "false" }, /nx\.json is not a JSON object/],
    [{ "nx.json": { extends: "./base.json" }, "base.json": "null" }, /base\.json is not a JSON object/],
    [{ "nx.json": { extends: false } }, /`extends` that is not a module path: false/],
    [{ "nx.json": { extends: "" } }, /`extends` that is not a module path: ""/],
    [{ "nx.json": { extends: "./missing.json" } }, /Cannot find module '\.\/missing\.json'/],
  ]) {
    const dir = workspace(t, files);
    assert.throws(() => readNxConfig(dir), said, JSON.stringify(files));
  }
});
