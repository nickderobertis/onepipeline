import { readFileSync } from "node:fs";
import { report } from "@onebudgetspec/sdk";

// llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] one producer, the
// `budget` verb of `tests/host_history/cli.rs` over the record type in `profile.rs`, and this
// one reader run back to back in the `onepipeline-host-history` project's `test` and `timed`
// targets, so a drifted field throws here or reaches onebudgetspec as a non-finite result,
// which it refuses.
const [figure, path] = process.argv.slice(2);
if (!["seconds", "growth"].includes(figure) || path === undefined) {
  throw new Error("usage: host-reads-budget.mjs seconds|growth RECORD");
}
const recording = JSON.parse(readFileSync(path, "utf8"));
if (recording.schema !== 1) throw new Error(`${path}: schema ${recording.schema} is not 1`);

const mb = (bytes) => `${(bytes / 1e6).toFixed(1)} MB`;
const sorted = (values) => [...values].sort((a, b) => a - b);
const median = (values) => {
  const ordered = sorted(values);
  const half = Math.floor(ordered.length / 2);
  return ordered.length % 2 === 1 ? ordered[half] : (ordered[half - 1] + ordered[half]) / 2;
};
/** The workload a budget states, which a record must be of to be read as its figure. */
const holds = (host, wanted) => {
  for (const [key, value] of Object.entries(wanted)) {
    if (host.shape[key] !== value) {
      throw new Error(`the host holds ${key} ${host.shape[key]}, not the budget's ${value}`);
    }
  }
};
/** What of a command's own thread was spent inside onevcs. */
const inOnevcs = (record) => {
  const spans = (record.spans.spans ?? []).filter(({ name }) => name.startsWith("onevcs:"));
  return spans.reduce((sum, span) => sum + span.self_wall_ms, 0) / 1000 / record.wall_seconds;
};

const reporters = {
  seconds({ host, times }) {
    holds(host, { runs: 1000, journal_bytes: 5e8, sessions: 6000, repositories: 20 });
    holds(host, { undecided_branches: 45 });
    const each = Object.entries(host.commands).map(([name, records]) => {
      if (records.length !== times || times < 10) {
        throw new Error(`${name} was timed ${records.length} times, not ten`);
      }
      const of = (field) => records.map((record) => record[field]);
      return { name, slowest: Math.max(...of("wall_seconds")), records, of };
    });
    const worst = each.reduce((a, b) => (b.slowest > a.slowest ? b : a));
    const detail = each.map(
      ({ name, slowest, records, of }) =>
        `${name} median ${median(of("wall_seconds")).toFixed(3)} s, slowest ` +
        `${slowest.toFixed(3)} s, CPU ${median(of("cpu_seconds")).toFixed(3)} s, peak ` +
        `${mb(Math.max(...of("peak_rss_bytes")))}, read ${mb(median(of("read_bytes")))}, ` +
        `${Math.round(100 * median(records.map(inOnevcs)))}% in onevcs`,
    );
    report(
      worst.slowest,
      `host load ${host.load}; slowest: ${worst.name}; ${detail.join("; ")}; the first ` +
        `listing, which folds every run once, took ${host.first_goals_seconds.toFixed(1)} s`,
    );
  },
  growth({ few, many }) {
    holds(few, { runs: 100, journal_bytes: 5e7, settled_history_bytes: 0, sessions: 600 });
    holds(many, { runs: 100, journal_bytes: 5e7, settled_history_bytes: 4.5e8, sessions: 6000 });
    // What is added is other managers' sessions: the asked one's own history stands still.
    const own = [few.own, many.own];
    const bytes = own.map((of) => of.stream_bytes);
    if (own[0].sessions !== own[1].sessions || Math.abs(bytes[1] - bytes[0]) > 0.1 * bytes[0]) {
      throw new Error(`the asked session's own history differs: ${JSON.stringify(own)}`);
    }
    const each = Object.keys(few.commands).map((name) => {
      const [[small], [large]] = [few.commands[name], many.commands[name]];
      return { name, small, large, grew: (large.read_bytes - small.read_bytes) / 1e6 };
    });
    const worst = each.reduce((a, b) => (b.grew > a.grew ? b : a));
    const detail = each.map(
      ({ name, small, large }) =>
        `${name} ${mb(small.read_bytes)} to ${mb(large.read_bytes)}, opens ${small.opens} to ` +
        `${large.opens}`,
    );
    // A command may read a little less beside more history; that is no growth.
    report(
      Math.max(0, worst.grew),
      `most: ${worst.name}; ${detail.join("; ")}; the asked session's own ${own[1].sessions} ` +
        `recorded sessions, ${mb(bytes[0])} and ${mb(bytes[1])}`,
    );
  },
};
reporters[figure](recording);
// llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
