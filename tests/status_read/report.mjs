import { readFileSync } from "node:fs";
import { report } from "@onebudgetspec/sdk";

// llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] one producer,
// `tests/status_read/main.rs`, and this one reader run back to back over one tree in the
// `onepipeline-status-read:test` target, so a drifted field throws here or reaches
// onebudgetspec as a missing or non-finite result, which it refuses.
// llmlint: ignore-block[changed_behavior_has_e2e] the `onepipeline-status-read:test` target
// drives it end to end: the journey writes the recording, then `onebudgetspec check` runs
// this, its only interface, and refuses a figure over its threshold by name.
// llmlint: ignore-block[boundary_inputs_validated] onebudgetspec owns validating what a
// reported budget's command hands it; this reads only the recording the same target's journey
// wrote, and what it refuses below is a corpus without its drivers, not malformed input.
const [path, flag, metric] = process.argv.slice(2);
if (flag !== "--metric" || !["status", "results", "transcript"].includes(metric)) {
  throw new Error("usage: report.mjs RECORD --metric status|results|transcript");
}
const recording = JSON.parse(readFileSync(path, "utf8"));
const phase = (read, name) => {
  const wall = read.phases?.phases?.[name]?.wall_ms;
  if (typeof wall !== "number") throw new Error(`the recording holds no ${name} phase`);
  return `${wall.toFixed(1)} ms`;
};
if (recording.schema !== 2) throw new Error(`schema ${recording.schema} is not 2`);
const load = `host load ${recording.host_load}`;
/** One run's ten reads, its slowest's phases, and how often it parsed the command queue. */
const reads = (name, run) => {
  if (run.askers > 1) throw new Error(`one read of the ${name} run started ${run.askers} processes`);
  if (run.reads !== 10) throw new Error(`the ${name} run was read ${run.reads} times, not ten`);
  return (
    `${name} run median ${run.median.toFixed(3)} s, slowest ${run.slowest.toFixed(3)} s (read ` +
    `${phase(run, "read")}, render ${phase(run, "render")}, command queue parsed ` +
    `${run.queue_reads} times, ${run.askers} process started)`
  );
};

const reporters = {
  status({ status: s }) {
    const missing = [];
    if (s.checkpoint_bytes < 6_500_000) {
      missing.push(`the run's checkpoint is ${s.checkpoint_bytes} bytes, under 6.5 MB`);
    }
    if (s.streams < 2_000) missing.push(`the run holds ${s.streams} streams, under 2,000`);
    if (s.stand_in_starts !== 0) {
      missing.push(`the stand-in provider CLI started ${s.stand_in_starts} times in the default read`);
    }
    if (s.queue_bytes.large < 3_650_000 || s.queue_bytes.live < 2_550_000) {
      missing.push(`the command queues hold ${s.queue_bytes.large} and ${s.queue_bytes.live} bytes`);
    }
    if (missing.length > 0) throw new Error(`the corpus lacks its drivers: ${missing.join("; ")}`);
    report(
      s.seconds,
      `${load}; ${reads("large", s.large)}; ${reads("small", s.small)}; ` +
        `${reads("live", s.live)}, GitHub answering after ${recording.github_seconds} s; ` +
        `checkpoint ${s.checkpoint_bytes} bytes, ${s.records} records, ${s.streams} streams, ` +
        `${s.run_directories} run directories, ${s.onevcs_sessions} onevcs sessions, ` +
        `stand-in provider CLI started ${s.stand_in_starts} times`,
    );
  },
  results({ results: r }) {
    if (r.streams < 2_000) throw new Error(`the run holds ${r.streams} streams, under 2,000`);
    report(
      r.seconds,
      `${load}; ${reads("large", r.large)}; ${reads("live", r.live)}; ` +
        `${r.records} records, ${r.streams} streams`,
    );
  },
  transcript({ transcript: t }) {
    if (t.unresolved !== 0) {
      throw new Error(`${t.unresolved} of ${t.references} references did not resolve`);
    }
    report(
      t.seconds,
      `${load}; ${t.references} references into ${t.session_files} session files, ` +
        `${t.session_bytes} bytes in all`,
    );
  },
};
reporters[metric](recording);
// llmlint: ignore-end[boundary_inputs_validated]
// llmlint: ignore-end[changed_behavior_has_e2e]
// llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
