// A scratch copy of this workspace whose Rust crate is one small crate shaped like this
// repository's tiers: every tier's real `just` recipe, its real Nx target and key, the real
// `coverage-unit.sh` and `coverage-merge.mjs`, cargo-llvm-cov and nextest all run for real; only
// the code they measure is small, so a journey takes seconds a tier and not an hour.
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { stripVTControlCharacters } from "node:util";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

const stateRoot = () => process.env.ONEPIPELINE_NODE_SCRATCH_DIR ?? tmpdir();

export const TIERS = [
  "onepipeline-rest",
  "onepipeline-e2e",
  "onepipeline-contract",
  "onepipeline-note-journeys",
  "onepipeline-codex-server",
  "onepipeline-pooled-slot",
  "onepipeline-narrow-write",
  "onepipeline-plan-output-reads",
  "onepipeline-version-contract",
  "onepipeline-version-e2e",
  "onepipeline-version-package",
];
export const TASK_OF = Object.fromEntries(
  TIERS.map((tier) => [
    tier,
    tier === "onepipeline-rest" ? "onepipeline:test-rest" : `${tier}:test`,
  ]),
);
export const VERSION_TIERS = TIERS.filter((tier) => tier.startsWith("onepipeline-version-"));
const GIT_ENV = {
  GIT_AUTHOR_NAME: "coverage journey",
  GIT_AUTHOR_EMAIL: "coverage@example.invalid",
  GIT_COMMITTER_NAME: "coverage journey",
  GIT_COMMITTER_EMAIL: "coverage@example.invalid",
};

/** One test per tier, each covering one function so a tier's report differs from the others'. */
const FIXTURE_TESTS = {
  "tests/rest_fixture.rs": [["in_rest", "rest_tier"]],
  "tests/contract.rs": [
    ["in_contract", "ordinary_contract"],
    ["in_version_contract", "the_contract_names_the_retention_path_and_the_release_it_ships_in"],
  ],
  "tests/package_bundle.rs": [
    ["in_package", "the_packaged_crate_carries_the_committed_events_bundle"],
    ["in_rest_package", "other_package_test"],
  ],
  "tests/e2e/main.rs": [
    ["in_e2e", "ordinary_e2e"],
    ["in_version_e2e", "surface::version_reports_the_crate_version"],
  ],
  "tests/note/main.rs": [["in_note", "note_journey"]],
  "tests/codex_server/main.rs": [["in_codex", "codex_journey"]],
  "tests/pooled_slot/main.rs": [["in_pooled", "pooled_journey"]],
  "tests/narrow_write/main.rs": [["in_narrow", "narrow_journey"]],
  "tests/plan_output_reads/main.rs": [
    ["in_output_reads", "output_and_review_reads_reuse_the_plan_for_one_two_and_three_outputs"],
  ],
};

const FIXTURE_BINARIES = new Set([
  "rest_fixture",
  "contract",
  "package_bundle",
  "e2e",
  "note",
  "codex_server",
  "pooled_slot",
  "narrow_write",
  "plan_output_reads",
]);

function fixtureLib(uncovered) {
  const functions = [
    ...new Set(
      Object.values(FIXTURE_TESTS)
        .flat()
        .map(([fn]) => fn),
    ),
  ];
  const padding = Array.from({ length: 400 }, (_, i) => `    v += ${i % 7};`).join("\n");
  const pad = `pub fn pad(mut v: u64) -> u64 {\n${padding}\n    v += 1;\n    v\n}\n`;
  const each =
    "pub use onepipeline_testfakes as fakes;\n" +
    functions.map((fn) => `pub fn ${fn}() -> u64 {\n    pad(1)\n}\n`).join("");
  const uncoveredBody = Array.from({ length: uncovered }, (_, i) => `    v += ${i % 3};`).join(
    "\n",
  );
  return `${each}${pad}pub fn never(mut v: u64) -> u64 {\n${uncoveredBody}\n    v += 1;\n    v\n}\n`;
}

function testBody(entries) {
  const rendered = entries.map(([fn, name]) => {
    const [mod, leaf] = name.includes("::") ? name.split("::") : [null, name];
    const test = `#[test]\nfn ${leaf}() {\n    assert!(onepipeline::${fn}() > 0);\n    assert!(onepipeline_testfakes::fake() > 0);\n}\n`;
    return mod ? `mod ${mod} {\n${test}}\n` : test;
  });
  return rendered.join("");
}

// The sibling binaries `_e2e-doubles-build` selects by package beside the testfakes member, so
// the note tier's real recipe builds them here too; each is an empty `main`.
const DOUBLES = ["oneagentgraph", "oneharness", "onevcs"];
const doubleDir = (name) => `crates/fixture_doubles/${name}`;

function manifest(version, stubs) {
  const test = (name, path) => `[[test]]\nname = "${name}"\npath = "${path}"\n`;
  const entries = [
    ...stubs.map((name) => [name, `tests/fixture_stubs/${name}.rs`]),
    ["rest_fixture", "tests/rest_fixture.rs"],
    ["contract", "tests/contract.rs"],
    ["package_bundle", "tests/package_bundle.rs"],
    ["e2e", "tests/e2e/main.rs"],
    ["note", "tests/note/main.rs"],
    ["codex_server", "tests/codex_server/main.rs"],
    ["pooled_slot", "tests/pooled_slot/main.rs"],
    ["narrow_write", "tests/narrow_write/main.rs"],
    ["plan_output_reads", "tests/plan_output_reads/main.rs"],
  ];
  return `[workspace]\nmembers = [".", "crates/testfakes", ${DOUBLES.map((name) => `"${doubleDir(name)}"`).join(", ")}]\n\n[package]\nname = "onepipeline"\nversion = "${version}"\nedition = "2021"\nautotests = false\nautobins = false\nautoexamples = false\nautobenches = false\n\n[lib]\npath = "src/lib.rs"\n\n[dependencies]\nonepipeline-testfakes = { path = "crates/testfakes" }\n\n${entries.map(([n, p]) => test(n, p)).join("\n")}`;
}

// In cargo's own order, by name, or the first unlocked doubles build rewrites it and every
// tier's key moves.
const lockFor = (version) =>
  `# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n${[
    ...DOUBLES.map((name) => ({ name, version: "0.0.0" })),
    { name: "onepipeline", version, dependencies: ["onepipeline-testfakes"] },
    { name: "onepipeline-testfakes", version: "0.0.0" },
  ]
    .sort((a, b) => (a.name < b.name ? -1 : 1))
    .map(
      ({ name, version, dependencies }) =>
        `\n[[package]]\nname = "${name}"\nversion = "${version}"\n${dependencies ? `dependencies = [\n${dependencies.map((d) => ` "${d}",\n`).join("")}]\n` : ""}`,
    )
    .join("")}`;

/**
 * The environment every process these journeys start runs under: this one's, less the
 * enclosing CI job's identity and cache sidecar, as `npm/test/workspace-nx.test.mjs`'s
 * `fixtureEnvironment` keeps them out. Under GitHub Actions, Nx groups each task's output
 * (`##[group]… > nx run …`), which `nx` below could not read as a run summary, and the
 * job's remote cache would serve one run's fixture results to the next.
 */
export function fixtureEnvironment(env = {}) {
  const inherited = { ...process.env };
  for (const name of Object.keys(inherited)) {
    if (
      name.startsWith("GITHUB_") ||
      name.startsWith("ACTIONS_") ||
      name.startsWith("NX_SELF_HOSTED_REMOTE_CACHE_") ||
      name === "NX_BASE" ||
      name === "NX_HEAD"
    )
      delete inherited[name];
  }
  return { ...inherited, ...env };
}

export function git(cwd, ...args) {
  return execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    env: fixtureEnvironment(GIT_ENV),
    stdio: ["ignore", "pipe", "pipe"],
  }).trim();
}

export function realVersion() {
  return readFileSync(join(root, "Cargo.toml"), "utf8").match(
    /\[package\][\s\S]*?\nversion = "([^"]+)"/,
  )[1];
}

// What `_onetaskgraph-preflight` looks for, at the justfile's pin, so the e2e preflight passes offline.
export function plantOnetaskgraph(dir) {
  const version = readFileSync(join(dir, "justfile"), "utf8").match(
    /^onetaskgraph-version := "([^"]+)"/m,
  )[1];
  const tool = join(dir, "target", "tools", `onetaskgraph-${version}`, "bin", "onetaskgraph");
  mkdirSync(dirname(tool), { recursive: true });
  writeFileSync(tool, "#!/bin/sh\nexit 0\n");
  chmodSync(tool, 0o755);
}

/**
 * Copy the working tree (tracked and new files) into a fresh repository and replace the Rust
 * code with the fixture crate. `uncovered` sets how many of the fixture's lines no tier reaches.
 */
export function scratch(t, { uncovered = 6 } = {}) {
  const dir = mkdtempSync(join(stateRoot(), "coverage-cache-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const files = execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    },
  )
    .split("\0")
    .filter((path) => path && existsSync(join(root, path)));
  for (const path of files) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    cpSync(join(root, path), join(dir, path), { verbatimSymlinks: true });
  }
  for (const modules of ["node_modules", ".github/node_modules"]) {
    if (existsSync(join(root, modules))) symlinkSync(join(root, modules), join(dir, modules));
  }
  const version = realVersion();
  // Every test binary nextest's config or a tier's filter names must exist, or nextest refuses.
  const stubs = [
    ...new Set(
      [
        readFileSync(join(dir, ".config/nextest.toml"), "utf8"),
        readFileSync(join(dir, "justfile"), "utf8"),
      ]
        .join("\n")
        .matchAll(/binary\((\w+)\)/g)
        .map(([, name]) => name),
    ),
  ].filter((name) => !FIXTURE_BINARIES.has(name));
  mkdirSync(join(dir, "tests/fixture_stubs"), { recursive: true });
  for (const name of stubs) writeFileSync(join(dir, `tests/fixture_stubs/${name}.rs`), "");
  writeFileSync(join(dir, "src/lib.rs"), fixtureLib(uncovered));
  for (const [path, entries] of Object.entries(FIXTURE_TESTS))
    writeFileSync(join(dir, path), testBody(entries));
  writeFileSync(join(dir, "Cargo.toml"), manifest(version, stubs));
  writeFileSync(join(dir, "Cargo.lock"), lockFor(version));
  // The real tree's workspace member, as small as the rest: its lines run but are not measured.
  writeFileSync(
    join(dir, "crates/testfakes/Cargo.toml"),
    '[package]\nname = "onepipeline-testfakes"\nversion = "0.0.0"\nedition = "2021"\nautobins = false\nautotests = false\n\n[lib]\npath = "src/lib.rs"\n',
  );
  writeFileSync(
    join(dir, "crates/testfakes/src/lib.rs"),
    "pub fn fake() -> u64 {\n    41 + 1\n}\n",
  );
  for (const name of DOUBLES) {
    mkdirSync(join(dir, doubleDir(name), "src"), { recursive: true });
    writeFileSync(
      join(dir, doubleDir(name), "Cargo.toml"),
      `[package]\nname = "${name}"\nversion = "0.0.0"\nedition = "2021"\nautotests = false\n\n[[bin]]\nname = "${name}"\npath = "src/main.rs"\n`,
    );
    writeFileSync(join(dir, doubleDir(name), "src/main.rs"), "fn main() {}\n");
  }
  plantOnetaskgraph(dir);
  git(dir, "init", "--quiet", "--initial-branch=main");
  git(dir, "add", "-A");
  git(dir, "commit", "--quiet", "--no-verify", "-m", "scratch");
  return dir;
}

/** Run a real Nx target and read what Nx's own run summary says about every task. */
export function nx(dir, args, { env = {}, path = [] } = {}) {
  const result = spawnSync(
    "bash",
    ["scripts/nx.sh", ...args, "--outputStyle=static", "--skipRemoteCache"],
    {
      cwd: dir,
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      env: fixtureEnvironment({
        NX_DAEMON: "false",
        NX_TUI: "false",
        ONEPIPELINE_NX_SHOW_OUTPUT: "1",
        ...env,
        PATH: [...path, process.env.PATH].join(":"),
      }),
    },
  );
  const output = stripVTControlCharacters(`${result.stdout}\n${result.stderr}`);
  const replayed = new Set();
  const executed = new Set();
  for (const line of output.split("\n")) {
    const match = line.match(/^\s*> nx run (\S+?)(\s+\[(.*)\])?\s*$/);
    if (!match) continue;
    const task = match[1];
    if (match[3] && /cache/.test(match[3])) replayed.add(task);
    else executed.add(task);
  }
  for (const task of replayed) executed.delete(task);
  return { status: result.status, output, replayed, executed };
}

export const test_all = ["run", "onepipeline:test"];

/** The coverage tiers a run replayed and executed, each sorted. */
export function tierOutcome(run) {
  const replayed = TIERS.filter((tier) => run.replayed.has(TASK_OF[tier])).sort();
  const executed = TIERS.filter((tier) => run.executed.has(TASK_OF[tier])).sort();
  return { replayed, executed };
}

/** Parse an LCOV text into file -> line -> count, summing repeated records by file and line. */
export function readLcov(text, into = new Map()) {
  let file = null;
  for (const line of text.split(/\r?\n/)) {
    if (line.startsWith("SF:")) {
      file = line.slice(3);
      if (!into.has(file)) into.set(file, new Map());
    } else if (line.startsWith("DA:")) {
      const [number, count] = line.slice(3).split(",");
      const lines = into.get(file);
      const at = Number(number);
      lines.set(at, (lines.get(at) ?? 0) + Number(count));
    } else if (line === "end_of_record") file = null;
  }
  return into;
}

/** `sumReports` over `paths`: { covered, total, uncovered: file -> sorted line numbers }. */
export function sumReports(paths) {
  const files = new Map();
  for (const path of paths) readLcov(readFileSync(path, "utf8"), files);
  return summarize(files);
}

export function summarize(files) {
  let covered = 0;
  let total = 0;
  const uncovered = new Map();
  for (const [file, lines] of files) {
    for (const [line, count] of lines) {
      total += 1;
      if (count > 0) covered += 1;
      else
        uncovered.set(
          file,
          [...(uncovered.get(file) ?? []), line].sort((a, b) => a - b),
        );
    }
  }
  return { covered, total, uncovered };
}

/** The numbers and uncovered lines a real merge printed (it prints uncovered lines only below the floor). */
export function mergeReport(output) {
  const covered = Number(output.match(/^lines covered: (\d+)$/m)?.[1]);
  const total = Number(output.match(/^lines total: (\d+)$/m)?.[1]);
  const percent = Number(output.match(/^lines percent: ([\d.]+)$/m)?.[1]);
  const uncovered = new Map();
  for (const [, file, numbers] of output.matchAll(/^(\S+\.rs): ([\d,]+)$/gm)) {
    uncovered.set(
      file,
      numbers
        .split(",")
        .map(Number)
        .sort((a, b) => a - b),
    );
  }
  return { covered, total, percent, uncovered };
}

export function assertSameReport(assertion, merged, reader, what) {
  assertion.equal(merged.covered, reader.covered, `${what}: lines covered`);
  assertion.equal(merged.total, reader.total, `${what}: lines total`);
  assertion.deepEqual(
    [...merged.uncovered].sort(),
    [...reader.uncovered].sort(),
    `${what}: uncovered lines per file`,
  );
}

export const unitsDir = (dir) => join(dir, "target", "coverage-units");
export const lcovOf = (dir, tier) => join(unitsDir(dir), `${tier}.lcov`);

/** A PATH directory whose `tool` reports `version` and hands everything else to the real one. */
export function wrapper(dir, name, tool, versionCheck, real, rewrite = null) {
  const bin = join(dir, `wrapper-bin-${name}`);
  mkdirSync(bin, { recursive: true });
  writeFileSync(
    join(bin, tool),
    `#!/usr/bin/env bash\ncase " $* " in ${versionCheck}) ${rewrite ?? `echo "wrapped-${tool}-version"; exit 0`};; esac\nexec "${real}" "$@"\n`,
    { mode: 0o755 },
  );
  return bin;
}

export function realTool(name, cwd) {
  const sysroot = execFileSync("rustc", ["--print", "sysroot"], { cwd, encoding: "utf8" }).trim();
  const host = execFileSync("rustc", ["-vV"], { cwd, encoding: "utf8" }).match(/^host: (\S+)$/m)[1];
  const inSysroot = join(sysroot, "lib", "rustlib", host, "bin", name);
  if (existsSync(inSysroot)) return inSysroot;
  return execFileSync("bash", ["-c", `command -v ${name}`], { cwd, encoding: "utf8" }).trim();
}
