// The workspace's Nx configuration as Nx itself resolves it, for every script and
// test that reads it.
//
// `nx.json` is a constant entry point holding `$schema` and `extends`, because Nx
// hashes `nx.json` into every task: an edit there would discard every cached result.
// What a person edits is the file it extends, `nx.base.json`. Nx resolves `extends`
// with `require.resolve` from the workspace root and merges one level shallowly —
// a top-level key `nx.json` keeps replaces the base's whole value — so this does the
// same, rather than each reader merging the two its own way.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";

const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));

/** The file holding the workspace's editable configuration: what `nx.json` extends, or `nx.json` itself. */
export function nxConfigPath(root) {
  const workspace = resolve(root);
  const entry = join(workspace, "nx.json");
  const { extends: base } = readJson(entry);
  return base
    ? createRequire(join(workspace, "package.json")).resolve(base, { paths: [workspace] })
    : entry;
}

/** `nx.json` merged over the configuration it extends, as Nx's `readNxJson` returns it. */
export function readNxConfig(root) {
  const entry = readJson(join(root, "nx.json"));
  return entry.extends ? { ...readJson(nxConfigPath(root)), ...entry } : entry;
}
