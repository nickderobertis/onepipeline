// The workspace's Nx wiring, driven rather than read.
//
// Two contracts live in more than one file and cannot reference each other, so
// each gets a gate here:
//
//   1. The uniform target set. `just build` (and its siblings) promise *every
//      project's* artifact, but the promise is spelled once in the justfile, once
//      in `nx.base.json`'s caching defaults, and once per `project.json`. A project
//      that never declared the target is not an error to Nx — `run-many` simply
//      finds nothing to run there — so the repo-wide verb quietly stops covering
//      it. Only a gate catches that.
//   2. The `ONEPIPELINE_NX_SHOW_OUTPUT` protocol, which `nx-affected.sh` exports
//      and `nx.sh` reads. The two spellings must be one string; they were
//      `ONEAGENTGRAPH_`-prefixed here until the namespace was fixed, and nothing
//      would have failed if only one of them had been renamed.
//
// The journeys below run the real scripts. Nothing is stubbed, and nothing here
// starts a second Nx *inside* the one already running this suite: `scripts/nx.sh`
// truncates the `.logs/nx.log` its caller is writing, so the build targets are
// driven through the commands they declare rather than through `just build`.

import assert from "node:assert/strict";
import { execFileSync as rawExecFileSync, spawnSync as rawSpawnSync } from "node:child_process";
import {
  appendFileSync,
  copyFileSync,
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
import { basename, dirname, join } from "node:path";
import { afterEach, beforeEach, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { readNxConfig } from "../../scripts/nx-config.mjs";
import { GATE_DEBUG_BUILD } from "./install-support.mjs";
import { spawnable } from "./spawn-support.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

/**
 * Every project's Nx declaration, discovered rather than restated.
 *
 * A restated list is the one thing this file exists to catch going stale: the
 * cases below would then measure Nx against a set nobody updated, and say
 * nothing about whichever project was missing from it.
 *
 * `git ls-files` is the source Nx itself agrees with: a declaration Nx loads is
 * one committed in the tree, so a project added without its `project.json`
 * staged fails here rather than passing and then failing on somebody's clone.
 * The basename filter keeps the pathspec from also matching a `*-project.json`
 * that is not one of these.
 */
const declarations = execFileSync("git", ["ls-files", "--", "*project.json"], {
  cwd: root,
  encoding: "utf8",
})
  .split("\n")
  .filter((path) => basename(path) === "project.json")
  .sort();

const projects = declarations.map((path) => JSON.parse(readFileSync(join(root, path), "utf8")));

function project(name) {
  const found = projects.find((candidate) => candidate.name === name);
  assert.ok(found, `no committed project.json declares \`${name}\``);
  return found;
}

const justfile = readFileSync(join(root, "justfile"), "utf8");
// A `just` double stands in for running recipes. What a task's hash reads of the justfile
// (scripts/nx-recipe-input.mjs) stays real, or no two runs would share a hash.
const REAL_JUST = execFileSync("bash", ["-c", "command -v just"], { encoding: "utf8" }).trim();
const PASS_DUMP_TO_REAL_JUST = `[ "$1" != --dump ] || exec "${REAL_JUST}" "$@"\n`;
const nxJson = readNxConfig(root);

/**
 * Run a script and capture both streams and the exit code.
 *
 * `spawnSync` rather than `execFileSync` because every case below asserts on a
 * specific exit code — including the ones that fail closed — and a throw would
 * lose the streams that say why.
 *
 * The child inherits this process's environment, so a case whose subject is an
 * *unset* variable needs a way to say so: an `undefined` value here deletes the
 * name instead of passing it through. Without that, such a case asserts about
 * whichever shell launched the gate rather than about the script — a run with
 * `ONEPIPELINE_NX_SHOW_OUTPUT` already exported failed here for that reason.
 */
function fixtureEnvironment(env = {}) {
  // Local fixture tasks must never write into the enclosing CI job's shared
  // cache or recording stream. Explicit event cases below supply their context.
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
  Object.assign(inherited, env);
  for (const [name, value] of Object.entries(env)) {
    if (value === undefined) delete inherited[name];
  }
  return inherited;
}

function run(args, env = {}, cwd = root) {
  const result = spawnSync("bash", args, {
    cwd,
    encoding: "utf8",
    env: fixtureEnvironment(env),
  });
  assert.equal(result.error, undefined, `could not run ${args.join(" ")}`);
  return result;
}

function spawnSync(command, args, options = {}) {
  return rawSpawnSync(command, args, { ...options, env: fixtureEnvironment(options.env) });
}
function execFileSync(command, args, options = {}) {
  return rawExecFileSync(command, args, { ...options, env: fixtureEnvironment(options.env) });
}

// The verbs whose comment in the justfile promises every project, so a project
// missing one silently drops out of the repo-wide command. `doc` is deliberately
// absent: it is the Rust crate's rustdoc build, and the packaging project has no
// documentation to render.
const UNIFORM_TARGETS = ["bootstrap", "build", "format", "format-check", "lint", "test", "check"];

// The projects that carry none of that set, and are meant not to. `scope:docs`
// is the whole of the exemption: the capture produces documentation images
// rather than an artifact this repository ships or tests, and naming its capture
// `build` would fan `freeze` and `screencomp` — two third-party tools `just
// bootstrap` deliberately does not install — into a verb a clean clone must be
// able to run. Its `project.json` says the same thing as a file-scoped llmlint
// directive; this is that exemption spelled where the gate can see it, so a
// project that declares no targets for any *other* reason still fails below.
// Each exempt project, with the one scope that may opt out of the set: a docs
// capture with no build or test of its own, and the judged lint, whose target
// hashes the whole workspace and so would run any `test` beside it on every change.
const UNIFORM_EXEMPT_SCOPES = {
  "onepipeline-visual-docs": "scope:docs",
  "onepipeline-lint-llm": "scope:judge",
};
const UNIFORM_EXEMPT = Object.keys(UNIFORM_EXEMPT_SCOPES);

const uniform = projects.filter((declared) => !UNIFORM_EXEMPT.includes(declared.name));

// The live and network tiers (`tier:live`: `onepipeline-real-smoke` reaches GitHub,
// `onepipeline-release-compat` PyPI, `onepipeline-release-journeys` Docker and the
// toolchains the release builds with) declare every uniform target but `test`.
// Their journey is a target of its own, uncached and reached by no `check`, so
// `just test` and `just check` stay offline and credential-free; a `test` that
// ran it would put the network into both, and one that ran nothing would look
// covered while proving nothing.
const LIVE = projects.filter((declared) => declared.tags?.includes("tier:live"));
const LIVE_TARGETS = {
  "onepipeline-real-smoke": "smoke",
  "onepipeline-release-compat": "release-compat",
  "onepipeline-release-journeys": "release-journeys",
};
const declaresUniform = (declared, target) =>
  target !== "test" ||
  (!declared.tags?.includes("tier:live") && !declared.tags?.includes("tier:workload"));

// The workload tiers (`tier:workload`: `onepipeline-pool-workload`,
// `onepipeline-scratch-workload`, `onepipeline-journal-workload`) measure a whole
// host-shaped workload against
// their own budgets file. Like the live tiers they declare no `test`: their journey
// and its budget check are one uncached `workload` target, fanned out by `just
// workload` and reached by no `check`, `test`, coverage or `budgets` target, so no
// per-change selection pays for one.
const WORKLOAD = projects.filter((declared) => declared.tags?.includes("tier:workload"));

// The budget tiers (`tier:budget`: `onepipeline-stop-verdict`, `human-items-e2e`,
// `onepipeline-status-read`)
// produce budget telemetry over full workloads with an uninstrumented binary, so they
// write no coverage profiles and have no cross-platform `test-quick`: their journeys
// are Unix-only and run on the merge path rather than on the macOS and Windows legs.
// Each one's record is read by the target that wrote it, checking its budgets from the
// record it just saved: its `test`, or its `timed` on a push to main, whose pull
// request's `test` counts instead of timing. `BUDGET_READERS` names which, so neither
// reader is assumed.
const BUDGET = projects.filter((declared) => declared.tags?.includes("tier:budget"));
const BUDGET_READERS = {
  "onepipeline-stop-verdict": "timed",
  "human-items-e2e": "timed",
  "host-actions-e2e": "timed",
  "onepipeline-status-read": "test",
};

// The profiler's tier (`tier:profiler`: `onepipeline-host-history`). Its journeys hold an
// uninstrumented program's figures to known work through counters only Linux keeps, so it writes
// no coverage profiles and has no cross-platform `test-quick`. It holds two budgets of its own:
// one counts bytes, in `test`, and one times a release build, in `timed`.
const PROFILER = projects.filter((declared) => declared.tags?.includes("tier:profiler"));

// The Rust projects that run a share of the offline suite, each declaring
// `test-quick` so `just check-cross` reaches all of it on the macOS and Windows
// legs: the crate and every offline test tier.
const OFFLINE_RUST = projects.filter(
  (declared) =>
    declared.tags?.includes("lang:rust") &&
    !declared.tags?.includes("tier:live") &&
    !declared.tags?.includes("tier:budget") &&
    !declared.tags?.includes("tier:profiler") &&
    !declared.tags?.includes("tier:workload"),
);

describe("the uniform target set", () => {
  // An exemption that stops being true is worse than no exemption: it would
  // hide a project that had grown half the set and so runs in some repo-wide
  // verbs and not others. Opting out is all-or-nothing, and this is what holds
  // it there.
  for (const name of UNIFORM_EXEMPT) {
    it(`is declined in full by \`${name}\``, () => {
      const declared = project(name);
      const carried = UNIFORM_TARGETS.filter((target) => declared.targets[target]);
      assert.deepEqual(
        carried,
        [],
        `${name} is exempt from the uniform target set but declares ${carried.join(", ")}, so it runs in some repo-wide verbs and not others`,
      );
      assert.ok(
        declared.tags?.includes(UNIFORM_EXEMPT_SCOPES[name]),
        `${name} is exempt from the uniform target set, which only a \`${UNIFORM_EXEMPT_SCOPES[name]}\` project may be`,
      );
    });
  }

  for (const target of UNIFORM_TARGETS) {
    it(`is declared by every project for \`${target}\``, () => {
      for (const declared of uniform.filter((each) => declaresUniform(each, target))) {
        assert.ok(
          declared.targets[target],
          `${declared.name} declares no \`${target}\` target, so the repo-wide verb skips it`,
        );
      }
    });

    it(`is fanned out of the justfile for \`${target}\``, () => {
      assert.match(
        justfile,
        new RegExp(`scripts/nx\\.sh run-many -t ${target}(\\s|$)`, "m"),
        `no repo-wide recipe fans \`${target}\` across the workspace`,
      );
    });
  }

  // The caching default is the fourth place the target set is spelled. A
  // cacheable target with no default here still runs, but pays full cost every
  // time, which reads as a slow gate rather than as a missing declaration.
  it("gives every cacheable target an nx.base.json caching default", () => {
    for (const target of UNIFORM_TARGETS) {
      assert.ok(
        nxJson.targetDefaults[target],
        `nx.base.json declares no default for \`${target}\``,
      );
    }
  });
});

describe("the live and network tiers", () => {
  it("are the projects that run outside the offline tier", () => {
    assert.deepEqual(
      LIVE.map((declared) => declared.name).sort(),
      Object.keys(LIVE_TARGETS).sort(),
    );
  });

  for (const [name, target] of Object.entries(LIVE_TARGETS)) {
    it(`runs \`${name}\`'s journey through an uncached target no \`check\` reaches`, () => {
      const declared = project(name);
      assert.equal(
        declared.targets.test,
        undefined,
        `${name} declares a \`test\`, which \`just test\` would run`,
      );
      assert.ok(declared.targets[target], `${name} declares no \`${target}\` target`);
      assert.equal(
        declared.targets[target].cache,
        false,
        `${name}:${target} could replay a live answer`,
      );
      assert.equal(
        nxJson.targetDefaults[target]?.cache,
        false,
        `nx.base.json caches \`${target}\``,
      );
      for (const owner of projects) {
        const needs = JSON.stringify(owner.targets?.check?.dependsOn ?? []);
        assert.doesNotMatch(
          needs,
          new RegExp(`"${target}"`),
          `${owner.name}:check reaches ${target}`,
        );
      }
    });

    it(`is what the \`${target === "smoke" ? "smoke-real" : target}\` recipe runs`, () => {
      const recipe = target === "smoke" ? "smoke-real" : target;
      const body = justfile.split(`\n${recipe}:\n`)[1]?.split("\n\n")[0] ?? "";
      assert.match(body, new RegExp(`scripts/nx\\.sh run ${name}:${target}(\\s|$)`), body);
      assert.doesNotMatch(body, /cargo /, `\`${recipe}\` reaches cargo outside the graph`);
    });
  }
});

describe("the workload tiers", () => {
  it("are the projects whose journey only `just workload` runs", () => {
    assert.deepEqual(WORKLOAD.map((declared) => declared.name).sort(), [
      "onepipeline-journal-workload",
      "onepipeline-pool-workload",
      "onepipeline-scratch-workload",
    ]);
    const body = justfile.split("\nworkload:\n")[1]?.split("\n\n")[0] ?? "";
    assert.match(body, /scripts\/nx\.sh run-many -t workload(\s|$)/, body);
    assert.equal(nxJson.targetDefaults.workload?.cache, false, "nx.base.json caches `workload`");
  });

  for (const declared of WORKLOAD) {
    it(`keeps \`${declared.name}\`'s journey out of every per-change target`, () => {
      const workload = declared.targets.workload;
      assert.ok(workload, `${declared.name} declares no \`workload\` target`);
      assert.equal(workload.cache, false, `${declared.name}:workload could replay a measure`);
      assert.equal(workload.parallelism, false, `${declared.name}:workload runs beside others`);
      assert.equal(declared.targets.test, undefined, `${declared.name} declares a \`test\``);
      assert.deepEqual(declared.targets.check.dependsOn, ["format-check", "lint"]);
      for (const owner of projects) {
        for (const target of ["check", "test", "test-rest", "test-quick", "budgets"]) {
          assert.doesNotMatch(
            JSON.stringify(owner.targets?.[target]?.dependsOn ?? []),
            /workload/,
            `${owner.name}:${target} reaches a workload`,
          );
        }
        assert.ok(
          !(owner.implicitDependencies ?? []).includes(declared.name),
          `${owner.name} depends on ${declared.name}, so a change to it selects them`,
        );
      }
    });
  }
});

describe("the offline tier split", () => {
  // The target set `onepipeline-note-journeys` declares is the shape every
  // offline test tier copies, so a tier that grew or lost one is caught here.
  const TIER_TARGETS = Object.keys(project("onepipeline-note-journeys").targets).sort();

  for (const name of ["onepipeline-e2e", "onepipeline-contract"]) {
    it(`gives \`${name}\` the note journeys' target set`, () => {
      assert.deepEqual(Object.keys(project(name).targets).sort(), TIER_TARGETS);
    });
  }

  it("declares `test-quick` on every offline Rust project, fanned out by one recipe", () => {
    for (const declared of OFFLINE_RUST) {
      assert.ok(declared.targets["test-quick"], `${declared.name} declares no \`test-quick\``);
    }
    assert.match(justfile, /scripts\/nx\.sh run-many -t test-quick(\s|$)/m);
  });

  it("merges every tier's profiles into the one aggregate the floor is measured on", () => {
    const aggregate = project("onepipeline").targets.test;
    assert.match(aggregate.command, /just _crate-coverage/);
    const waitedOn = aggregate.dependsOn.flatMap((need) =>
      typeof need === "string"
        ? [`onepipeline:${need}`]
        : need.projects.map((name) => `${name}:${need.target}`),
    );
    const tiers = [
      "onepipeline:test-rest",
      ...OFFLINE_RUST.filter((declared) => declared.name !== "onepipeline").map(
        (declared) => `${declared.name}:test`,
      ),
    ];
    assert.deepEqual(waitedOn.sort(), tiers.sort());
    // A tier replayed from the cache restores exactly its report, so the merge
    // counts what it would have counted had every tier run.
    for (const id of tiers) {
      const [name, target] = id.split(":");
      const outputs = project(name).targets[target].outputs ?? [];
      assert.ok(
        outputs.some(
          (output) =>
            output.startsWith("{workspaceRoot}/target/coverage-units/") && output.endsWith(".lcov"),
        ),
        `${id} declares none of its profiles as outputs: ${JSON.stringify(outputs)}`,
      );
    }
  });

  it("checks each budget tier's budgets in the target whose journey recorded them", () => {
    assert.deepEqual(
      BUDGET.map((declared) => declared.name).sort(),
      Object.keys(BUDGET_READERS).sort(),
    );
    const budgets = project("onepipeline").targets.budgets;
    const waitedOn = budgets.dependsOn.flatMap((need) =>
      typeof need === "string" ? [] : need.projects.map((name) => `${name}:${need.target}`),
    );
    for (const declared of BUDGET) {
      const reader = BUDGET_READERS[declared.name];
      // Never a second timed run: no other check waits on the journey to read its record.
      for (const target of ["test", "timed"])
        assert.ok(!waitedOn.includes(`${declared.name}:${target}`), JSON.stringify(waitedOn));
      const recipe = /^just ([\w-]+)$/.exec(declared.targets[reader].command)?.[1];
      assert.ok(
        recipe,
        `${declared.name}:${reader} runs no recipe: ${declared.targets[reader].command}`,
      );
      // In the order `just` runs them, the recipe's own commands and its dependencies'.
      const dry = spawnSync("just", ["--dry-run", recipe], { cwd: root, encoding: "utf8" });
      assert.equal(dry.status, 0, dry.stderr);
      const lines = dry.stderr.split("\n");
      // The journey's own command, or the recipe a wrapper starts it through.
      const journey = lines.findIndex((line) =>
        /\bcargo (test|nextest run) |\bjust _[\w-]+-run$/.test(line),
      );
      const check = lines.findIndex((line) =>
        /onebudgetspec"? check budgets\.yaml .*--save-results \S*target\/budget-results\//.test(
          line,
        ),
      );
      assert.ok(
        journey >= 0 && check > journey,
        `${recipe} does not check its budgets after its journey:\n${dry.stderr}`,
      );
      if (declared.targets[reader].cache !== false) {
        const outputs = declared.targets[reader].outputs ?? [];
        assert.ok(
          outputs.length > 0 &&
            outputs.every((output) => output.startsWith("{workspaceRoot}/target/budget-records/")),
          `${declared.name}:${reader} declares no telemetry as outputs: ${JSON.stringify(outputs)}`,
        );
      }
    }
  });

  it("runs the profiler's journeys in its own `test`, and times only in its `timed`", () => {
    assert.deepEqual(
      PROFILER.map((declared) => declared.name),
      ["onepipeline-host-history"],
    );
    const { targets } = PROFILER[0];
    assert.match(targets.test.command, /just _host-history-journeys$/);
    assert.ok(targets.check.dependsOn.includes("test"), JSON.stringify(targets.check));
    for (const target of ["test-quick", "budgets"]) assert.equal(targets[target], undefined);
    const recipe = (name) =>
      execFileSync("just", ["--show", name], { cwd: root, encoding: "utf8" });
    const [counted, timed] = [recipe("_host-history-journeys"), recipe("_host-history-timed")];
    assert.match(targets.timed.command, /just _host-history-timed$/);
    assert.match(counted, /--id onepipeline-unrelated-history-read-growth /);
    assert.match(timed, /--id onepipeline-host-reads-seconds /);
    assert.doesNotMatch(counted, /budget seconds|--profile release|HOST_HISTORY_PROFILE=release/);
    // A cached `test` replays the record and the verdict it saved.
    for (const saved of [
      "budget-records/host-read-growth.json",
      "budget-results/host-history.json",
    ])
      assert.ok(targets.test.outputs.includes(`{workspaceRoot}/target/${saved}`), saved);
  });

  it("keeps the e2e and contract binaries out of the crate's own tier", () => {
    const evaluate = (name) =>
      execFileSync("just", ["--evaluate", name], { cwd: root, encoding: "utf8" });
    assert.match(project("onepipeline").targets["test-rest"].command, /just _crate-test-rest/);
    const rest = evaluate("rest-tier");
    for (const binary of [
      "e2e",
      "contract",
      "note",
      "smoke",
      "release_channel",
      "stop_verdict",
      "pool_workload",
      "scratch_workload",
      "journal_workload",
      "human_items_workload",
      "status_read_workload",
      "host_history",
      "host_actions",
    ]) {
      assert.ok(
        rest.includes(`not binary(${binary})`),
        `rest-tier runs the ${binary} binary: ${rest}`,
      );
    }
  });
});

describe("the Rust targets' cache inputs", () => {
  // Every target that builds, lints or tests the Rust code keys on the doubles
  // the journeys drive and on both configuration files, so a change to any of
  // them runs the target again instead of replaying a result built without it.
  // Asked of Nx itself (`nx show target inputs`), so a named input that resolves
  // differently from how it reads fails here.
  const RUST_TARGETS = [
    "build",
    "format-check",
    "lint",
    "test",
    "test-rest",
    "test-quick",
    "doc",
    "budgets",
    "msrv",
    "deps-check",
    "smoke",
    "release-compat",
  ];
  const REQUIRED = ["crates/testfakes/src/lib.rs", ".cargo/config.toml", ".config/nextest.toml"];

  function inputsOf(id) {
    const result = run(["scripts/nx.sh", "show", "target", "inputs", id, "--json"], {
      ONEPIPELINE_NX_SHOW_OUTPUT: "1",
    });
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout).files;
  }

  for (const declared of projects.filter((each) => each.tags?.includes("lang:rust"))) {
    for (const target of RUST_TARGETS.filter((each) => declared.targets[each])) {
      it(`keys ${declared.name}:${target} on the doubles and both configuration files`, () => {
        const files = inputsOf(`${declared.name}:${target}`);
        for (const file of REQUIRED) {
          assert.ok(files.includes(file), `${declared.name}:${target} does not hash ${file}`);
        }
      });
    }
  }

  it("leaves a file outside a tier's inputs out of its hash", () => {
    // The other half: an input list that named the whole workspace would pass
    // the cases above and replay nothing, ever.
    const files = inputsOf("onepipeline-e2e:test");
    assert.ok(
      !files.includes("npm/test/workspace-nx.test.mjs"),
      "onepipeline-e2e:test hashes the npm suite",
    );
    assert.ok(
      !files.includes("tests/contract.rs"),
      "onepipeline-e2e:test hashes the contract binary",
    );
  });
});

describe("fixture cache isolation", () => {
  it("keeps ambient environment access behind the shared fixture sanitizer", () => {
    const source = readFileSync(fileURLToPath(import.meta.url), "utf8");
    const outsideSanitizer = source.replace(
      /function fixtureEnvironment[\s\S]*?\n}\n\nfunction run/,
      "function run",
    );
    assert.doesNotMatch(outsideSanitizer, /\bprocess\.env\b(?!\s*(?:\.|\[))/);
    assert.equal((source.match(/\brawSpawnSync\(/g) ?? []).length, 1);
    assert.equal((source.match(/\brawExecFileSync\(/g) ?? []).length, 1);
  });
  it("runs real fixture Nx without inheriting its enclosing CI identity or sidecar", (t) => {
    const repo = scratchRepository(t);
    const inherited = {
      GITHUB_ACTIONS: "true",
      NX_BASE: "a".repeat(40),
      NX_HEAD: "b".repeat(40),
      NX_SELF_HOSTED_REMOTE_CACHE_SERVER: "http://127.0.0.1:1",
      NX_SELF_HOSTED_REMOTE_CACHE_ACCESS_TOKEN: "enclosing-token",
    };
    const previous = Object.fromEntries(
      Object.keys(inherited).map((key) => [key, process.env[key]]),
    );
    for (const [key, value] of Object.entries(inherited)) process.env[key] = value;
    try {
      const script =
        '[ -z "$GITHUB_ACTIONS" ] && [ -z "$NX_BASE" ] && [ -z "$NX_HEAD" ] && [ -z "$NX_SELF_HOSTED_REMOTE_CACHE_SERVER" ] && bash scripts/nx.sh run onepipeline-npm:format-check';
      const leaking = spawnSync("bash", ["-c", script], {
        cwd: repo.path,
        env: fixtureEnvironment(inherited),
      });
      assert.notEqual(leaking.status, 0, "the guard must detect inherited CI state");
      const isolated = run(["-c", script], { NX_DAEMON: "false" }, repo.path);
      assert.equal(isolated.status, 0, isolated.stdout + isolated.stderr);
    } finally {
      for (const [key, value] of Object.entries(previous)) {
        if (value === undefined) delete process.env[key];
        else process.env[key] = value;
      }
    }
  });
});

describe("the streaming switch", () => {
  // `nx-affected.sh` parses this stdout as JSON, so the wrapper must add nothing
  // to it — not even the summary line it prints for every other caller.
  it("hands Nx's stdout through untouched when it is set", () => {
    const result = run(["scripts/nx.sh", "show", "projects", "--json"], {
      ONEPIPELINE_NX_SHOW_OUTPUT: "1",
    });
    assert.equal(result.status, 0, result.stderr);
    const named = JSON.parse(result.stdout);
    assert.deepEqual(
      named.slice().sort(),
      projects.map((project) => project.name).sort(),
      "the streamed answer is Nx's own project list",
    );
  });

  it("summarises instead when it is unset", () => {
    const result = run(["scripts/nx.sh", "show", "projects", "--json"], {
      ONEPIPELINE_NX_SHOW_OUTPUT: undefined,
    });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /^nx: requested targets succeeded/);
    assert.throws(
      () => JSON.parse(result.stdout),
      "a summarised run must not be mistaken for a parseable answer",
    );
  });

  it("is spelled the same way by the script that sets it and the one that reads it", () => {
    const setter = readFileSync(join(root, "scripts", "nx-affected.sh"), "utf8");
    const reader = readFileSync(join(root, "scripts", "nx.sh"), "utf8");
    // Both halves must be in this repository's own namespace: the pair was
    // inherited under a sibling's prefix, and a rename that missed one file
    // would leave the setter exporting a variable nobody reads.
    for (const [name, text] of [
      ["nx-affected.sh", setter],
      ["nx.sh", reader],
    ]) {
      assert.ok(
        text.includes("ONEPIPELINE_NX_SHOW_OUTPUT"),
        `${name} does not name ONEPIPELINE_NX_SHOW_OUTPUT`,
      );
      assert.ok(
        !/ONEAGENTGRAPH_|ONEVCS_/.test(text),
        `${name} still names a sibling repository's environment namespace`,
      );
    }
  });
});

describe("the affected-selection base override", () => {
  const AFFECTS = ["scripts/nx-affected.sh", "--affects", "onepipeline"];
  // Every case here names the base it is about, so none may inherit one from
  // the shell running the suite — least of all a base *commit*, which wins over
  // every branch and which CI's push build exports to the very gate running
  // this file. Inherited, it answered for the branch cases below, which then
  // failed closed on nothing and said so to an empty stderr.
  const affects = (env) =>
    run(AFFECTS, {
      ONEPIPELINE_NX_BASE_SHA: undefined,
      ONEPIPELINE_NX_BASE_REF: undefined,
      ...env,
    });

  it("takes precedence over GITHUB_BASE_REF", () => {
    // The fallback is given a value that cannot survive validation, so the run
    // can only produce a real answer if the override is what was read.
    const result = affects({
      ONEPIPELINE_NX_BASE_REF: "main",
      GITHUB_BASE_REF: "also bad!",
    });
    assert.equal(result.status, 0, result.stderr);
    assert.doesNotMatch(result.stderr, /is not a usable branch name/);
    assert.doesNotMatch(result.stderr, /no merge base/);
    assert.match(result.stdout.trim(), /^(true|false)$/);
  });

  it("resolves the same base a local run falls back to", () => {
    // `CI` is cleared on both runs because the fallback is branch-specific: only
    // a local run defaults to `main`, and a CI run with no base fails closed
    // instead (covered below). Comparing across that boundary would compare two
    // different documented behaviours.
    const overridden = affects({
      CI: "",
      GITHUB_BASE_REF: "",
      ONEPIPELINE_NX_BASE_REF: "main",
    });
    const defaulted = affects({ CI: "", GITHUB_BASE_REF: "" });
    assert.equal(overridden.status, 0, overridden.stderr);
    assert.equal(defaulted.status, 0, defaulted.stderr);
    assert.equal(overridden.stdout.trim(), defaulted.stdout.trim());
  });

  it("fails closed on a value that is not a branch name", () => {
    const result = affects({ ONEPIPELINE_NX_BASE_REF: "not a branch!" });
    // Fails *closed*: the caller is told the project is affected, so the gate
    // widens rather than skipping a check it could not scope.
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), "true");
    assert.match(result.stderr, /'not a branch!' is not a usable branch name/);
    assert.match(result.stderr, /treating 'onepipeline' as affected/);
  });

  it("fails closed on a CI build that has no base at all", () => {
    // A push build is *on* the base branch, so there is nothing to scope
    // against. Defaulting to `main` there would find nothing changed and skip
    // every check, which is why this branch refuses the default rather than
    // taking it.
    const result = affects({ CI: "true", GITHUB_BASE_REF: "" });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), "true");
    assert.match(result.stderr, /this is not a pull-request build/);
    assert.match(result.stderr, /treating 'onepipeline' as affected/);
  });
});

/**
 * A scratch repository holding this working tree's tracked files, committed,
 * so a journey can make real commits and ask the real scripts what they select.
 * The installed `node_modules` is linked rather than reinstalled: the scratch
 * runs the same pinned Nx this suite does.
 */
function scratchRepository(t) {
  const scratch = mkdtempSync(join(tmpdir(), "onepipeline-nx-affected-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));
  const tracked = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8" })
    .split("\0")
    .filter((path) => path && existsSync(join(root, path)));
  for (const path of tracked) cpSync(join(root, path), join(scratch, path), { recursive: true });
  symlinkSync(join(root, "node_modules"), join(scratch, "node_modules"), "junction");
  const git = (...args) =>
    execFileSync(
      "git",
      ["-c", "user.name=scratch", "-c", "user.email=scratch@example.invalid", ...args],
      {
        cwd: scratch,
        encoding: "utf8",
      },
    ).trim();
  git("init", "-q", "-b", "main");
  // No background writer may outlive the command that started it, or the
  // teardown above meets it: git 2.47+ answers a commit with a *detached*
  // auto-maintenance, which on this many loose objects repacks into `.git` for
  // seconds after `commit` returns, and `rmSync` failed `ENOTEMPTY` on the
  // `.git` it was still writing. Set in the repository, so the scripts' own git
  // calls read it too.
  git("config", "maintenance.auto", "false");
  git("config", "gc.auto", "0");
  git("add", "-A");
  git("commit", "-q", "-m", "base");
  return {
    path: scratch,
    head: () => git("rev-parse", "HEAD"),
    change(file) {
      appendFileSync(join(scratch, file), "\n");
      git("commit", "-q", "-am", `change ${file}`);
    },
    /** `--affects` for each project, on a push build whose base is `base`. */
    affects(base, names, env = {}) {
      return Object.fromEntries(
        names.map((name) => {
          const result = run(
            ["scripts/nx-affected.sh", "--affects", name],
            {
              CI: "true",
              GITHUB_BASE_REF: "",
              ONEPIPELINE_NX_BASE_REF: undefined,
              ONEPIPELINE_NX_BASE_SHA: base,
              ...env,
            },
            scratch,
          );
          assert.equal(result.status, 0, result.stderr);
          return [name, result.stdout.trim()];
        }),
      );
    },
  };
}

describe("affected selection over real commits", () => {
  const TIERS = [
    "onepipeline",
    "onepipeline-e2e",
    "onepipeline-contract",
    "onepipeline-note-journeys",
  ];

  it("selects the pooled-slot journey for its engine and support, independently of docs and other journeys", (t) => {
    const repo = scratchRepository(t);
    for (const [file, selected] of [
      ["src/pool.rs", "true"],
      ["src/engine.rs", "true"],
      ["src/lifecycle.rs", "true"],
      ["src/vcs.rs", "true"],
      ["tests/e2e/harness.rs", "true"],
      ["tests/e2e/pool_support.rs", "true"],
      ["tests/pooled_slot/main.rs", "true"],
      ["docs/contract.md", "false"],
      ["examples/executors.yaml", "false"],
      ["tests/e2e/lifecycle.rs", "false"],
    ]) {
      const base = repo.head();
      repo.change(file);
      assert.equal(
        repo.affects(base, ["onepipeline-pooled-slot"])["onepipeline-pooled-slot"],
        selected,
        `${file} selects the pooled-slot journey`,
      );
    }
  });

  it("selects the narrow-write journeys for the crate and their support, independently of other journeys", (t) => {
    const repo = scratchRepository(t);
    for (const [file, selected] of [
      ["src/writeback.rs", "true"],
      ["src/taskgraph.rs", "true"],
      ["tests/e2e/harness.rs", "true"],
      ["tests/e2e/github_world.py", "true"],
      ["tests/e2e/github_world_support.rs", "true"],
      ["tests/e2e/mixed_world_support.rs", "true"],
      ["tests/narrow_write/main.rs", "true"],
      ["docs/contract.md", "false"],
      ["tests/e2e/publication_boundary.rs", "false"],
      ["tests/e2e/private_github_home.rs", "false"],
    ]) {
      const base = repo.head();
      repo.change(file);
      assert.equal(
        repo.affects(base, ["onepipeline-narrow-write"])["onepipeline-narrow-write"],
        selected,
        `${file} selects the narrow-write journeys`,
      );
    }
  });

  it("selects plan-output read counts for their sources and support, independently of unrelated journeys", (t) => {
    const repo = scratchRepository(t);
    for (const [file, selected] of [
      ["src/planoutputs.rs", "true"],
      ["src/planreview.rs", "true"],
      ["tests/plan_output_reads/main.rs", "true"],
      ["tests/e2e/harness.rs", "true"],
      ["tests/e2e/linear_loopback.rs", "true"],
      ["tests/e2e/adoption.rs", "false"],
      ["examples/executors.yaml", "false"],
      ["graphs/node-scope.yaml", "true"],
      ["graphs/dag-scope.yaml", "true"],
      ["personas/orchestrator.yaml", "false"],
    ]) {
      const base = repo.head();
      repo.change(file);
      assert.equal(
        repo.affects(base, ["onepipeline-plan-output-reads"])["onepipeline-plan-output-reads"],
        selected,
        `${file} selects the read-count journey`,
      );
    }
  });

  it("selects a test tier by the files its tests read, and the crate with it", (t) => {
    const repo = scratchRepository(t);
    const base = repo.head();
    repo.change("tests/e2e/adoption.rs");
    assert.deepEqual(repo.affects(base, TIERS), {
      onepipeline: "true",
      "onepipeline-e2e": "true",
      "onepipeline-contract": "false",
      "onepipeline-note-journeys": "false",
    });

    const before = repo.head();
    repo.change("docs/contract.md");
    assert.equal(repo.affects(before, ["onepipeline-contract"])["onepipeline-contract"], "true");
  });

  it("answers `true` for the crate on a change only a test tier owns", (t) => {
    // `changes` gates `cross`, `msrv`, `deny`, `install` and `wheel` on this
    // answer, so a test-only change must still reach them.
    const repo = scratchRepository(t);
    const base = repo.head();
    repo.change("tests/note/main.rs");
    assert.deepEqual(repo.affects(base, ["onepipeline", "onepipeline-note-journeys"]), {
      onepipeline: "true",
      "onepipeline-note-journeys": "true",
    });
  });

  it("scopes a push build to the commit before the push", (t) => {
    // The push changed nothing the contract tier reads, so a scoped answer is
    // `false`; the same build with no base fails closed to `true` and says why.
    // (The crate's own project is no witness here: its targets hash most of
    // the tree, the e2e sources among them, so this change reaches it.)
    const repo = scratchRepository(t);
    const before = repo.head();
    repo.change("tests/e2e/adoption.rs");
    assert.equal(repo.affects(before, ["onepipeline-contract"])["onepipeline-contract"], "false");

    const unscoped = run(
      ["scripts/nx-affected.sh", "--affects", "onepipeline-contract"],
      {
        CI: "true",
        GITHUB_BASE_REF: "",
        ONEPIPELINE_NX_BASE_REF: undefined,
        ONEPIPELINE_NX_BASE_SHA: undefined,
      },
      repo.path,
    );
    assert.equal(unscoped.status, 0, unscoped.stderr);
    assert.equal(unscoped.stdout.trim(), "true");
    assert.match(unscoped.stderr, /ONEPIPELINE_NX_BASE_SHA names no base commit/);
    assert.match(unscoped.stderr, /treating 'onepipeline-contract' as affected/);
  });

  it("prefers the base commit to the base branch", (t) => {
    // The branch cannot survive validation, so only a run that read the commit
    // can give a scoped answer.
    const repo = scratchRepository(t);
    const before = repo.head();
    repo.change("tests/e2e/adoption.rs");
    const result = run(
      ["scripts/nx-affected.sh", "--affects", "onepipeline-contract"],
      {
        CI: "true",
        GITHUB_BASE_REF: "",
        ONEPIPELINE_NX_BASE_REF: "not a branch!",
        ONEPIPELINE_NX_BASE_SHA: before,
      },
      repo.path,
    );
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), "false");
    assert.doesNotMatch(result.stderr, /not a usable branch name/);
  });

  it("runs the targets of the affected projects only, and every project without a base", (t) => {
    // The path `just check-affected` takes, through the real Nx: only `just` is
    // a double, recording which recipe each project's `format-check` ran.
    const repo = scratchRepository(t);
    mkdirSync(join(repo.path, "bin"));
    writeFileSync(
      join(repo.path, "bin", "just"),
      `#!/usr/bin/env bash\n${PASS_DUMP_TO_REAL_JUST}echo "$*" >> "$JUST_CALLS"\n`,
      {
        mode: 0o755,
      },
    );
    const calls = join(repo.path, "just.calls");
    const before = repo.head();
    repo.change("tests/e2e/adoption.rs");
    const checked = (sha) => {
      writeFileSync(calls, "");
      const result = run(
        [
          "scripts/nx-affected.sh",
          "-t",
          "format-check",
          "--exclude",
          "onepipeline-npm",
          "--skip-nx-cache",
        ],
        {
          CI: "true",
          GITHUB_BASE_REF: "",
          ONEPIPELINE_NX_BASE_REF: undefined,
          ONEPIPELINE_NX_BASE_SHA: sha,
          PATH: `${join(repo.path, "bin")}:${process.env.PATH}`,
          JUST_CALLS: calls,
        },
        repo.path,
      );
      assert.equal(result.status, 0, result.stderr);
      return {
        ran: readFileSync(calls, "utf8").split("\n").filter(Boolean),
        stderr: result.stderr,
      };
    };

    const scoped = checked(before);
    assert.ok(scoped.ran.includes("_tier-fmt-check tests/e2e/main.rs"), scoped.ran.join(" | "));
    assert.ok(!scoped.ran.includes("_tier-fmt-check tests/contract.rs"), scoped.ran.join(" | "));
    assert.doesNotMatch(scoped.stderr, /running every project/);

    for (const sha of ["0000000000000000000000000000000000000000", undefined]) {
      const unscoped = checked(sha);
      assert.ok(
        unscoped.ran.includes("_tier-fmt-check tests/e2e/main.rs"),
        unscoped.ran.join(" | "),
      );
      assert.ok(
        unscoped.ran.includes("_tier-fmt-check tests/contract.rs"),
        unscoped.ran.join(" | "),
      );
      assert.match(unscoped.stderr, /ONEPIPELINE_NX_BASE_SHA/);
      assert.match(unscoped.stderr, /running every project instead of the affected ones/);
    }
  });

  for (const [why, sha] of [
    ["names no commit this checkout has", "0123456789abcdef0123456789abcdef01234567"],
    ["is not a commit SHA", "main; rm -rf /"],
  ]) {
    it(`fails closed on a base commit that ${why}`, (t) => {
      // GitHub reports forty zeros for a branch's first push, and a force-push
      // can name a commit no fetch brought in: neither is guessed past.
      const repo = scratchRepository(t);
      const result = run(
        ["scripts/nx-affected.sh", "--affects", "onepipeline"],
        {
          CI: "true",
          GITHUB_BASE_REF: "",
          ONEPIPELINE_NX_BASE_REF: "main",
          ONEPIPELINE_NX_BASE_SHA: sha,
        },
        repo.path,
      );
      assert.equal(result.status, 0, result.stderr);
      assert.equal(result.stdout.trim(), "true");
      assert.match(result.stderr, /ONEPIPELINE_NX_BASE_SHA=/);
      assert.match(result.stderr, /treating 'onepipeline' as affected/);
    });
  }
});

describe("coverage execution and quick-tier replay", () => {
  // A version-only edit replays every tier that does not read the version; the
  // aggregate still merges them. Quick tiers replay as they always did. Real Nx and
  // the committed graph run here; the existing just double records invocations
  // and produces the named profile/report files the aggregate consumes.
  const DOUBLE = `#!/usr/bin/env bash
${PASS_DUMP_TO_REAL_JUST}echo "$1" >> "$JUST_CALLS"
tree=target/coverage-units
case "$1" in
  _crate-coverage-clean) ;;
  _crate-test-archive | _crate-lint | *-test-quick) ;;
  _crate-coverage) ls "$tree" > "$JUST_SAW" ;;
  *)
    tier="$(sed -n "s/^$1:.*(_tier-test \\"\\([a-z0-9_-]*\\)\\".*/\\1/p" justfile)"
    [ -n "$tier" ] || { echo "just double: '$1' runs no tier" >&2; exit 1; }
    mkdir -p "$tree" && echo report > "$tree/$tier.lcov"
    if [ "$tier" = onepipeline-e2e ]; then
      mkdir -p target/budget-records && echo '{}' > target/budget-records/stacked-spikes-stage.json
    fi
    ;;
esac
`;
  const TIER_RECIPES = [
    "_crate-test-rest",
    "_e2e-test",
    "_contract-test",
    "_note-test",
    "_codex-server-test",
    "_pooled_slot-test",
    "_narrow_write-test",
    "_plan_output_reads-test",
    "_version-contract-test",
    "_version-e2e-test",
    "_version-package-test",
  ];

  it("reruns only the version-reading coverage tiers and the aggregate after release version edits", (t) => {
    const repo = scratchRepository(t);
    mkdirSync(join(repo.path, "bin"));
    writeFileSync(join(repo.path, "bin", "just"), DOUBLE, { mode: 0o755 });
    const calls = join(repo.path, "just.calls");
    const saw = join(repo.path, "aggregate.saw");
    const aggregate = () => {
      writeFileSync(calls, "");
      const result = run(
        ["scripts/nx.sh", "run", "onepipeline:test"],
        {
          PATH: `${join(repo.path, "bin")}:${process.env.PATH}`,
          JUST_CALLS: calls,
          JUST_SAW: saw,
        },
        repo.path,
      );
      assert.equal(result.status, 0, result.stderr);
      return {
        ran: readFileSync(calls, "utf8").split("\n").filter(Boolean),
        merged: readFileSync(saw, "utf8").split("\n").filter(Boolean),
      };
    };
    const tiersIn = (merged) =>
      merged.map((report) => report.match(/^(onepipeline-[a-z0-9_-]+)\.lcov$/)?.[1]).sort();

    const cold = aggregate();
    for (const recipe of TIER_RECIPES) assert.ok(cold.ran.includes(recipe), cold.ran.join(" "));
    assert.deepEqual(tiersIn(cold.merged), [
      "onepipeline-codex-server",
      "onepipeline-contract",
      "onepipeline-e2e",
      "onepipeline-narrow-write",
      "onepipeline-note-journeys",
      "onepipeline-plan-output-reads",
      "onepipeline-pooled-slot",
      "onepipeline-rest",
      "onepipeline-version-contract",
      "onepipeline-version-e2e",
      "onepipeline-version-package",
    ]);

    rmSync(join(repo.path, "target", "budget-records"), { recursive: true, force: true });
    const manifestPath = join(repo.path, "Cargo.toml");
    const manifest = readFileSync(manifestPath, "utf8");
    const version = manifest.match(/\[package\][\s\S]*?\nversion = "([^"]+)"/)[1];
    const [major, minor] = version.split(".").map(Number);
    const next = `${major}.${minor + 1}.0`;
    writeFileSync(manifestPath, manifest.replace(`version = "${version}"`, `version = "${next}"`));
    const lockPath = join(repo.path, "Cargo.lock");
    writeFileSync(
      lockPath,
      readFileSync(lockPath, "utf8").replace(
        `name = "onepipeline"\nversion = "${version}"`,
        `name = "onepipeline"\nversion = "${next}"`,
      ),
    );
    const warm = aggregate();
    assert.deepEqual(
      warm.ran.filter((recipe) => TIER_RECIPES.includes(recipe)).sort(),
      ["_version-contract-test", "_version-e2e-test", "_version-package-test"],
      `only the tiers that read the version may rerun: ${warm.ran.join(" ")}`,
    );
    assert.ok(warm.ran.includes("_crate-coverage-clean"), warm.ran.join(" "));
    assert.deepEqual(tiersIn(warm.merged), [
      "onepipeline-codex-server",
      "onepipeline-contract",
      "onepipeline-e2e",
      "onepipeline-narrow-write",
      "onepipeline-note-journeys",
      "onepipeline-plan-output-reads",
      "onepipeline-pooled-slot",
      "onepipeline-rest",
      "onepipeline-version-contract",
      "onepipeline-version-e2e",
      "onepipeline-version-package",
    ]);
    assert.ok(
      existsSync(join(repo.path, "target", "budget-records", "stacked-spikes-stage.json")),
      "the fresh e2e tier did not produce the budget record `budgets` reads",
    );
  });

  it("reruns Codex checks for their own inputs while lint still covers other modules", (t) => {
    const repo = scratchRepository(t);
    mkdirSync(join(repo.path, "bin"));
    writeFileSync(join(repo.path, "bin", "just"), DOUBLE, { mode: 0o755 });
    const calls = join(repo.path, "just.calls");
    const ranRecipe = (target, recipe) => {
      writeFileSync(calls, "");
      const result = run(
        ["scripts/nx.sh", "run", target],
        { PATH: `${join(repo.path, "bin")}:${process.env.PATH}`, JUST_CALLS: calls },
        repo.path,
      );
      assert.equal(result.status, 0, result.stderr);
      return readFileSync(calls, "utf8").split("\n").includes(recipe);
    };
    const tierRan = () =>
      ranRecipe("onepipeline-codex-server:test-quick", "_codex-server-test-quick");
    const lintRan = () => ranRecipe("onepipeline:lint", "_crate-lint");
    assert.equal(tierRan(), true);
    assert.equal(lintRan(), true);
    for (const [path, expected] of [
      ["src/driver.rs", false],
      ["crates/testfakes/src/bin/fake-gh.rs", false],
      ["crates/testfakes/src/hosted.rs", false],
      ["crates/testfakes/src/containment.rs", false],
      ["crates/testfakes/src/yaml.rs", false],
      ["crates/testfakes/src/lib.rs", true],
      ["crates/testfakes/src/bin/fake-codex.rs", true],
      ["crates/testfakes/src/codex_app_server.rs", true],
    ]) {
      repo.change(path);
      assert.equal(tierRan(), expected, path);
      assert.equal(lintRan(), true, `onepipeline:lint must still cover ${path}`);
    }
  });

  it("runs again after a change to the doubles or either configuration file", (t) => {
    // The other half of the cache inputs above, asked of a warm cache rather
    // than of `nx show`: each of these files changes what the tier's binary
    // does, so a replay after it would report a run nobody made. A file outside
    // the tier's inputs is the control — it replays, so the cases that run again
    // are not running because nothing ever replays.
    const repo = scratchRepository(t);
    mkdirSync(join(repo.path, "bin"));
    writeFileSync(join(repo.path, "bin", "just"), DOUBLE, { mode: 0o755 });
    const calls = join(repo.path, "just.calls");
    const tierRan = () => {
      writeFileSync(calls, "");
      const result = run(
        ["scripts/nx.sh", "run", "onepipeline-contract:test-quick"],
        {
          PATH: `${join(repo.path, "bin")}:${process.env.PATH}`,
          JUST_CALLS: calls,
          JUST_SAW: join(repo.path, "aggregate.saw"),
        },
        repo.path,
      );
      assert.equal(result.status, 0, result.stderr);
      return readFileSync(calls, "utf8").split("\n").includes("_contract-test-quick");
    };

    assert.ok(tierRan(), "a cold cache did not run the tier");
    assert.ok(!tierRan(), "an unchanged tree did not replay the tier");
    for (const file of [
      "crates/testfakes/src/lib.rs",
      ".cargo/config.toml",
      ".config/nextest.toml",
    ]) {
      repo.change(file);
      assert.ok(tierRan(), `a change to ${file} replayed the tier from the cache`);
    }
    repo.change("npm/test/workspace-nx.test.mjs");
    assert.ok(!tierRan(), "a change outside the tier's inputs ran it again");
  });
});

describe("the stop-verdict tier's targets", () => {
  // A pull request's `test` counts what the stop hook does and times nothing, so it runs
  // beside the rest of the gate on the debug tree `onepipeline:build` makes, building no
  // release binary of its own; only `timed`, on main, times one. Driven through the real
  // Nx and the committed project graph in a scratch repository; only `just` is a double,
  // each recipe it stands in for logging when it started and ended.
  const DOUBLE = `#!/usr/bin/env bash
${PASS_DUMP_TO_REAL_JUST}now() { node -e 'process.stdout.write(String(Date.now()))'; }
echo "start $1 $(now)" >> "$JUST_CALLS"
case "$1" in
  _tier-lint) sleep 8 ;;
  _stop-verdict-counts)
    [ -z "\${BREAK_COUNTS:-}" ] || { echo "counts: a count moved" >&2; exit 1; } ;;
  *) sleep 2 ;;
esac
echo "end $1 $(now)" >> "$JUST_CALLS"
`;

  function nx(repo, target, env = {}) {
    const calls = join(repo.path, "just.calls");
    writeFileSync(calls, "");
    const result = run(
      ["scripts/nx.sh", "run", `onepipeline-stop-verdict:${target}`],
      { PATH: `${join(repo.path, "bin")}:${process.env.PATH}`, JUST_CALLS: calls, ...env },
      repo.path,
    );
    const spans = {};
    for (const line of readFileSync(calls, "utf8").split("\n").filter(Boolean)) {
      const [edge, recipe, at] = line.split(" ");
      spans[recipe] = { ...spans[recipe], [edge]: Number(at) };
    }
    return { result, spans };
  }

  const overlap = (a, b) => a.start < b.end && b.start < a.end;
  const TIMED_RECIPES = ["_stop-verdict-timed", "stop-verdict-journeys", "_stop-verdict-build"];

  function scratch(t) {
    const repo = scratchRepository(t);
    mkdirSync(join(repo.path, "bin"));
    writeFileSync(join(repo.path, "bin", "just"), DOUBLE, { mode: 0o755 });
    return repo;
  }

  it("counts beside the rest of the gate, after the debug build, timing and building nothing", (t) => {
    const repo = scratch(t);
    const { result, spans } = nx(repo, "check");
    assert.equal(result.status, 0, result.stderr);
    const counts = spans["_stop-verdict-counts"];
    const debug = spans["_crate-build"];
    assert.ok(counts?.end && debug?.end, JSON.stringify(spans));
    assert.ok(debug.end <= counts.start, "the counts started before the debug build ended");
    assert.ok(
      overlap(counts, spans["_tier-lint"]),
      `the counts ran alone rather than beside the tier's lint: ${JSON.stringify(spans)}`,
    );
    for (const recipe of TIMED_RECIPES)
      assert.equal(spans[recipe], undefined, `\`check\` reached ${recipe}`);
  });

  it("fails the gate when a count moves", (t) => {
    const repo = scratch(t);
    const { result } = nx(repo, "check", { BREAK_COUNTS: "1" });
    assert.notEqual(result.status, 0, result.stdout);
    assert.match(result.stderr, /counts: a count moved/);
  });

  it("builds no release binary for the count, on the debug build's flags", () => {
    const dry = spawnSync("just", ["--dry-run", "_stop-verdict-counts"], {
      cwd: root,
      encoding: "utf8",
    });
    assert.equal(dry.status, 0, dry.stderr);
    const cargo = dry.stderr.split("\n").filter((line) => /\bcargo\b/.test(line));
    assert.ok(cargo.length > 0, dry.stderr);
    const flags = /^(RUSTFLAGS="[^"]*") cargo build/m.exec(
      spawnSync("just", ["--dry-run", "_crate-build"], { cwd: root, encoding: "utf8" }).stderr,
    )?.[1];
    assert.ok(flags, "`_crate-build` sets no RUSTFLAGS this can compare");
    for (const line of cargo) {
      assert.doesNotMatch(line, /--release\b/, line);
      assert.ok(line.startsWith(`${flags} `), `the count builds under other flags: ${line}`);
    }
    const tier = project("onepipeline-stop-verdict");
    assert.deepEqual(tier.targets.test.dependsOn, [{ projects: ["onepipeline"], target: "build" }]);
    assert.notEqual(tier.targets.test.parallelism, false, "the count waits for an empty runner");
  });

  it("times only in `timed`: uncached, alone, and reached by no per-change target", () => {
    assert.equal(nxJson.targetDefaults.timed?.cache, false, "nx.base.json caches `timed`");
    const timed = projects.filter((declared) => declared.targets?.timed);
    assert.ok(
      timed.some((declared) => declared.name === "onepipeline-stop-verdict"),
      timed.map((declared) => declared.name).join(),
    );
    for (const declared of timed) {
      assert.equal(declared.targets.timed.cache, false, `${declared.name}:timed could replay`);
      assert.equal(declared.targets.timed.parallelism, false, `${declared.name}:timed has company`);
    }
    for (const owner of projects) {
      for (const [target, definition] of Object.entries(owner.targets ?? {})) {
        if (target === "timed") continue;
        assert.doesNotMatch(
          JSON.stringify(definition.dependsOn ?? []),
          /"timed"/,
          `${owner.name}:${target} reaches a \`timed\` target`,
        );
      }
    }
  });
});

describe("the human-items tier's targets", () => {
  // A pull request's `test` counts what each warm host-wide read does over the reused
  // fixture and times nothing, so it runs beside the rest of the gate on the debug tree
  // `onepipeline:build` makes, building no release binary of its own; only `timed`, on a
  // push to main, times one. Driven through the real Nx and the committed project graph
  // in a scratch repository; only `just` is a double, each recipe it stands in for logging
  // when it started and ended.
  const DOUBLE = `#!/usr/bin/env bash
${PASS_DUMP_TO_REAL_JUST}now() { node -e 'process.stdout.write(String(Date.now()))'; }
echo "start $1 $(now)" >> "$JUST_CALLS"
case "$1" in
  _tier-lint) sleep 8 ;;
  _human-items-counts)
    [ -z "\${BREAK_COUNTS:-}" ] || { echo "list-json: observed 108 files, expected 107" >&2; exit 1; } ;;
  *) sleep 2 ;;
esac
echo "end $1 $(now)" >> "$JUST_CALLS"
`;
  const TIMED_RECIPES = ["_human-items-timed", "human-items-journey", "_stop-verdict-build"];

  function nx(repo, target, env = {}) {
    const calls = join(repo.path, "just.calls");
    writeFileSync(calls, "");
    const result = run(
      ["scripts/nx.sh", "run", `human-items-e2e:${target}`],
      { PATH: `${join(repo.path, "bin")}:${process.env.PATH}`, JUST_CALLS: calls, ...env },
      repo.path,
    );
    const spans = {};
    for (const line of readFileSync(calls, "utf8").split("\n").filter(Boolean)) {
      const [edge, recipe, at] = line.split(" ");
      spans[recipe] = { ...spans[recipe], [edge]: Number(at) };
    }
    return { result, spans };
  }
  const overlap = (a, b) => a.start < b.end && b.start < a.end;

  function scratch(t) {
    const repo = scratchRepository(t);
    mkdirSync(join(repo.path, "bin"));
    writeFileSync(join(repo.path, "bin", "just"), DOUBLE, { mode: 0o755 });
    return repo;
  }

  it("counts beside the rest of the gate, after the debug build, timing and building nothing", (t) => {
    const repo = scratch(t);
    const { result, spans } = nx(repo, "check");
    assert.equal(result.status, 0, result.stderr);
    const counts = spans["_human-items-counts"];
    const debug = spans["_crate-build"];
    assert.ok(counts?.end && debug?.end, JSON.stringify(spans));
    assert.ok(debug.end <= counts.start, "the counts started before the debug build ended");
    assert.ok(
      overlap(counts, spans["_tier-lint"]),
      `the counts ran alone rather than beside the tier's lint: ${JSON.stringify(spans)}`,
    );
    for (const recipe of TIMED_RECIPES)
      assert.equal(spans[recipe], undefined, `\`check\` reached ${recipe}`);
  });

  it("fails the gate when a count moves, naming the form and both numbers", (t) => {
    const repo = scratch(t);
    const { result } = nx(repo, "check", { BREAK_COUNTS: "1" });
    assert.notEqual(result.status, 0, result.stdout);
    assert.match(result.stderr, /list-json: observed 108 files, expected 107/);
  });

  it("builds no release binary for the count, on the debug build's flags", () => {
    const dry = spawnSync("just", ["--dry-run", "_human-items-counts"], {
      cwd: root,
      encoding: "utf8",
    });
    assert.equal(dry.status, 0, dry.stderr);
    const cargo = dry.stderr.split("\n").filter((line) => /\bcargo\b/.test(line));
    assert.ok(cargo.length > 0, dry.stderr);
    const flags = /^(RUSTFLAGS="[^"]*") cargo build/m.exec(
      spawnSync("just", ["--dry-run", "_crate-build"], { cwd: root, encoding: "utf8" }).stderr,
    )?.[1];
    assert.ok(flags, "`_crate-build` sets no RUSTFLAGS this can compare");
    for (const line of cargo) {
      assert.doesNotMatch(line, /--release\b|HUMAN_ITEMS_BINARY/, line);
      assert.ok(line.startsWith(`${flags} `), `the count builds under other flags: ${line}`);
      assert.match(
        line,
        /--skip timed_human_items_reads\b/,
        "the count would run the timed journey",
      );
    }
    const tier = project("human-items-e2e");
    assert.deepEqual(tier.targets.test.dependsOn, [{ projects: ["onepipeline"], target: "build" }]);
    assert.notEqual(tier.targets.test.parallelism, false, "the count waits for an empty runner");
  });

  it("times in `timed` alone: the journey on the release binary, then its budget saved", () => {
    const timed = project("human-items-e2e").targets.timed;
    assert.equal(timed.cache, false);
    assert.equal(timed.parallelism, false);
    const dry = spawnSync("just", ["--dry-run", "_human-items-timed"], {
      cwd: root,
      encoding: "utf8",
    });
    assert.equal(dry.status, 0, dry.stderr);
    const lines = dry.stderr.split("\n").filter(Boolean);
    // The release build is the stop-verdict journey's own, so a `timed` job running both builds once.
    const release = spawnSync("just", ["--dry-run", "_stop-verdict-build"], {
      cwd: root,
      encoding: "utf8",
    }).stderr.trim();
    assert.equal(lines[0], release);
    assert.match(
      lines[1],
      /HUMAN_ITEMS_BINARY="\$PWD\/target\/release\/onepipeline" .*--exact timed_human_items_reads/,
    );
    assert.match(
      lines[2],
      /--save-results \.\.\/\.\.\/target\/budget-results\/human-items-e2e\.json$/,
    );
  });
});

describe("the npm suite's debug build", () => {
  // The publish journey packs the crate's debug build and workspace-nx drives
  // `just _crate-build`; built inside the suite, that held the tree's lock past
  // the publish journey's 900-second setup. So `onepipeline:build` runs first, as
  // its own task. Asked of the real Nx and the committed graph in a scratch
  // repository, where `just` is a double that can refuse the build.
  const DOUBLE = `#!/usr/bin/env bash
${PASS_DUMP_TO_REAL_JUST}echo "$1" >> "$JUST_CALLS"
printf '%s\n' "\${NX_RUN_COMMANDS_DIRECTLY:-unset}" > "$JUST_RUNNER_MODE"
[ "$1" != _crate-build ] || [ -z "\${BREAK_BUILD:-}" ] || { echo "build: broken input" >&2; exit 1; }
`;

  // The packaging suite packs the same build, so it takes the same edge and the same
  // wrapper's handling of a failed build's output.
  for (const suite of ["onepipeline-npm:test", "onepipeline-packaging:test"]) {
    it(`builds the crate's debug tree as a task ahead of ${suite}`, (t) => {
      const repo = scratchRepository(t);
      const graphPath = join(repo.path, "task-graph.json");
      const graph = spawnSync(
        ...spawnable(
          join(repo.path, "node_modules", ".bin", "nx"),
          ["run", suite, `--graph=${graphPath}`],
          {
            cwd: repo.path,
            env: fixtureEnvironment({ NX_DAEMON: "false", NX_CACHE_PROJECT_GRAPH: "false" }),
            encoding: "utf8",
          },
        ),
      );
      assert.equal(graph.status, 0, `${graph.stdout}\n${graph.stderr}`);
      const { dependencies } = JSON.parse(readFileSync(graphPath, "utf8")).tasks;
      assert.ok(
        dependencies[suite].includes("onepipeline:build"),
        JSON.stringify(dependencies[suite]),
      );
    });

    for (const echoFailure of [true, false]) {
      it(`fails the gate before ${suite} starts when that build does (terminal echo: ${echoFailure})`, (t) => {
        const repo = scratchRepository(t);
        mkdirSync(join(repo.path, "bin"));
        writeFileSync(join(repo.path, "bin", "just"), DOUBLE, { mode: 0o755 });
        const calls = join(repo.path, "just.calls");
        writeFileSync(calls, "");
        const result = run(
          ["scripts/nx.sh", "run", suite, "--outputStyle=static"],
          {
            PATH: `${join(repo.path, "bin")}:${process.env.PATH}`,
            JUST_CALLS: calls,
            BREAK_BUILD: "1",
            JUST_RUNNER_MODE: join(repo.path, "runner-mode"),
            NX_RUN_COMMANDS_DIRECTLY: "true",
            // A parent Nx streams its tasks and passes this into the suite.
            // Static output must still save the failed build's task report.
            NX_STREAM_OUTPUT: "true",
            ONEPIPELINE_NX_SHOW_OUTPUT: undefined,
          },
          repo.path,
        );
        // Model the terminal dropping the task's output without touching Nx's
        // saved task report. All assertions below must hold in either case.
        if (!echoFailure) {
          result.stdout = result.stdout.replaceAll("build: broken input", "");
          result.stderr = result.stderr.replaceAll("build: broken input", "");
          assert.doesNotMatch(result.stdout + result.stderr, /build: broken input/);
        }
        assert.equal(result.status, 1, result.stdout + result.stderr);
        assert.deepEqual(readFileSync(calls, "utf8").split("\n").filter(Boolean), ["_crate-build"]);
        // Observe the real dependency process's configuration. The output race
        // is intermittent, so a passing echo alone cannot guard its workaround.
        assert.equal(
          readFileSync(join(repo.path, "runner-mode"), "utf8").trim(),
          "false",
          "failed builds must bypass Nx's lossy direct-command runner (nrwl/nx#37452)",
        );
        const cache = join(repo.path, ".nx", "cache");
        const { tasks } = JSON.parse(readFileSync(join(cache, "run.json"), "utf8"));
        const build = tasks.find((task) => task.taskId === "onepipeline:build");
        assert.ok(build, JSON.stringify(tasks));
        assert.equal(build.status, 1);
        assert.ok(!tasks.some((task) => task.taskId === suite), JSON.stringify(tasks));
        assert.match(
          readFileSync(join(cache, "terminalOutputs", build.hash), "utf8"),
          /build: broken input/,
        );
      });
    }
  }
});

describe("the build targets", () => {
  it("compiles the crate's binary, library, and tests with warnings denied", () => {
    // The crate's own build command, run the way its Nx target runs it. A
    // warning is an error here, so this fails on anything `just check` would
    // reject rather than leaving it for the lint tier.
    execFileSync("just", ["_crate-build"], { cwd: root, encoding: "utf8" });
    const binary = join(root, "target", "debug", "onepipeline");
    assert.ok(
      existsSync(binary) || existsSync(`${binary}.exe`),
      "the crate's build target left no `onepipeline` binary behind",
    );
  });

  it("leaves nothing to compile for the debug build the npm publish journey packs", () => {
    // After the build above, which is the tree every debug build in the gate
    // shares. A publish build under other flags would compile a second tree,
    // from every dependency up, and say so here as `Compiling`.
    const result = spawnSync(
      "cargo",
      [...GATE_DEBUG_BUILD.args.filter((arg) => arg !== "--quiet"), "--verbose"],
      {
        cwd: root,
        encoding: "utf8",
        // CI sets `CARGO_TERM_COLOR=always`, which wraps each status word in
        // escape codes the line matches below would never see past — the
        // `Compiling` check would pass on anything. Colour does not enter
        // cargo's fingerprint, so this reads the same tree.
        env: fixtureEnvironment({
          ...GATE_DEBUG_BUILD.env,
          CARGO_TERM_QUIET: "false",
          CARGO_TERM_COLOR: "never",
        }),
      },
    );
    assert.equal(result.status, 0, result.stderr);
    const compiled = result.stderr
      .split("\n")
      .filter((line) => /^\s+(Compiling|Dirty) /.test(line));
    assert.deepEqual(compiled, [], "the publish build compiled what `_crate-build` had built");
    assert.match(result.stderr, /^\s+Fresh onepipeline /m);
  });

  it("declares the command each project's build target actually runs", () => {
    const crate = project("onepipeline");
    const packaging = project("onepipeline-npm");
    // The Rust half is what the journey above drives; the npm half is what
    // `launcher.test.mjs` assembles, packs, installs, and executes. Pinning the
    // declarations here is what stops a target from being rewired to something
    // no journey covers.
    assert.match(crate.targets.build.command, /just _crate-build/);
    assert.match(packaging.targets.build.command, /scripts\/npm-build\.mjs launcher/);
  });
});

describe("the locked install", () => {
  // A tree installed before `@onebudgetspec/sdk` was pinned still has both
  // shims, and the stage budget's command would fail importing the SDK. The
  // wrapper runs from a scratch copy whose `npm` is a double that records the
  // call, so the real tree's `node_modules` is never reinstalled under the suite.
  const bash = execFileSync("bash", ["-c", "command -v bash"], { encoding: "utf8" }).trim();
  const dirnameTool = execFileSync("bash", ["-c", "command -v dirname"], {
    encoding: "utf8",
  }).trim();
  let scratch;

  beforeEach(() => {
    scratch = mkdtempSync(join(tmpdir(), "nx-locked-install-"));
    mkdirSync(join(scratch, "scripts"));
    copyFileSync(join(root, "scripts", "nx.sh"), join(scratch, "scripts", "nx.sh"));
    mkdirSync(join(scratch, "node_modules", ".bin"), { recursive: true });
    for (const shim of ["nx", "onemessagebus"]) {
      writeFileSync(join(scratch, "node_modules", ".bin", shim), `#!/bin/sh\necho "${shim} $*"\n`, {
        mode: 0o755,
      });
    }
    mkdirSync(join(scratch, "bin"));
    symlinkSync(dirnameTool, join(scratch, "bin", "dirname"));
  });

  afterEach(() => rmSync(scratch, { recursive: true, force: true }));

  function withNpm(status) {
    writeFileSync(
      join(scratch, "bin", "npm"),
      `#!${bash}\necho "$*" >> npm.calls\nmkdir -p node_modules/@onebudgetspec/sdk\necho '{}' > node_modules/@onebudgetspec/sdk/package.json\nexit ${status}\n`,
      { mode: 0o755 },
    );
  }

  function wrapper() {
    return spawnSync(bash, [join(scratch, "scripts", "nx.sh"), "show", "projects"], {
      encoding: "utf8",
      env: { PATH: join(scratch, "bin"), ONEPIPELINE_NX_SHOW_OUTPUT: "1" },
    });
  }

  const calls = () =>
    existsSync(join(scratch, "npm.calls")) ? readFileSync(join(scratch, "npm.calls"), "utf8") : "";

  it("reinstalls a tree that is missing only the onebudgetspec SDK", () => {
    withNpm(0);
    const result = wrapper();
    assert.equal(result.status, 0, result.stderr);
    assert.match(calls(), /^ci /);
    assert.equal(result.stdout, "nx show projects\n");
  });

  it("leaves a tree that already carries the SDK alone", () => {
    withNpm(0);
    mkdirSync(join(scratch, "node_modules", "@onebudgetspec", "sdk"), { recursive: true });
    writeFileSync(join(scratch, "node_modules", "@onebudgetspec", "sdk", "package.json"), "{}");
    const result = wrapper();
    assert.equal(result.status, 0, result.stderr);
    assert.equal(calls(), "");
  });

  it("fails naming the locked install when it cannot complete", () => {
    withNpm(1);
    const result = wrapper();
    assert.equal(result.status, 1);
    assert.match(result.stderr, /nx: 'npm ci' failed in /);
    assert.equal(result.stdout, "");
  });

  it("names the SDK among what it cannot install without npm", () => {
    const result = wrapper();
    assert.equal(result.status, 1);
    assert.match(
      result.stderr,
      /npm not found;.*the pinned onebudgetspec SDK the stage budget reports through/,
    );
  });
});

describe("release-only workload selection", () => {
  it("keeps the large journey out of check graphs for all projects and each relevant edit", (t) => {
    const repo = scratchRepository(t);
    const graphPath = join(repo.path, "task-graph.json");
    const graph = (args) => {
      const run = spawnSync(
        ...spawnable(
          join(repo.path, "node_modules", ".bin", "nx"),
          [...args, `--graph=${graphPath}`],
          {
            cwd: repo.path,
            env: fixtureEnvironment({ NX_DAEMON: "false", NX_CACHE_PROJECT_GRAPH: "false" }),
            encoding: "utf8",
          },
        ),
      );
      assert.equal(run.status, 0, `${run.stdout}\n${run.stderr}`);
      const tasks = JSON.parse(readFileSync(graphPath, "utf8")).tasks.tasks;
      return Object.keys(tasks);
    };
    const noWorkload = (tasks) =>
      assert.ok(
        tasks.every((task) => !task.endsWith(":workload")),
        tasks.join("\n"),
      );
    noWorkload(graph(["run-many", "-t", "check"]));
    for (const file of [
      "src/plan.rs",
      "src/executor.rs",
      "src/maintenance.rs",
      "tests/scratch_workload/main.rs",
      "tests/pool_workload/main.rs",
    ]) {
      const base = repo.head();
      repo.change(file);
      noWorkload(graph(["affected", "-t", "check", `--base=${base}`]));
    }
    const tasks = graph(["run-many", "-t", "workload"]);
    assert.ok(tasks.includes("onepipeline-scratch-workload:workload"), tasks.join("\n"));
    assert.ok(tasks.includes("onepipeline-scratch-workload:build"), tasks.join("\n"));
    assert.ok(tasks.includes("onepipeline-pool-workload:workload"), tasks.join("\n"));
    const declared = project("onepipeline-scratch-workload");
    assert.equal(declared.targets.workload.parallelism, false);
    assert.deepEqual(declared.targets.check.dependsOn, ["format-check", "lint"]);
    assert.equal(declared.targets.test, undefined);
    assert.equal(declared.targets.budgets, undefined);
    assert.ok(!project("onepipeline").implicitDependencies.includes(declared.name));
  });
});
