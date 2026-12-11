#!/usr/bin/env node
// Report the GitHub requests the human-item write workload spent; this command runs no write.
//
// `budgets.yaml`'s `human-item-add-github-requests` runs this with `add`, and
// `human-item-retry-pass-github-requests` with `retry`. The record is the e2e journey's
// (`tests/e2e/human_board_projection.rs`): over a host journal of 100 plan-owned tasks whose
// board copies failed, naming 10 repositories a host rule declares public, it counted every
// request the GitHub loopback answered and every visibility read the linked `onevcs` made, for
// each step apart. The figure is their sum: `add` is the raise of one new task and the answer of
// one open question, and `retry` is one recovery pass.
import { readFileSync } from "node:fs";
import { report } from "@onebudgetspec/sdk";

const record = process.argv[2] ?? "target/budget-records/human-item-write-quota.json";
const which = process.argv[3];
/** The workload both budgets state, which a record must be the whole of to be reported. */
const WORKLOAD = {
  failed_tasks: 100,
  repositories: 10,
  declared: "public",
  raised_repositories: 3,
};
/** The steps the journey measures, in the order it runs them. */
const STEPS = ["raise", "question", "answer", "pass"];
/** What each budget sums, and its id. */
const FIGURES = {
  add: { steps: ["raise", "answer"], id: "human-item-add-github-requests" },
  retry: { steps: ["pass"], id: "human-item-retry-pass-github-requests" },
};
/** The counts each step carries, every one a nonnegative integer. */
const COUNTS = [
  "loopback_requests",
  "plan_reads",
  "board_field_reads",
  "board_writes",
  "lookups",
  "tasks_attempted",
  "earlier_failed_attempts",
  "boundary_processes",
];
const journey =
  "run just test-e2e 'test(=human_board_projection::a_write_spends_requests_only_on_the_task_it_wrote_and_a_pass_on_the_tasks_it_takes)'";
let next = `${journey} to record the workload, then rerun this budget through 'onebudgetspec check budgets.yaml'`;

function fail(message) {
  throw new Error(`unreadable: ${message}`);
}

function readRecord() {
  let text;
  try {
    text = readFileSync(record, "utf8");
  } catch (error) {
    throw new Error(error.code === "ENOENT" ? "missing" : `unreadable: ${error.message}`);
  }
  let held;
  try {
    held = JSON.parse(text);
  } catch (error) {
    fail(error.message);
  }
  if (held === null || typeof held !== "object" || held.schema_version !== 1) {
    fail("schema_version must be 1");
  }
  if (held.workload === null || typeof held.workload !== "object") fail("workload must be given");
  for (const [key, wanted] of Object.entries(WORKLOAD)) {
    if (held.workload[key] !== wanted) {
      fail(`workload.${key} must be ${wanted}: the record is not the workload the budget states`);
    }
  }
  if (Object.keys(held.workload).length !== Object.keys(WORKLOAD).length) {
    fail("workload names more than the budget states");
  }
  if (!Array.isArray(held.steps) || held.steps.map((step) => step?.step).join() !== STEPS.join()) {
    fail(`steps must be ${STEPS.join(", ")}, in order`);
  }
  for (const [n, step] of held.steps.entries()) {
    for (const name of COUNTS) {
      const value = step[name];
      if (!Number.isSafeInteger(value) || value < 0) {
        fail(`steps[${n}].${name} must be a nonnegative integer`);
      }
    }
    if (
      !Array.isArray(step.visibility_reads) ||
      !step.visibility_reads.every((repository) => typeof repository === "string" && repository)
    ) {
      fail(`steps[${n}].visibility_reads must list the repositories read`);
    }
  }
  return held;
}

/** One step's requests: what the loopback answered and what onevcs read of GitHub. */
const spent = (step) => step.loopback_requests + step.visibility_reads.length;

function describe(step) {
  const read = step.visibility_reads.length === 0 ? "none" : step.visibility_reads.join(", ");
  return (
    `${step.step}: ${spent(step)} requests — ${step.plan_reads} plan reads, ` +
    `${step.board_field_reads} board-field reads, ${step.board_writes} board writes, ` +
    `${step.lookups} lookups, visibility reads ${read}; ${step.tasks_attempted} tasks attempted, ` +
    `${step.earlier_failed_attempts} of them earlier-failed; ` +
    `${step.boundary_processes} onevcs boundary processes`
  );
}

function measure(held, figure) {
  const steps = held.steps.filter((step) => figure.steps.includes(step.step));
  const value = steps.reduce((sum, step) => sum + spent(step), 0);
  const context = held.steps.filter((step) => !figure.steps.includes(step.step));
  const detail = [
    `${value} GitHub requests for ${figure.steps.join(" and ")} over a journal of 100 earlier-failed ` +
      "plan-owned tasks naming 10 repositories declared public",
    ...steps.map(describe),
    ...context.map((step) => `context, not charged — ${describe(step)}`),
  ].join(". ");
  return { value, detail };
}

function main() {
  try {
    const figure = FIGURES[which];
    if (figure === undefined) {
      next = "name the figure to report: add or retry";
      throw new Error(`the figure must be add or retry, not ${JSON.stringify(which)}`);
    }
    const held = readRecord();
    next = `ensure ONEBUDGETSPEC_RESULT names a writable file, then rerun 'onebudgetspec check budgets.yaml --id ${figure.id}'`;
    const { value, detail } = measure(held, figure);
    if (!report(value, detail)) {
      next = `invoke this command through 'onebudgetspec check budgets.yaml --id ${figure.id}'`;
      throw new Error("ONEBUDGETSPEC_RESULT is missing; invoke through onebudgetspec");
    }
  } catch (error) {
    console.error(`${record}: ${error.message}\nnext: ${next}`);
    process.exitCode = 1;
  }
}

main();
