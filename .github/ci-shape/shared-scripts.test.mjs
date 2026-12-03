// Upstream-owned copies: the cache reader, version 12, at dero-skills
// 6ba469d669edbda120afae3eabb764466f13eed9; the cache prune at
// 270bea5d287f6fe6a844fd6b882922eacadf6ecf; version-free inputs at
// 63e071b72420bd6737226a50cb8a7a7760cc73a4; figures, version 15, at
// 6ba469d669edbda120afae3eabb764466f13eed9; the coverage merge, version 2, at
// 2cf5ec7ab8d2353f4c67bb1518b9984ffb8491a0; the coverage unit, version 4, at
// c09ad0892506668343aaf4a083e653044db7266e.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const upstream = {
  "scripts/actions-budget-figures.sh": "e2db86a8597cdfb86f98aa375aa9632fca0fe912a3b030783248a767a6be815b",
  "scripts/actions-cache-prune.mjs": "4c7bfd986ddb7e59b395a00eb3bb74892b44b76234d0c2a61d63ddf7a49b37a7",
  "scripts/coverage-merge.mjs": "1fbe006859079d27738cefceddef22e1132c7932f1a6ee5cabc2f6eb265091ef",
  "scripts/coverage-unit.sh": "09573dbe8319eaf635b25c93a7261c8e6e947913070f9360a907024d09f5bdd5",
  "scripts/nx-remote-cache.mjs": "c8f67abb1d97401c44757eb81896c4efc909017b0be508c48980049e79ceb7a9",
  "scripts/nx-version-free-inputs.mjs": "fdd4f59fc98a0073dbefdbaa0f08f4b58432bbf8e55d315865f951e0151b19b2",
};
for (const [path, digest] of Object.entries(upstream)) {
  test(`${path} is byte-identical to the pinned upstream commit`, () => {
    const bytes = readFileSync(new URL(`../../${path}`, import.meta.url));
    assert.equal(createHash("sha256").update(bytes).digest("hex"), digest);
    const lines = bytes.toString().split("\n");
    const header = lines.findIndex((line) => /sha256: [a-f0-9]{64}$/.test(line));
    assert.ok(header > 0);
    assert.equal(
      createHash("sha256").update(lines.slice(header + 1).join("\n")).digest("hex"),
      lines[header].split(": ").at(-1),
    );
  });
}

for (const path of ["scripts/coverage-merge.mjs", "scripts/coverage-unit.sh"]) {
  test(`${path} is named by its .versions file at its own version`, () => {
    const text = readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
    const version = text.match(/^(?:#|\/\/) version: (\d+)$/m)?.[1];
    const digest = text.match(/^(?:#|\/\/) sha256: ([a-f0-9]{64})$/m)?.[1];
    assert.ok(version && digest, `${path} has lost its version or sha256 header`);
    const versions = readFileSync(new URL(`../../${path.replace(/\.[^.]+$/, ".versions")}`, import.meta.url), "utf8");
    assert.ok(
      versions.split("\n").some((line) => line === `${version} ${digest}`),
      `${path}: no entry "${version} ${digest}" in its .versions file`,
    );
  });
}

test("formatter and linter exclusions add only the digest-guarded upstream copies", async () => {
  const { execFileSync } = await import("node:child_process");
  const { parse } = await import("yaml");
  const base = (path) => execFileSync("git", ["show", `96c876ab:${path}`], { encoding: "utf8" });
  const current = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
  const exact = ["scripts/actions-cache-prune.mjs", "scripts/coverage-merge.mjs", "scripts/coverage-unit.sh", "scripts/nx-remote-cache.mjs", "scripts/nx-version-free-inputs.mjs"];
  const before = parse(base("llmlint.yml"));
  const after = parse(current("llmlint.yml"));
  assert.deepEqual(after.files.exclude.filter((p) => !before.files.exclude.includes(p)), exact);
  after.files.exclude = after.files.exclude.filter((p) => !exact.includes(p));
  // The graph-uniformity rule followed the workspace configuration into `nx.base.json` after
  // this was pinned: a wider scope, never a looser one, so exactly that file is set aside.
  const uniform = after.rules.find((rule) => rule.name === "new_projects_keep_the_graph_uniform");
  assert.ok(uniform.files.include.includes("nx.base.json"), "the graph-uniformity rule no longer reads nx.base.json");
  uniform.files.include = uniform.files.include.filter((p) => p !== "nx.base.json");
  assert.deepEqual(after, before, "no other lint rule or setting may be loosened");
  const biome = JSON.parse(current("biome.jsonc").split("\n").filter((line) => !line.trim().startsWith("//")).join("\n"));
  assert.deepEqual(biome.files.includes.filter((p) => p.startsWith("!!")), exact.map((p) => `!!${p}`));
  // The two coverage test projects and the gate preflight's joined the format and lint scope
  // after this was pinned.
  biome.files.includes = biome.files.includes.filter(
    (p) => !p.startsWith("!!") && !p.startsWith("tests/coverage_") && !p.startsWith("tests/gate_preflight/"),
  );
  assert.deepEqual(biome, JSON.parse(base("biome.json")));
  assert.match(current("llmlint.yml"), /Upstream-owned copies/);
  assert.match(current("biome.jsonc"), /Upstream-owned copies/);
});
