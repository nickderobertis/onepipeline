# Idle GitHub spend spike

Run on Linux with the dispatch's existing writable scratch directory:

```sh
python tests/github_spend/run.py
```

This opt-in, throwaway measurement runs the current engine built with release optimization and linked
onevcs, real local git origins, the registry and event streams. Only GitHub is
substituted, through the existing fake-gh. Real `sleep` command nodes keep drivers
idle without dispatching any agent. No GitHub credential or shared allowance is
used. Cargo may download missing Rust dependencies.

The command generates one fixture per scale and restores that same fixture for
baseline/candidate and driver-count comparisons. It separates cold discovery from
six intervals, enabling debug assertions only for the root package through a
command-line Cargo profile setting so its existing test clock remains available,
and advancing that journey clock by 601 seconds after
each completed interval. It measures 23 repositories/110 retained sessions with
one and four drivers, then 230/1100 with forty drivers. Counts are GitHub **CLI
invocations**, grouped by sweep, repository and operation; they are not a proof of
gh's internal HTTP request count or GitHub's resource-specific quota charges.

The candidate is a shared, locked observer cache at the GitHub process boundary:
successful replies last at most two hours, while failed replies are shared within
one interval and retried next interval. Local branch tips, session records and
streams invalidate replies immediately. The real retirement implementation still
decides and performs every deletion. Recovery probes cover changed tips, remote
reopening, local republication, late merges, refused deletions and retry, failed
reads, driver death/adoption and death while holding an observer lock.

Logs, full results and generated fixtures live under
`ONEPIPELINE_NODE_SCRATCH_DIR`; `github-spend-results.json` contains the aggregated
results. `--scale small` and `--scale large` select narrower measurements.
`--large-sweeps 2` selects the manager-approved shorter large-cohort probe; the
default remains six intervals. Large probes share a 90-minute outer bound;
`--deadline-unix` supplies an earlier absolute bound. A partial probe records its
actual prefix and interruption explicitly, and is never reported as a full sweep.
The wait checks driver liveness and ledger/fetch/sweep progress. `--reuse-fixtures` is for repeat experiments over an already generated fixture;
omit it after changing the fixture generator. The target's empty opt-in Cargo
feature keeps this measurement out of ordinary test runs. This is neither
production code nor a new durable acceptance suite.

For the separate one-off process/telemetry calibration, after generating the small
fixture in a fresh dispatch scratch directory:

```sh
python tests/github_spend/overhead.py
```

It measures 100 real refused observer calls in each mode, then replays their
telemetry appends. It writes `observer-overhead.json` beside the cohort results.
