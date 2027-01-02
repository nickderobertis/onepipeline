// Report what the `host-actions-e2e` project's journeys recorded; this measures nothing.
//
//   host-actions-budget.mjs RECORD            the slowest invocation of `host-actions.json`
//   host-actions-budget.mjs requests RECORD   the most requests of `host-action-requests.json`
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { report } from "@onebudgetspec/sdk";

/** The commands each record holds, which it must hold every one of to be reported. */
const REPLIES = ["reply, a note", "reply, an amendment", "reply, a new node"];
const COUNTED = ["plan check", "start --detach", ...REPLIES];
const TIMED = ["raise", "answer", "report", ...COUNTED];

function fail(why) {
  throw new Error(why);
}

function number(value, what) {
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) fail(`${what} is no figure`);
  return value;
}

/** Whether `held` names each of `wanted` exactly `times` times, and nothing else. */
function complete(held, wanted, times) {
  for (const command of wanted) {
    const found = held.filter((one) => one.command === command).length;
    if (found !== times) fail(`${command} was run ${found} times, not ${times}`);
  }
  if (held.length !== wanted.length * times) fail("the record holds a command no budget names");
}

const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length / 2;
  return sorted.length % 2 ? sorted[Math.floor(middle)] : (sorted[middle - 1] + sorted[middle]) / 2;
};

const PARTS = [
  ["local_seconds", "local work"],
  ["github_seconds", "waiting on GitHub"],
  ["lock_seconds", "on locks"],
  ["driver_seconds", "on the driver"],
];

/** The slowest single invocation, and each command's part in it. */
export function seconds(record) {
  const { samples, workload } = record;
  complete(samples, TIMED, number(workload.times, "the workload's times"));
  const wall = (sample) => number(sample.wall_seconds, `${sample.command}'s time`);
  const slowestOf = (some) => some.reduce((a, b) => (wall(b) > wall(a) ? b : a));
  const slowest = slowestOf(samples);
  const line = (command) => {
    const own = samples.filter((sample) => sample.command === command);
    const worst = slowestOf(own);
    const parts = PARTS.map(([field, name]) => `${number(worst[field], field).toFixed(2)} ${name}`);
    return (
      `${command}: median ${median(own.map(wall)).toFixed(2)} s, slowest ${wall(worst).toFixed(2)} s ` +
      `(${parts.join(", ")}), ${Math.max(...own.map((sample) => sample.requests))} requests`
    );
  };
  const loads = samples.map((sample) => number(sample.load, "a load"));
  return {
    value: wall(slowest),
    detail:
      `slowest ${slowest.command}, one of ${samples.length}; ${TIMED.map(line).join("; ")}; ` +
      `host ${record.host}, load ${Math.min(...loads)} to ${Math.max(...loads)}; ` +
      `${workload.runs} runs, ${(workload.journal_bytes / 1e6).toFixed(0)} MB of journals, ` +
      `${workload.sessions} sessions, ${workload.open_items} items, a driver of ` +
      `${(workload.driver.journal_bytes / 1e6).toFixed(0)} MB`,
  };
}

/** The most requests one command spent, and every command's. */
export function requests(record) {
  const { commands, workload } = record;
  complete(commands, COUNTED, 2);
  const spent = commands.map(({ command, visibility, requests: made }) => {
    if (!Array.isArray(made)) fail(`${command} lists no requests`);
    return { made, said: `${command}, visibility ${visibility}: ${made.length ? made.join(" + ") : "none"}` };
  });
  return {
    value: Math.max(...spent.map(({ made }) => made.length)),
    detail:
      `${workload.steps} nodes naming ${workload.repositories} repositories; ` +
      spent.map(({ said }) => said).join("; "),
  };
}

function main(words) {
  const counting = words[0] === "requests";
  const path = words[counting ? 1 : 0];
  const figure = (counting ? requests : seconds)(JSON.parse(readFileSync(path, "utf8")));
  if (!report(figure.value, figure.detail)) fail("run this through `onebudgetspec check budgets.yaml`");
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    const recipe = process.argv[2] === "requests" ? "_host-actions-journeys" : "host-actions-journey";
    console.error(`${error.message}\nnext: run \`just ${recipe}\`, which writes the record, and check again`);
    process.exitCode = 1;
  }
}
