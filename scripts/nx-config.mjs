// The workspace's Nx configuration as Nx itself resolves it, for every script and
// test that reads it.
//
// `nx.json` is a constant entry point holding `$schema` and `extends`, because Nx
// hashes `nx.json` into every task: an edit there would discard every cached result.
// What a person edits is the file it extends, `nx.base.json`. Nx resolves `extends`
// with `require.resolve` from the workspace root and merges one level shallowly —
// a top-level key `nx.json` keeps replaces the base's whole value — so this does the
// same, rather than each reader merging the two its own way. The installed Nx's own
// `readNxJson` is held to the same answer by `.github/ci-shape/nx-config.test.mjs`.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";

/** A configuration file's object, refused when it is valid JSON of any other shape. */
function readObject(path) {
  const value = JSON.parse(readFileSync(path, "utf8"));
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${path} is not a JSON object, so it is no Nx configuration`);
  }
  return value;
}

/** `nx.json`, with its `extends` refused unless absent or a non-empty string. */
function readEntry(workspace) {
  const path = join(workspace, "nx.json");
  const entry = readObject(path);
  if (Object.hasOwn(entry, "extends") && (typeof entry.extends !== "string" || !entry.extends)) {
    throw new Error(
      `${path} has an \`extends\` that is not a module path: ${JSON.stringify(entry.extends)}`,
    );
  }
  return entry;
}

const resolveBase = (workspace, base) =>
  createRequire(join(workspace, "package.json")).resolve(base, { paths: [workspace] });

/** The file holding the workspace's editable configuration: what `nx.json` extends, or `nx.json` itself. */
export function nxConfigPath(root) {
  const workspace = resolve(root);
  const { extends: base } = readEntry(workspace);
  return base ? resolveBase(workspace, base) : join(workspace, "nx.json");
}

/** `nx.json` merged over the configuration it extends, as Nx's `readNxJson` returns it. */
export function readNxConfig(root) {
  const workspace = resolve(root);
  const entry = readEntry(workspace);
  return entry.extends ? { ...readObject(resolveBase(workspace, entry.extends)), ...entry } : entry;
}
