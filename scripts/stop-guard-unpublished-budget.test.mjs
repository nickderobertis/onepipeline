// The read-only stop-verdict reader: it accepts a complete current record of the timed
// journey — the scale-1 workload and the host shape, nothing more and nothing less — and
// refuses every other one with the command that regenerates it. And the two checks that
// read it: the push-to-main `timed` target's, which fails without the record, and the root
// `just budgets`, which a pull request runs and which leaves the timing budgets unchecked.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parse } from "yaml";
import { inputFiles, sourceFingerprint } from "./stop-guard-unpublished-build.mjs";
import { readNxConfig } from "./nx-config.mjs";
import { hostShaped, readRecord, slowest } from "./stop-guard-unpublished-record.mjs";

const schema = JSON.parse(
  readFileSync(new URL("./stop-guard-unpublished-budget.schema.json", import.meta.url), "utf8"),
);
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const runId = "e".repeat(64);
const binaryBytes = Buffer.from("a producing binary");

function sample(base) {
  const calls_us = Array.from({ length: 10 }, (_, index) => base + index);
  return {
    calls_us,
    median_us: Math.floor((calls_us[4] + calls_us[5]) / 2),
    max_us: calls_us[9],
    load1: 0.5,
  };
}

function record() {
  const classes = {
    "in-part": 1,
    landed: 1,
    live: 1,
    no: 1,
    retirable: 1,
    superseded: 1,
    unknown: 1,
  };
  const workload = (scale) => ({
    scale,
    shape: schema["x-workloads"][String(scale)],
    class_counts: classes,
    own_runs: 8,
    scenarios: schema["x-scenarios"].map((scenario, index) => ({
      scenario,
      verdict_sha256: "d".repeat(64),
      warm: sample(100_000 + index * 1000),
      cold: sample(300_000 + index * 1000),
      warm_git: 3,
      cold_git: 40,
    })),
  });
  const host = {
    shape: schema["x-host-shape"],
    class_counts: {
      acknowledged: 10,
      "in-flight": 3,
      "in-part": 1,
      landed: 8,
      owed: 108,
      unknown: 1,
    },
    moved: 20,
    landed: 6,
    reads: schema["x-host-reads"].map((read, index) => ({
      read,
      verdict_sha256: "c".repeat(64),
      warm: sample(200_000 + index * 1000),
      cold_us: read === "unpublished-host" ? 4_000_000 : null,
      phases_ms: { "onevcs-read": 150.5, render: 2.25 },
      rederived: 20,
      git: read === "stop-guard-unreadable" ? 0 : 12,
    })),
  };
  return {
    version: 3,
    build: {
      run_id: runId,
      binary: schema["x-binary"],
      binary_sha256: sha(binaryBytes),
      profile: "release",
      source_sha256: sourceFingerprint(),
    },
    load_workers: 0,
    workloads: [workload(1)],
    host,
    preparation_ms: 40_000,
    total_ms: 90_000,
    load1: 1.25,
  };
}

function directory(document = record(), invocation) {
  const dir = mkdtempSync(join(tmpdir(), "stop-verdict-records-"));
  writeFileSync(join(dir, schema["x-record"]), JSON.stringify(document));
  writeFileSync(
    join(dir, schema["x-invocation"]),
    JSON.stringify(
      invocation ?? {
        state: "complete",
        run_id: runId,
        binary: schema["x-binary"],
        binary_sha256: sha(binaryBytes),
        source_sha256: sourceFingerprint(),
      },
    ),
  );
  writeFileSync(join(dir, schema["x-binary"]), binaryBytes);
  return dir;
}

test("a record of the scale-1 workload and the host shape alone is read, the slowest scenario reported", () => {
  const dir = directory();
  const read = readRecord(dir);
  assert.equal(slowest(read, "warm").scenario.scenario, "unreadable");
  assert.equal(slowest(read, "warm").median, 102_004);
  assert.equal(slowest(read, "cold").median, 302_004);
  assert.equal(hostShaped(read, "unpublished-host").warm.median_us, 200_004);
  assert.equal(hostShaped(read, "acknowledge").warm.median_us, 201_004);
  assert.equal(hostShaped(read, "stop-guard").read, "stop-guard-unreadable");
  assert.equal(hostShaped(read, "stop-guard").warm.median_us, 204_004);
  // An earlier guard scenario that is the slowest is still the one reported.
  const guard = (name) => read.host.reads.find((row) => row.read === name);
  guard("stop-guard-none").warm.median_us = 209_000;
  assert.equal(hostShaped(read, "stop-guard").read, "stop-guard-none");
  guard("stop-guard-owed").warm.median_us = 210_000;
  assert.equal(hostShaped(read, "stop-guard").read, "stop-guard-owed");
  rmSync(dir, { recursive: true });
});

const refusals = [
  ["a missing record", (dir) => rmSync(join(dir, schema["x-record"])), /is missing/],
  [
    "an unreadable record",
    (dir) => writeFileSync(join(dir, schema["x-record"]), "{"),
    /unreadable/,
  ],
  ["a missing invocation", (dir) => rmSync(join(dir, schema["x-invocation"])), /is missing/],
  [
    "an invocation with a field it does not state",
    (_dir, _doc, inv) => {
      inv.extra = 1;
    },
    /states fields/,
  ],
  [
    "an incomplete invocation",
    (dir) =>
      writeFileSync(
        join(dir, schema["x-invocation"]),
        JSON.stringify({ state: "started", run_id: runId }),
      ),
    /missing or incomplete/,
  ],
  [
    "an incomplete record",
    (_dir, doc) => {
      delete doc.workloads[0].scenarios[0].warm_git;
    },
    /incomplete telemetry/,
  ],
  [
    "a record with a field the schema does not name",
    (_dir, doc) => {
      doc.extra = 1;
    },
    /is not a field/,
  ],
  [
    "nine calls",
    (_dir, doc) => {
      doc.workloads[0].scenarios[1].warm.calls_us.pop();
    },
    /incomplete scale 1 owed warm/,
  ],
  [
    "a foreign run",
    (_dir, doc) => {
      doc.build.run_id = "f".repeat(64);
    },
    /stale or foreign invocation/,
  ],
  [
    "stale build inputs",
    (_dir, doc, inv) => {
      doc.build.source_sha256 = "0".repeat(64);
      inv.source_sha256 = doc.build.source_sha256;
    },
    /build inputs changed/,
  ],
  [
    "another binary",
    (dir) => writeFileSync(join(dir, schema["x-binary"]), "another"),
    /not the one that produced it/,
  ],
  [
    "a foreign version",
    (_dir, doc) => {
      doc.version = 1;
    },
    /foreign telemetry version/,
  ],
  [
    "a missing binary",
    (dir) => rmSync(join(dir, schema["x-binary"])),
    /producing binary is missing/,
  ],
  [
    "no preparation time",
    (_dir, doc) => {
      doc.preparation_ms = 0;
    },
    /preparation\/total timing/,
  ],
  [
    "a total shorter than its preparation",
    (_dir, doc) => {
      doc.total_ms = 1;
    },
    /preparation\/total timing/,
  ],
  [
    "no own runs",
    (_dir, doc) => {
      doc.workloads[0].own_runs = 0;
    },
    /measured no own runs/,
  ],
  [
    "no verdict digest",
    (_dir, doc) => {
      doc.workloads[0].scenarios[0].verdict_sha256 = "x";
    },
    /carries no verdict/,
  ],
  [
    "a call that took no time",
    (_dir, doc) => {
      doc.workloads[0].scenarios[0].warm.calls_us[0] = 0;
    },
    /a call took no time/,
  ],
  [
    "a wrong median",
    (_dir, doc) => {
      doc.workloads[0].scenarios[0].warm.median_us += 1;
    },
    /median or maximum/,
  ],
  [
    "a wrong maximum",
    (_dir, doc) => {
      doc.workloads[0].scenarios[0].warm.max_us += 1;
    },
    /median or maximum/,
  ],
  [
    "a debug binary",
    (_dir, doc) => {
      doc.build.profile = "debug";
    },
    /non-release/,
  ],
  [
    "a load run",
    (_dir, doc) => {
      doc.load_workers = 16;
    },
    /load run/,
  ],
  [
    "a smaller workload",
    (_dir, doc) => {
      doc.workloads[0].shape = [2, 37, 4, 230];
    },
    /foreign workload at scale 1/,
  ],
  [
    "no scale-1 workload",
    (_dir, doc) => {
      doc.workloads.pop();
    },
    /foreign workloads: scales $/,
  ],
  [
    "a second scale beside it",
    (_dir, doc) => {
      doc.workloads.push({ ...doc.workloads[0], scale: 10 });
    },
    /foreign workloads: scales 1,10/,
  ],
  [
    "a missing class",
    (_dir, doc) => {
      delete doc.workloads[0].class_counts.live;
    },
    /missing a recovery class/,
  ],
  [
    "a missing scenario",
    (_dir, doc) => {
      doc.workloads[0].scenarios.pop();
    },
    /scenarios are none,owed/,
  ],
  [
    "no cold sample",
    (_dir, doc) => {
      doc.workloads[0].scenarios[0].cold = null;
    },
    /incomplete telemetry: record\.workloads\[0\]\.scenarios\[0\]\.cold is not object/,
  ],
  [
    "no git counted",
    (_dir, doc) => {
      doc.workloads[0].scenarios[1].warm_git = 0;
      doc.workloads[0].scenarios[1].cold_git = 0;
    },
    /counted no git/,
  ],
  [
    "no host-shaped workload",
    (_dir, doc) => {
      delete doc.host;
    },
    /record.host is missing/,
  ],
  [
    "a smaller host-shaped workload",
    (_dir, doc) => {
      doc.host.shape = [20, 371, 41, 2308, 0, 0];
    },
    /foreign host-shaped workload/,
  ],
  [
    "a host that was never aged",
    (_dir, doc) => {
      doc.host.moved = 0;
    },
    /was not aged/,
  ],
  [
    "a host whose aging landed nothing",
    (_dir, doc) => {
      doc.host.landed = 0;
    },
    /was not aged/,
  ],
  [
    "a host-shaped class declared with no branch",
    (_dir, doc) => {
      doc.host.class_counts.unknown = 0;
    },
    /declares classes/,
  ],
  [
    "a cold first read that took no time",
    (_dir, doc) => {
      doc.host.reads[0].cold_us = 0;
    },
    /its cold first read took no time/,
  ],
  [
    "a host-shaped class missing",
    (_dir, doc) => {
      delete doc.host.class_counts.landed;
    },
    /declares classes/,
  ],
  [
    "a host-shaped read missing",
    (_dir, doc) => {
      doc.host.reads.splice(1, 1);
    },
    /host-shaped reads are/,
  ],
  [
    "nine host-shaped calls",
    (_dir, doc) => {
      doc.host.reads[0].warm.calls_us.pop();
    },
    /incomplete host-shaped unpublished-host/,
  ],
  [
    "a host listing with no cold first read",
    (_dir, doc) => {
      doc.host.reads[0].cold_us = null;
    },
    /only the host listing states its cold first read/,
  ],
  [
    "a cold read beside the acknowledgement",
    (_dir, doc) => {
      doc.host.reads[1].cold_us = 1;
    },
    /only the host listing states its cold first read/,
  ],
  [
    "a host-shaped read that counted no git",
    (_dir, doc) => {
      doc.host.reads[1].git = 0;
    },
    /host-shaped acknowledge counted no git/,
  ],
  [
    "a host-shaped read with no verdict",
    (_dir, doc) => {
      doc.host.reads[2].verdict_sha256 = "x";
    },
    /host-shaped stop-guard-none carries no verdict/,
  ],
];

for (const [name, spoil, expected] of refusals) {
  test(`the reader refuses ${name}`, () => {
    const doc = record();
    const invocation = {
      state: "complete",
      run_id: runId,
      binary: schema["x-binary"],
      binary_sha256: sha(binaryBytes),
      source_sha256: sourceFingerprint(),
    };
    const dir = directory(doc, invocation);
    spoil(dir, doc, invocation);
    if (!["a missing record", "an unreadable record"].includes(name)) {
      writeFileSync(join(dir, schema["x-record"]), JSON.stringify(doc));
    }
    if (!["a missing invocation", "an incomplete invocation"].includes(name)) {
      writeFileSync(join(dir, schema["x-invocation"]), JSON.stringify(invocation));
    }
    assert.throws(() => readRecord(dir), expected);
    rmSync(dir, { recursive: true });
  });
}

const command = fileURLToPath(new URL("./stop-guard-unpublished-budget.mjs", import.meta.url));

test("the budget command reports each mode through the SDK, and refuses naming the journey", () => {
  const dir = directory();
  for (const [args, value] of [
    [[], 0.102004],
    [["--cold"], 0.302004],
    [["--host-shaped", "unpublished-host"], 0.200004],
    [["--host-shaped", "acknowledge"], 0.201004],
    [["--host-shaped", "stop-guard"], 0.204004],
  ]) {
    const result = join(dir, "result.json");
    const ran = spawnSync(process.execPath, [command, ...args], {
      env: { ...process.env, ONEBUDGETSPEC_RESULT: result, ONEPIPELINE_BUDGET_RECORDS: dir },
      encoding: "utf8",
    });
    assert.equal(ran.status, 0, ran.stderr);
    const reported = JSON.parse(readFileSync(result, "utf8"));
    assert.equal(reported.value, value, JSON.stringify(reported));
    // The warm budget's breakdown is the timed journey's whole wall time and its
    // preparation's share of it, the record's own figures: what every manager turn's
    // stop hook waits on is the call, and this says what measuring it cost.
    assert.equal(
      reported.detail.includes("the timed journey took 90s, 40s (44%) of it preparation"),
      args.length === 0,
      reported.detail,
    );
    if (args[0] === "--host-shaped") {
      const detail = JSON.stringify(reported);
      assert.match(detail, /onevcs-read 0\.150s, render 0\.002s/, detail);
      assert.match(detail, /20 branch\(es\) re-derived/, detail);
      assert.equal(
        /cold first read 4s \(stated, not budgeted\)/.test(detail),
        args[1] === "unpublished-host",
        detail,
      );
    }
    rmSync(result);
  }
  rmSync(join(dir, schema["x-record"]));
  const refused = spawnSync(process.execPath, [command], {
    env: {
      ...process.env,
      ONEBUDGETSPEC_RESULT: join(dir, "r.json"),
      ONEPIPELINE_BUDGET_RECORDS: dir,
    },
    encoding: "utf8",
  });
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /next: run 'just stop-verdict-journeys'/);
  rmSync(dir, { recursive: true });
});

const invocation = fileURLToPath(
  new URL("./stop-guard-unpublished-invocation.mjs", import.meta.url),
);

function invoke(dir, ...program) {
  return spawnSync(process.execPath, [invocation, ...program], {
    env: { ...process.env, ONEPIPELINE_BUDGET_RECORDS: dir },
    encoding: "utf8",
  });
}

test("--record selects the record beside it, yields to the override, and refuses another file", () => {
  const good = directory();
  const otherwise = directory();
  const scratch = mkdtempSync(join(tmpdir(), "stop-guard-record-"));
  const result = join(scratch, "result.json");
  const command = (args, env = {}) => {
    const clean = { ...process.env, ONEBUDGETSPEC_RESULT: result, ...env };
    if (!env.ONEPIPELINE_BUDGET_RECORDS) delete clean.ONEPIPELINE_BUDGET_RECORDS;
    rmSync(result, { force: true });
    return spawnSync(process.execPath, ["scripts/stop-guard-unpublished-budget.mjs", ...args], {
      encoding: "utf8",
      env: clean,
    });
  };
  const named = join(good, "stop-guard-unpublished.json");
  const selected = command(["--record", named]);
  assert.equal(selected.status, 0, selected.stderr);
  assert.equal(JSON.parse(readFileSync(result, "utf8")).value, 0.102004);

  writeFileSync(named, "not json");
  const garbage = command(["--record", named]);
  assert.equal(garbage.status, 1, "the named record is the one read");
  assert.match(garbage.stderr, /stop-guard-unpublished\.json is unreadable/);
  const overridden = command(["--record", named], {
    ONEPIPELINE_BUDGET_RECORDS: otherwise,
  });
  assert.equal(overridden.status, 0, overridden.stderr);

  for (const args of [["--record", join(good, "other.json")], ["--record"]]) {
    const refused = command(args);
    assert.equal(refused.status, 1);
    assert.match(refused.stderr, /--record names .*not the journey's stop-guard-unpublished\.json/);
  }
  for (const path of [good, otherwise, scratch]) rmSync(path, { recursive: true });
});

test("a producer that fails, cannot start, or is not named leaves no record a budget reads", () => {
  for (const [program, status] of [
    [[process.execPath, "-e", "process.exit(3)"], 3],
    [["/nonexistent/stop-verdict-producer"], 1],
    [[], 2],
  ]) {
    const dir = directory();
    const ran = invoke(dir, ...program);
    assert.equal(ran.status, status, ran.stderr);
    assert.match(ran.stderr, /next: run 'just stop-verdict-journeys'/);
    const manifest = JSON.parse(readFileSync(join(dir, schema["x-invocation"]), "utf8"));
    assert.equal(manifest.state, "failed");
    assert.throws(() => readFileSync(join(dir, schema["x-record"])), /ENOENT/);
    assert.throws(() => readRecord(dir), /is missing|incomplete/);
    rmSync(dir, { recursive: true });
  }
});

test("a producer that succeeds hands it the invocation identity it marked started", () => {
  const dir = directory();
  const ran = invoke(
    dir,
    process.execPath,
    "-e",
    "const fs=require('node:fs');fs.writeFileSync(process.argv[1], process.env.ONEPIPELINE_BUDGET_INVOCATION)",
    join(dir, "seen"),
  );
  assert.equal(ran.status, 0, ran.stderr);
  const seen = readFileSync(join(dir, "seen"), "utf8");
  const manifest = JSON.parse(readFileSync(join(dir, schema["x-invocation"]), "utf8"));
  assert.match(seen, /^[a-f0-9]{64}$/);
  assert.equal(manifest.run_id, seen);
  assert.equal(manifest.state, "started", "only the journey itself completes the invocation");
  rmSync(dir, { recursive: true });
});

test("the budget command refuses arguments it does not take, and a result it cannot report", () => {
  const dir = directory();
  for (const [args, env, said] of [
    [
      ["--warm"],
      { ONEBUDGETSPEC_RESULT: join(dir, "r.json") },
      /expected no arguments, --cold, or --host-shaped <unpublished-host\|acknowledge\|stop-guard>/,
    ],
    [
      ["--host-shaped", "everything"],
      { ONEBUDGETSPEC_RESULT: join(dir, "r.json") },
      /expected no arguments/,
    ],
    // Neither the dropped workload nor the journey's own time is a mode any more: the
    // journey's time is the warm budget's breakdown.
    [["--scale", "10"], { ONEBUDGETSPEC_RESULT: join(dir, "r.json") }, /expected no arguments/],
    [["--journey-time"], { ONEBUDGETSPEC_RESULT: join(dir, "r.json") }, /expected no arguments/],
    [[], {}, /ONEBUDGETSPEC_RESULT is missing/],
  ]) {
    const environment = { ...process.env, ONEPIPELINE_BUDGET_RECORDS: dir, ...env };
    if (!("ONEBUDGETSPEC_RESULT" in env)) delete environment.ONEBUDGETSPEC_RESULT;
    const ran = spawnSync(process.execPath, [command, ...args], {
      env: environment,
      encoding: "utf8",
    });
    assert.equal(ran.status, 1, ran.stderr);
    assert.match(ran.stderr, said);
    assert.match(ran.stderr, /next: run 'just stop-verdict-journeys'/);
  }
  rmSync(dir, { recursive: true });
});

test("an invocation that cannot reset or mark its records says so, naming the journey", () => {
  // A records directory that is a file: nothing can be reset under it.
  const scratch = mkdtempSync(join(tmpdir(), "stop-verdict-reset-"));
  const blocked = join(scratch, "not-a-directory");
  writeFileSync(blocked, "a file");
  const reset = invoke(blocked, process.execPath, "-e", "process.exit(0)");
  assert.equal(reset.status, 1, reset.stderr);
  assert.match(reset.stderr, /could not reset the records/);
  assert.match(reset.stderr, /next: run 'just stop-verdict-journeys'/);
  // A producer that fails and leaves the manifest unwritable: the marking fails too,
  // and the operator is told to remove what is there.
  const dir = directory();
  const manifest = join(dir, schema["x-invocation"]);
  const locking = invoke(
    dir,
    process.execPath,
    "-e",
    "require('node:fs').chmodSync(process.argv[1], 0o444); process.exit(4)",
    manifest,
  );
  spawnSync("chmod", ["644", manifest]);
  assert.equal(locking.status, 4, locking.stderr);
  assert.match(locking.stderr, /could not mark .* failed/);
  assert.match(locking.stderr, /remove it before reading budgets/);
  rmSync(dir, { recursive: true });
  rmSync(scratch, { recursive: true });
});

test("the reader refuses a producing binary it cannot read, keeping the cause", () => {
  const dir = directory();
  const binary = join(dir, schema["x-binary"]);
  spawnSync("chmod", ["000", binary]);
  assert.throws(
    () => readRecord(dir),
    /producing binary beside its record is unreadable: .*EACCES/,
  );
  spawnSync("chmod", ["644", binary]);
  rmSync(dir, { recursive: true });
});

/** A scratch root carrying one build-input manifest and the files it names. */
function manifestRoot(manifest) {
  const root = mkdtempSync(join(tmpdir(), "stop-verdict-inputs-"));
  mkdirSync(join(root, "scripts"), { recursive: true });
  mkdirSync(join(root, "src"), { recursive: true });
  writeFileSync(join(root, "src", "lib.rs"), "fn main() {}\n");
  writeFileSync(join(root, "Cargo.toml"), "[package]\n");
  writeFileSync(
    join(root, "scripts", "stop-guard-unpublished-build-inputs.json"),
    JSON.stringify(manifest),
  );
  return root;
}

test("the build-input manifest is refused unless every entry is a repository-relative path", () => {
  const good = {
    version: 1,
    files: ["Cargo.toml"],
    directories: ["src"],
    prefixes: [{ directory: "scripts", prefix: "stop-guard-unpublished" }],
  };
  const root = manifestRoot(good);
  assert.deepEqual(inputFiles(root), [
    "Cargo.toml",
    "scripts/stop-guard-unpublished-build-inputs.json",
    "src/lib.rs",
  ]);
  rmSync(root, { recursive: true });
  for (const [spoil, said] of [
    [{ version: 2 }, /unsupported build-input manifest version/],
    [{ extra: true }, /unknown fields extra/],
    [{ files: "Cargo.toml" }, /files is not a list/],
    [{ files: ["/etc/passwd"] }, /not a repository-relative path/],
    [{ directories: ["src/../.."] }, /not a repository-relative path/],
    [
      { prefixes: [{ directory: "scripts", prefix: "a/b" }] },
      /needs exactly a directory and a non-empty prefix/,
    ],
    [
      { prefixes: [{ directory: "scripts", prefix: "x", more: 1 }] },
      /needs exactly a directory and a non-empty prefix/,
    ],
  ]) {
    const root = manifestRoot({ ...good, ...spoil });
    assert.throws(() => inputFiles(root), said, JSON.stringify(spoil));
    rmSync(root, { recursive: true });
  }
  const linked = manifestRoot(good);
  symlinkSync("/etc", join(linked, "src", "linked"));
  assert.throws(() => inputFiles(linked), /unsupported build input src\/linked/);
  rmSync(linked, { recursive: true });
});

test("the fingerprint and the producing tier's Nx inputs name one set of files", () => {
  const root = fileURLToPath(new URL("../", import.meta.url));
  const nx = readNxConfig(root);
  const tier = JSON.parse(readFileSync(join(root, "tests/stop_verdict/project.json"), "utf8"));
  // Runtime digests cover manifest inputs, while the platform and digest script
  // are cache machinery rather than files compiled into the producing binary, and
  // the Nx configuration and its reader are what this test reads to expand them.
  const expand = (input) => {
    if (typeof input === "string") {
      if (
        [
          "{workspaceRoot}/scripts/nx-version-free-inputs.mjs",
          "{workspaceRoot}/scripts/nx-recipe-input.mjs",
          "{workspaceRoot}/.github/nx-version-files",
          "{workspaceRoot}/scripts/ensure-test-archive.sh",
          "{workspaceRoot}/scripts/nx-config.mjs",
          "{workspaceRoot}/nx.base.json",
        ].includes(input)
      )
        return [];
      return nx.namedInputs[input] ? nx.namedInputs[input].flatMap(expand) : [input];
    }
    if (
      input.runtime === "node -p process.platform" ||
      input.runtime?.endsWith("--ecosystem files")
    )
      return [];
    if (input.runtime?.startsWith("node scripts/nx-recipe-input.mjs ")) return ["justfile"];
    if (/--ecosystem cargo(?: --keep-version)?$/.test(input.runtime ?? ""))
      return ["Cargo.toml", "Cargo.lock"];
    if (input.runtime?.endsWith("--ecosystem npm")) return ["package.json", "package-lock.json"];
    assert.fail(`unrecognized build input: ${JSON.stringify(input)}`);
  };
  const declared = new Set(
    tier.targets.test.inputs
      .flatMap(expand)
      .map((input) => input.replace("{workspaceRoot}/", "").replace(/\/\*\*\/\*$/, "")),
  );
  const manifest = JSON.parse(
    readFileSync(join(root, "scripts/stop-guard-unpublished-build-inputs.json"), "utf8"),
  );
  const fingerprinted = new Set([
    ...manifest.files,
    ...manifest.directories,
    ...manifest.prefixes.map(({ directory, prefix }) => `${directory}/${prefix}*`),
  ]);
  assert.deepEqual([...declared].sort(), [...fingerprinted].sort());
});

test("the latency commands tolerate one outlier but report typically slow calls over budget", () => {
  const { budgets } = parse(readFileSync(new URL("../budgets.yaml", import.meta.url), "utf8"));
  for (const [suffix, mode] of [
    ["", "warm"],
    ["-cold", "cold"],
  ]) {
    const budget = budgets.find((row) => row.id === `stop-guard-unpublished-latency${suffix}`);
    const threshold = budget.threshold;
    const args = budget.command.slice(2);
    for (const slow of [false, true]) {
      const doc = record();
      const [{ scenarios }] = doc.workloads;
      for (const scenario of scenarios) {
        const typical = slow ? threshold * 1e6 + 40_000 : 40_000;
        scenario[mode] = {
          calls_us: [...Array(9).fill(typical), slow ? typical * 11 : 437_000],
          median_us: typical,
          max_us: slow ? typical * 11 : 437_000,
          load1: 46,
        };
      }
      // A different scenario owns the largest maximum, but the last one
      // owns the largest median and must be the one the command reports.
      const selected = scenarios.at(-1);
      const typical = selected[mode].median_us;
      scenarios[0][mode].calls_us[9] = selected[mode].max_us * 2;
      scenarios[0][mode].max_us = scenarios[0][mode].calls_us[9];
      selected[mode].calls_us[5] = typical + 2;
      selected[mode].calls_us[6] = typical + 2;
      selected[mode].calls_us[7] = typical + 2;
      selected[mode].calls_us[8] = typical + 2;
      selected[mode].median_us = typical + 1;
      const dir = directory(doc);
      try {
        const result = join(dir, "result.json");
        const ran = spawnSync(process.execPath, [command, ...args], {
          env: { ...process.env, ONEBUDGETSPEC_RESULT: result, ONEPIPELINE_BUDGET_RECORDS: dir },
          encoding: "utf8",
        });
        assert.equal(ran.status, 0, ran.stderr);
        const reported = JSON.parse(readFileSync(result, "utf8"));
        assert.equal(reported.value > threshold, slow, JSON.stringify(reported));
        assert.equal(reported.value, selected[mode].median_us / 1e6);
        assert.ok(
          reported.detail.includes(`slowest scenario ${selected.scenario}, median of 10 calls`),
        );
        assert.ok(reported.detail.includes(`(max ${selected[mode].max_us / 1e6}s)`));
      } finally {
        rmSync(dir, { recursive: true });
      }
    }
  }
});

const repository = fileURLToPath(new URL("../", import.meta.url));
const { budgets: catalog } = parse(readFileSync(join(repository, "budgets.yaml"), "utf8"));
const LABEL = "not-measured-on-pr";
// Every budget whose command is this reader: the timing budgets the timed journey's record feeds.
const TIMED = catalog
  .filter((budget) => budget.command[1] === "scripts/stop-guard-unpublished-budget.mjs")
  .map((budget) => budget.id)
  .sort();

test("the timed target checks every budget this record feeds, each labelled not-measured-on-pr", () => {
  assert.deepEqual(TIMED, [
    "stop-guard-unpublished-latency",
    "stop-guard-unpublished-latency-cold",
    "stop-guard-unpublished-latency-host",
    "unpublished-acknowledge-latency",
    "unpublished-host-latency",
  ]);
  for (const id of TIMED) {
    const budget = catalog.find((row) => row.id === id);
    assert.ok(budget.labels?.includes(LABEL), `${id} is not labelled ${LABEL}`);
    assert.deepEqual(budget.command.slice(2, 4), [
      "--record",
      "target/budget-records/stop-guard-unpublished.json",
    ]);
  }
  const evaluated = spawnSync("just", ["--evaluate", "stop-verdict-budgets"], {
    cwd: repository,
    encoding: "utf8",
  });
  assert.equal(evaluated.status, 0, evaluated.stderr);
  const checked = [...evaluated.stdout.matchAll(/--id (\S+)/g)].map((match) => match[1]).sort();
  assert.deepEqual(checked, TIMED, "the timed target's check and the record's budgets drift apart");
});

// A scratch copy of the tree with no timed record: the files these recipes read, the
// installed checker and node modules linked in, and `cargo` standing in for the builds a
// budget command could start, so nothing compiles.
function treeWithoutRecord() {
  const dir = mkdtempSync(join(process.env.ONEPIPELINE_NODE_SCRATCH_DIR || tmpdir(), "timed-"));
  const files = ["budgets.yaml", "justfile", "Cargo.toml", "package.json"];
  for (const name of ["scripts/stop-guard-unpublished-build-inputs.json"]) files.push(name);
  for (const name of [
    "budget.mjs",
    "budget.schema.json",
    "build.mjs",
    "invocation.mjs",
    "record.mjs",
  ])
    files.push(`scripts/stop-guard-unpublished-${name}`);
  for (const file of files) {
    mkdirSync(dirname(join(dir, file)), { recursive: true });
    copyFileSync(join(repository, file), join(dir, file));
  }
  symlinkSync(join(repository, "node_modules"), join(dir, "node_modules"), "dir");
  mkdirSync(join(dir, "target"));
  symlinkSync(join(repository, "target", "tools"), join(dir, "target", "tools"), "dir");
  mkdirSync(join(dir, "stand-ins"));
  writeFileSync(join(dir, "stand-ins", "cargo"), "#!/usr/bin/env bash\nexit 0\n", {
    mode: 0o755,
  });
  return dir;
}

function just(dir, recipe) {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !/^(GITHUB_|RUNNER_|ONEBUDGETSPEC_)/.test(key)),
  );
  const ran = spawnSync("just", [recipe], {
    cwd: dir,
    encoding: "utf8",
    env: { ...env, PATH: `${join(dir, "stand-ins")}:${process.env.PATH}` },
    timeout: 300_000,
  });
  const file = join(
    dir,
    "target",
    "budget-results",
    {
      budgets: "onepipeline.json",
      "_stop-verdict-budgets": "onepipeline-stop-verdict.json",
    }[recipe],
  );
  const results = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")).results : undefined;
  return { status: ran.status, out: `${ran.stdout}${ran.stderr}`, results };
}

test("without the timed record, the timed target fails and a pull request's budgets leave it out", () => {
  const dir = treeWithoutRecord();
  try {
    const timed = just(dir, "_stop-verdict-budgets");
    assert.notEqual(timed.status, 0, `the timed target passed without its record:\n${timed.out}`);
    assert.ok(timed.results, `the timed target saved nothing:\n${timed.out}`);
    assert.deepEqual(timed.results.map((result) => result.id).sort(), TIMED);
    for (const result of timed.results) {
      assert.equal(result.verdict, "error", JSON.stringify(result));
      assert.match(result.error, /exited with status 1/, JSON.stringify(result));
    }
    assert.match(timed.out, /stop-guard-unpublished-invocation\.json is missing/);
    assert.match(timed.out, /next: run 'just stop-verdict-journeys'/);

    // The root check a pull request's `test-linux` runs: every other budget is still
    // checked (and errors here, with no record of its own), and none of these is.
    const root = just(dir, "budgets");
    assert.ok(root.results, `just budgets saved nothing:\n${root.out}`);
    const checked = root.results.map((result) => result.id);
    assert.ok(checked.length > 0, root.out);
    for (const id of TIMED) assert.ok(!checked.includes(id), `just budgets checked ${id}`);
    assert.ok(
      !catalog.some((budget) => budget.labels?.includes(LABEL) && checked.includes(budget.id)),
      `just budgets checked a budget labelled ${LABEL}: ${checked.join(", ")}`,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
