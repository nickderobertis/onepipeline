# Canonical command surface for onepipeline.
#
# `just bootstrap` works from a clean clone; `just check` is the deterministic
# quality gate and `just gate` is the complete pre-push bar (check + the llmlint
# diff tier). Recipes are quiet on success and specific on failure.
#
# This is a monorepo: the repo-wide verbs delegate to Nx, which fans the
# uniformly-named target out across every project. They never loop over projects
# by hand. What a target *does* stays with its project — the `_crate-*` recipes
# below are the Rust crate's own tools, and packaging/project.json names its.

set shell := ["bash", "-eu", "-o", "pipefail", "-c"]

# Recipe parameters reach a recipe's shell as `$1`, `$2`, ... as well as through
# `{{ }}`. The judged tier takes its base and its options that way: a value
# interpolated into shell source is read as shell before anything can validate it,
# and that one is typed at a command line.
set positional-arguments := true

# llmlint: ignore-file[tool_output_is_signal] recipes that hand straight to cargo,
# clippy, rustdoc, or cargo-deny inherit those tools' diagnostics, which already
# name the exact problem and its fix; a wrapper message would bury them. The
# recipes whose failure needs project-level context (_crate-fmt-check,
# _crate-coverage-clean, _crate-coverage, _crate-msrv) add one explicitly.

# The store every plan is read out of is linked into this crate (`onetaskgraph-core`
# in `[workspace.dependencies]`), so cargo builds it with everything else and the
# release is the one `Cargo.lock` resolves. The `onetaskgraph` **binary** is installed
# for one reason only: the template journeys (`tests/e2e/templates.rs`) pipe
# `onepipeline template resolve --json` into the released `onetaskgraph task create
# --template-loader -`, which is the seam those journeys prove. It is installed at this
# release into this clone's own build directory, never onto `PATH`, and
# `tests/linked_engines.rs` fails if this line ever names a release other than the one
# the lock links.
onetaskgraph-version := "0.23.0"
onetaskgraph-root := justfile_directory() / "target" / "tools" / ("onetaskgraph-" + onetaskgraph-version)

# The budget checker `budgets.yaml` is measured with (`just budgets`), installed at this
# release into this clone's own build directory, never onto `PATH`, as `onetaskgraph` is above.
onebudgetspec-version := "0.2.0"
onebudgetspec-root := justfile_directory() / "target" / "tools" / ("onebudgetspec-" + onebudgetspec-version)

# The pruner `just pool-maintenance` runs, installed onto `PATH` by `bootstrap` (the
# `pool-maintenance` project's) at this release and no other: onevcs runs that recipe in
# an idle warm-pool slot (`onevcs.toml`), outside any build directory of this clone.
prune-superseded-version := "0.1.1"

# The renderer the visual-docs capture draws each scene with (`just screenshots`).
# NOT part of `check`, `gate` or `bootstrap`: screenshots are informational, and
# this is the only version of `freeze` a capture of this repository is ever taken
# with.
#
# **This is the only place the release is named.** `just screenshots-tools`
# installs it from here, and CI installs it through `screenshots/install-freeze.sh`,
# which reads this very line out of this file rather than keeping a second pin
# that could drift from it. Bumping it reflows every shot: bless once and commit
# the new baseline with the images.
freeze-version := "0.2.2"

# The MSRV has one source of truth — Cargo.toml's `rust-version` — so `just msrv`
# cannot promise a floor the manifest no longer declares. CI reads the same field.
msrv-version := `sed -n 's/^rust-version *= *"\([^"]*\)".*/\1/p' Cargo.toml`

# Keep the gate's own output to signal: successes are silent, failures are not.
export CARGO_TERM_QUIET := "true"

# List available recipes.
default:
    @just --list

# Every project's `bootstrap` target, so one clean-clone command provisions the
# whole graph rather than the crate alone. Serialized: the projects share
# installers, and two of those running at once race the same directory.
# Set up the project from a clean clone.
bootstrap:
    @bash scripts/nx.sh run-many -t bootstrap --parallel=1

# The Rust crate's own provisioning (the `onepipeline:bootstrap` target).
_crate-bootstrap:
    @rustup show active-toolchain >/dev/null 2>&1 || rustup toolchain install
    @rustup component add rustfmt clippy llvm-tools >/dev/null \
      || { echo "cannot add toolchain components — install rustup (https://rustup.rs/) and re-run" >&2; exit 1; }
    @just _ensure-tool cargo-nextest
    @just _ensure-tool cargo-llvm-cov
    @just _ensure-strace
    @just _ensure-userns
    @just _ensure-onetaskgraph
    @just _ensure-onebudgetspec
    @cargo fetch --locked --quiet

# The tracer the Linux-only e2e journeys (`agents.rs`, `channel.rs`, `listing.rs`,
# `unwatched.rs`) run the binary under, and refuse without. A system package,
# so it is installed only where the machine is this repository's to provision —
# a CI runner, which `CI` marks — and named with its install command elsewhere:
# a `sudo` prompt inside `just bootstrap` is a hang in a session hook. Nothing
# on other platforms, where those journeys are compiled out.
_ensure-strace:
    @[ "$(uname -s)" = Linux ] || exit 0; \
      command -v strace >/dev/null 2>&1 && exit 0; \
      if [ -n "${CI:-}" ]; then \
        { sudo -n apt-get update -qq >/dev/null && sudo -n apt-get install -y -qq --no-install-recommends strace >/dev/null; } \
          || { echo "strace could not be installed through apt-get, and the Linux-only e2e journeys refuse without it" >&2; exit 1; }; \
      else \
        just _strace-preflight; \
      fi

# The unprivileged user and mount namespace the Linux-only full-disk journeys
# (`tests/human_items_live.rs`, `tests/e2e/human_items.rs`) mount a size-capped
# tmpfs in, so that `ENOSPC` is the kernel's rather than an injected one. Ubuntu
# 24.04 — the CI runner's image — denies those namespaces to unconfined
# processes through AppArmor, so a runner, which `CI` marks, lifts that one
# restriction; elsewhere it is named with its command, for the same reason as
# `_ensure-strace`. Nothing on other platforms, where those journeys are
# compiled out.
_ensure-userns:
    @[ "$(uname -s)" = Linux ] || exit 0; \
      unshare -rm true 2>/dev/null && exit 0; \
      if [ -n "${CI:-}" ]; then \
        sudo -n sysctl -q -w kernel.apparmor_restrict_unprivileged_userns=0 >/dev/null && unshare -rm true \
          || { echo "an unprivileged user namespace could not be enabled, and the Linux-only full-disk journeys refuse without one" >&2; exit 1; }; \
      else \
        just _userns-preflight; \
      fi

# The locked Node packages the tiers run from: Nx itself, Biome, the pinned onemessagebus
# CLI the layout-document journey drives, and the onebudgetspec SDK and prebuilt checker
# the workload budgets and `host-view-budget` check through. npm writes a `.cmd` shim
# beside each `.bin` entry on Windows.
node-modules-required := "node_modules/.bin/nx node_modules/.bin/onemessagebus node_modules/.bin/onebudgetspec node_modules/@onebudgetspec/sdk/package.json node_modules/@biomejs/biome/bin/biome"

# Installed from `package-lock.json` when any is absent, so a fresh CI runner and a laptop
# reach them through the same recipe.
_ensure-node-modules:
    @for module in {{node-modules-required}}; do [ -e "$module" ] || [ -e "$module.cmd" ] || exec npm ci --silent --no-audit --no-fund; done

# Asked by `_preflight`: `scripts/nx.sh` heals a tree missing Nx itself, but only once a
# recipe has reached it, and never one missing what a tier alone reads.
_node-modules-preflight:
    @missing=""; for module in {{node-modules-required}}; do [ -e "$module" ] || [ -e "$module.cmd" ] || missing="$missing $module"; done; \
      [ -z "$missing" ] \
      || { echo "the locked Node modules are not installed (missing:$missing) — Nx, Biome and the budget checks run from them: run 'just bootstrap' (or 'npm ci'), then re-run" >&2; exit 1; }

# Asked ahead of the tiers that hold those journeys, so the missing tool is
# named up front rather than by a panic inside a journey.
_strace-preflight:
    @[ "$(uname -s)" = Linux ] || exit 0; \
      command -v strace >/dev/null 2>&1 \
      || { echo "strace not installed — the Linux-only e2e journeys in tests/e2e/agents.rs, channel.rs, listing.rs and unwatched.rs run the binary under it and refuse without it: sudo apt-get install -y strace (or your distribution's strace package), then re-run" >&2; exit 1; }

# Asked by `_ensure-userns` where it may not lift the restriction itself, and by `_preflight`.
_userns-preflight:
    @[ "$(uname -s)" = Linux ] || exit 0; \
      unshare -rm true 2>/dev/null \
      || { echo "unprivileged user namespaces are unavailable — the Linux-only full-disk journeys in tests/human_items_live.rs and tests/e2e/human_items.rs refuse without them: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0 (or your distribution's equivalent), then re-run" >&2; exit 1; }

# The released `onetaskgraph` the template journeys drive, at the release the lock
# links. Network, so it is installed by `bootstrap` and only asked for by the tiers.
_ensure-onetaskgraph:
    @[ -x "{{onetaskgraph-root}}/bin/onetaskgraph" ] || [ -x "{{onetaskgraph-root}}/bin/onetaskgraph.exe" ] \
      || cargo install onetaskgraph --locked --quiet --version {{onetaskgraph-version}} --root "{{onetaskgraph-root}}" \
      || { echo "onetaskgraph {{onetaskgraph-version}} could not be installed into {{onetaskgraph-root}}; the template journeys refuse without it" >&2; exit 1; }

# Asked ahead of the tiers that hold the template journeys, so the missing binary is
# named up front rather than by a panic inside a journey.
_onetaskgraph-preflight:
    @[ -x "{{onetaskgraph-root}}/bin/onetaskgraph" ] || [ -x "{{onetaskgraph-root}}/bin/onetaskgraph.exe" ] \
      || { echo "onetaskgraph {{onetaskgraph-version}} is not installed — the template journeys in tests/e2e/templates.rs drive it and refuse without it: run 'just bootstrap' (or 'just _ensure-onetaskgraph'), then re-run" >&2; exit 1; }

# The released `onebudgetspec` `just budgets` runs. Network, so it is installed by
# `bootstrap` and only asked for by that recipe.
# llmlint: ignore-block[changed_behavior_has_e2e] installing from crates.io needs the network,
# which the offline tier may not reach, and it is the shape `_ensure-onetaskgraph` above has; the
# release it installs is held to the checker library `tests/budgets.rs` links.
_ensure-onebudgetspec:
    @[ -x "{{onebudgetspec-root}}/bin/onebudgetspec" ] || [ -x "{{onebudgetspec-root}}/bin/onebudgetspec.exe" ] \
      || cargo install onebudgetspec --locked --quiet --version {{onebudgetspec-version}} --root "{{onebudgetspec-root}}" \
      || { echo "onebudgetspec {{onebudgetspec-version}} could not be installed into {{onebudgetspec-root}}; 'just budgets' refuses without it" >&2; exit 1; }
# llmlint: ignore-end[changed_behavior_has_e2e]

# Asked ahead of every recipe that runs it: `budgets`, `_pool-maintenance-budgets`, and
# `_preflight` for report-job's journeys and the gate's own timing check.
_onebudgetspec-preflight:
    @[ -x "{{onebudgetspec-root}}/bin/onebudgetspec" ] || [ -x "{{onebudgetspec-root}}/bin/onebudgetspec.exe" ] \
      || { echo "onebudgetspec {{onebudgetspec-version}} is not installed: run 'just bootstrap' (or 'just _ensure-onebudgetspec'), then re-run" >&2; exit 1; }

# The released `cargo-prune-superseded` `just pool-maintenance` runs, skipped when that
# release is already the one on `PATH`. Network, so only `bootstrap` installs it.
_ensure-prune-superseded:
    @[ "$(cargo-prune-superseded --version 2>/dev/null)" = "cargo-prune-superseded {{prune-superseded-version}}" ] \
      || cargo install --locked cargo-prune-superseded --version {{prune-superseded-version}} --quiet \
      || { echo "cargo-prune-superseded {{prune-superseded-version}} could not be installed; 'just pool-maintenance' refuses without it" >&2; exit 1; }

# These are test runners, not rules: their version cannot change the gate's
# verdict, so both here and CI take the latest rather than keeping two pins that
# drift apart.
# Install a cargo dev tool if it is missing. Quiet when already present.
_ensure-tool tool:
    @command -v {{tool}} >/dev/null 2>&1 || cargo install {{tool}} --locked --quiet

# Asked by `_preflight` for the two runners every test tier starts.
_tool-preflight tool:
    @case "$1" in "" | -* | *[!a-z0-9-]*) echo "_tool-preflight: '$1' is not a tool name; name one with lowercase letters, digits and '-'" >&2; exit 2 ;; esac; \
      command -v "$1" >/dev/null 2>&1 \
      || { echo "$1 is not installed — the test tiers run under it and refuse without it: run 'just bootstrap' (or 'just _ensure-tool $1'), then re-run" >&2; exit 1; }

# The onepipeline-llmlint-diff journeys run the judged lint's binary, and `gate` ends with it.
_llmlint-preflight:
    @command -v llmlint >/dev/null 2>&1 \
      || { echo "llmlint is not on PATH — the onepipeline-llmlint-diff journeys and the judged lint tier 'just gate' ends with run it and refuse without it: run 'just bootstrap' (or 'just setup-llmlint'), then re-run" >&2; exit 1; }

# report-job's journeys run under `uv run`, and `bootstrap` installs maturin and llmlint
# through it, so it is named with its installer rather than with `bootstrap`.
_uv-preflight:
    @command -v uv >/dev/null 2>&1 \
      || { echo "uv is not installed — report-job's journeys (.github/reporting/test_report_job.py) run under 'uv run' and refuse without it: install uv (https://docs.astral.sh/uv/getting-started/installation/), then re-run" >&2; exit 1; }

# Every tool a tier that `check`, `test`, `check-affected` or `gate` schedules refuses
# without, each asked through the same preflight its own tier asks. `gate` reaches it through
# `check`. `check-affected` asks for all of them: which projects are affected is Nx's answer,
# and this runs ahead of Nx. A `recipe=arg` entry is a recipe and its one argument.
preflight-probes := "_node-modules-preflight _tool-preflight=cargo-nextest _tool-preflight=cargo-llvm-cov _strace-preflight _userns-preflight _onetaskgraph-preflight _onebudgetspec-preflight _llmlint-preflight _uv-preflight"

# Asked before Nx schedules any build or test, so a missing tool is a refusal in seconds
# rather than hours in, and every missing one is named at once. Silent when nothing is
# missing. `just`'s own line about each failed probe is dropped: the probe's says more.
_preflight:
    @missing=0; for probe in {{preflight-probes}}; do \
        said="$(just ${probe/=/ } 2>&1)" && continue; \
        missing=$((missing + 1)); printf '%s\n' "$said" | grep -v '^error: recipe `' >&2 || true; \
      done; \
      [ "$missing" -eq 0 ] \
      || { echo "refusing before any build or test: $missing required tool(s) above are missing" >&2; exit 1; }

# The tiers run in fail-fast order as dependencies, each fanned across every
# project by Nx. The body then runs the per-project `check` aggregate — the same
# target `just check-affected` uses — which replays from the cache in a second
# and is what stops the full sweep and the affected sweep from covering
# different tiers.
# Deterministic quality gate, every project.
check: _preflight fmt-check lint test doc
    @bash scripts/nx.sh run-many -t check
    @echo "check: ok"

# What PR CI runs: the same gate, scoped to the projects this branch's diff can
# reach. Fails closed — with no derivable merge base it runs everything.
# Deterministic quality gate, affected projects only.
check-affected: _preflight
    @bash scripts/nx-affected.sh -t check
    @echo "check-affected: ok"

# What the macOS and Windows legs run: the same tiers as `check`, minus the two
# that are Linux-only. `test` enforces the coverage floor off instrumentation
# that is measured on Linux alone, so the suite runs through every project's
# `test-quick` instead, and `doc` is a link check no second platform can answer
# differently.
# Named here rather than spelled out as workflow steps, so the cross-platform
# legs cannot drift away from what the gate means.
# Deterministic quality gate for the cross-platform legs, without the coverage floor.
check-cross: fmt-check lint test-quick
    @echo "check-cross: ok"

# ci.yml's four jobs, each one recipe the job's step calls and a developer can
# run: `scripts/ci-job.sh` holds which Nx targets each runs and why it is one Nx
# invocation. All four are scoped to the projects this branch's diff can reach,
# failing closed as `check-affected` does; `--plan` prints the selection and runs
# nothing, which is how a Linux host reads what the Windows and macOS jobs select.
# llmlint: ignore-block[external_service_suite_stays_out_of_the_affected_tier] the plan that made the four jobs places
# the credentialled smoke in `test-linux`, beside the pinned-wheel channel journeys, and
# both stay their projects' own uncached targets that no `check` reaches. The `release-compat`
# and `smoke` jobs ran them on `changes.outputs.crate`, which is the same affected answer. The
# three test jobs' documented install reaches the remote default branch, as the required
# `install-documented` jobs did on every pull request.
# The platform-independent checks: formatting, lints, audit.
ci-lint *args:
    @bash scripts/ci-job.sh lint "$@"

# The Linux test job: `check`'s tiers under coverage, the MSRV floor, the live smoke, the pinned-wheel journeys, the install proofs and the x86_64 wheel.
ci-test-linux *args:
    @bash scripts/ci-job.sh test-linux "$@"

# The Windows test job: clippy, the uninstrumented suite, the npm launcher, the install proofs.
ci-test-windows *args:
    @bash scripts/ci-job.sh test-windows "$@"

# The macOS test job: clippy, the uninstrumented suite, the npm launcher, the install proofs.
ci-test-macos *args:
    @bash scripts/ci-job.sh test-macos "$@"
# llmlint: ignore-end[external_service_suite_stays_out_of_the_affected_tier]

# ci.yml's push-to-main `timed` job: every affected project's `timed` target, which times a
# release binary and checks its own budgets from what it recorded. No pull-request job runs it.
# The timing budgets, measured once per merge on main.
ci-timed *args:
    @bash scripts/ci-job.sh timed "$@"

# CI's Windows leg runs `check-cross` split across jobs (`ci.yml`'s `cross`), and
# this is what says the split drops and repeats nothing. Outside `check`, because
# it lists the uninstrumented build the cross legs run, which `check` never builds.
# Prove the Windows leg's shards run every `test-quick` test exactly once.
cross-shards:
    @node .github/cross-shards.mjs

# The complete pre-push bar: the deterministic gate plus the LLM-judge tier
# scoped to what this branch changed. `check` stays offline and credential-free;
# this is where the non-deterministic tier joins it.
# Its whole body runs inside scripts/gate-time.sh, which records the run's start and end to
# .gate-time.json and checks onepipeline-gate-time (budgets.yaml, `host-variable`) against it:
# over its 30 minutes warns and still passes, and a failed measurement or an invalid budgets
# file fails. No CI job runs it: a pull request's four jobs are the gate there.
# Full gate: `check` plus the diff-scoped llmlint tier.
gate base="origin/main":
    @bash scripts/gate-time.sh just _gate-body "{{base}}"

# What `just gate` times: `check`, then the judged lint over the diff.
_gate-body base="origin/main": check
    @just lint-llm-diff "{{base}}"
    @echo "gate: ok"

# On demand only, in no gate and under no budget: runs `recipe` with this run's own fresh Nx
# cache, so every task does its work, and writes where its time went to
# target/gate-profile/<UTC timestamp>/report.{md,json} — each phase, Nx task and cargo build with
# its wall, CPU and the host's load, the critical path, and cargo's compile time per unit.
# gate-profile/run.mjs says how; unprofiled, every switch it sets is unset and inert.
# Profile one run of a gate recipe (default `gate`): where its time went.
gate-profile recipe="gate":
    @node gate-profile/run.mjs "$1"

# onepipeline-gate-profile:lint, here so it runs under bash on every platform: Nx runs a
# target's command through cmd.exe on Windows. Biome, then each shell file's syntax.
_gate-profile-lint:
    @node node_modules/@biomejs/biome/bin/biome lint --error-on-warnings --config-path gate-profile/biome-standalone.jsonc gate-profile
    @for script in gate-profile/lib.sh gate-profile/nx-hook.sh gate-profile/shims/just gate-profile/shims/cargo; do bash -n "$script"; done

# Escape hatch for Nx itself, e.g. `just nx show projects` or `just nx graph`.
# Run an arbitrary Nx command against this workspace.
nx *ARGS:
    @bash scripts/nx.sh {{ARGS}}

# The crate's half denies warnings, so a build the gate would reject fails here
# first; the packaging half assembles the npm launcher exactly as a release
# does. Neither publishes anything.
# Build every project's artifact.
build:
    @bash scripts/nx.sh run-many -t build

# Verify formatting without modifying files.
fmt-check:
    @bash scripts/nx.sh run-many -t format-check

# Format the codebase in place.
format:
    @bash scripts/nx.sh run-many -t format

# Lint every project with its own linter; any warning is an error.
lint:
    @bash scripts/nx.sh run-many -t lint

# Every project's test suite; the crate's enforces its coverage floor.
test: _preflight
    @bash scripts/nx.sh run-many -t test

# Build the docs with warnings denied (kept in the gate so doc links don't rot).
doc:
    @bash scripts/nx.sh run-many -t doc

# Verify the crate's formatting without modifying files.
_crate-fmt-check:
    @cargo fmt --all -- --check || { echo "formatting drift above — run 'just format'" >&2; exit 1; }

# `--all-targets` so the tests compile too: a build that only proves the binary
# leaves the suite's own compile errors for the test tier to discover.
_crate-build:
    @RUSTFLAGS="-D warnings" cargo build --locked --all-targets --quiet

# Format the crate in place.
_crate-format:
    @cargo fmt --all

# Lint the crate with clippy; any warning is an error.
_crate-lint:
    @cargo clippy --all-targets --locked --quiet -- -D warnings

# How much a run reports as it goes is `.config/nextest.toml`'s to say. Do not put
# a `--status-level` back on these recipes: a flag beats the profile, and `fail` —
# what they used to pass — ranks below `slow`, so it mutes the `SLOW` line a hang
# produces along with the passes, while the profile still appears to ask for it.
# `NEXTEST_PROFILE` is no protection. `smoke-real` states its own because
# `--no-capture` and `all` are what that journey *is*; `all` mutes nothing.

# The offline tier, in the four parts its four projects run: the crate's unit
# tests and remaining integration binaries (`onepipeline`), the `e2e` binary
# (`onepipeline-e2e`), the `contract` binary (`onepipeline-contract`), and the
# `note` binary (`onepipeline-note-journeys`). `smoke` and `release_channel` are
# in none: they reach GitHub and PyPI, and each is run by its own project's
# uncached target (`just smoke-real`, `just release-compat`) alone, excluded by
# name rather than by `#[ignore]` so neither journey is ever a skipped test.
# `stop_verdict` is offline but in none of the four either: it counts what the debug
# binary `_crate-build` built does, and times the release binary on main, so its project
# (`onepipeline-stop-verdict`) runs it through `_stop-verdict-counts` and
# `_stop-verdict-timed`, and `human_items_workload` is the same kind of budget tier, run by `human-items-e2e`'s
# `test` through `_human-items-counts` and its `timed` through `_human-items-timed`, and `status_read_workload` the same under
# `onepipeline-status-read` through `just status-read-budget`. `host_history` is offline too, and its
# project (`onepipeline-host-history`) runs it through `_host-history-journeys`, as
# `host_actions` is, by `host-actions-e2e`'s `test` through `_host-actions-journeys` and its
# `timed` through `_host-actions-timed`. Nor
# are `pool_workload`, `scratch_workload` and `journal_workload`: each measures a
# whole host-shaped workload, so its project (`onepipeline-pool-workload`,
# `onepipeline-scratch-workload`, `onepipeline-journal-workload`) runs it only
# through `just workload`.
#
# `rest-tier` is spelled as the complement of every other binary, so a test
# binary added later lands in the crate's tier rather than in none.
#
# `note-tier` and `contract-tier` drop `harness::`. The note and contract binaries
# share `tests/e2e/harness.rs` through `#[path]`, exactly as the smoke binary
# does, so the harness's own self-tests compile into each of them too — and they
# belong to the binary that owns the file, which `e2e-tier` runs. Selecting them
# here would run one set of tests twice and print every name twice.
#
# `adoption` stays inside `e2e-tier` although it is that binary's most expensive
# module: a tier of its own would compile the same binary from the same inputs,
# so no change could ever select one without the other, and running the two as
# separate nextest processes would put eight process trees on the machine where
# `.config/nextest.toml`'s one group allows four.
# The budgets `_stop-verdict-budgets` checks: every one whose command reads the timed
# stop-verdict record (`scripts/stop-guard-unpublished-budget.test.mjs` holds the two equal).
stop-verdict-budgets := "--id stop-guard-unpublished-latency --id stop-guard-unpublished-latency-cold --id stop-guard-unpublished-latency-host --id unpublished-host-latency --id unpublished-acknowledge-latency"
rest-tier := "not (binary(package_bundle) and test(=the_packaged_crate_carries_the_committed_events_bundle)) and not binary(pooled_slot) and not binary(narrow_write) and not binary(plan_output_reads) and not binary(codex_server) and not binary(smoke) and not binary(release_channel) and not binary(note) and not binary(e2e) and not binary(contract) and not binary(stop_verdict) and not binary(pool_workload) and not binary(scratch_workload) and not binary(journal_workload) and not binary(human_items_workload) and not binary(status_read_workload) and not binary(host_history) and not binary(host_actions)"
codex-server-tier := "binary(codex_server)"
e2e-tier := "binary(e2e) and not test(=surface::version_reports_the_crate_version)"
contract-tier := "binary(contract) and not test(=the_contract_names_the_retention_path_and_the_release_it_ships_in) and not test(/^harness::/)"
pooled-slot-tier := "binary(pooled_slot) and not test(/^harness::/)"
plan-output-reads-tier := "binary(plan_output_reads) and not test(/^harness::/)"
narrow-write-tier := "binary(narrow_write) and not test(/^harness::/)"
note-tier := "binary(note) and not test(/^harness::/)"
version-contract-tier := "binary(contract) and test(=the_contract_names_the_retention_path_and_the_release_it_ships_in)"
version-e2e-tier := "binary(e2e) and test(=surface::version_reports_the_crate_version)"
version-package-tier := "binary(package_bundle) and test(=the_packaged_crate_carries_the_committed_events_bundle)"

# Their union, and the whole offline tier, spelled once from these parts so it
# cannot drift from them: what a check that the tiers partition the suite lists
# against (`cargo nextest list -E "$(just --evaluate offline-tiers)"`).
offline-tiers := "(" + plan-output-reads-tier + ") or (" + pooled-slot-tier + ") or (" + narrow-write-tier + ") or (" + rest-tier + ") or (" + e2e-tier + ") or (" + contract-tier + ") or (" + note-tier + ") or (" + version-contract-tier + ") or (" + version-e2e-tier + ") or (" + version-package-tier + ")"

# 95% line coverage, measured as 95.74% under LCOV, is the gate; lower it only with a
# documented reason in AGENTS.md. It is measured over the **whole** offline tier: each
# tier below writes its own LCOV report and `_crate-coverage` holds their merge to the
# floor, because each tier is its own Nx project and splitting the run must not split
# the floor.

# cargo-llvm-cov's instrumented tree; `tests/coverage.rs` holds this path against
# `LLVM_PROFILE_FILE`, so a drift fails there rather than cleaning the wrong tree.
llvm-cov-target-dir := justfile_directory() / "target" / "llvm-cov-target"
export ONEPIPELINE_COVERAGE_ROOT := justfile_directory()

# Remove the tree before any test tier: a stale binary retains a coverage map
# and would count as uncovered in the later report.
#
# Resolve existing arguments before removal so symlinks cannot reach outside
# this clone's build directory. A missing tree is normal on the first run, even
# with no build directory yet, so it is bounded through its nearest existing
# ancestor; existing paths that cannot be entered fail instead of silently passing.
# llmlint: ignore-block[cli_output_contract] Both invalid-path refusals are
# one error class to the caller, so both exit 1 like adjacent _crate-coverage;
# distinct stderr names the invalid input that needs correcting.
_crate-coverage-clean dir=llvm-cov-target-dir:
    @if [ -z "$1" ]; then echo "refusing to clean an empty target path" >&2; exit 1; fi; \
      root="$(cd -P -- "$ONEPIPELINE_COVERAGE_ROOT" && pwd -P)"; \
      if [ "$(pwd -P)" != "$root" ]; then echo "refusing to clean from outside this clone's root ($root)" >&2; exit 1; fi; \
      built="$root/target"; \
      if [ ! -e "$1" ] && [ ! -L "$1" ]; then \
        base="$1"; rest=""; \
        while [ ! -e "$base" ] && [ ! -L "$base" ]; do \
          part="$(basename -- "$base")"; \
          if [ "$part" = ".." ]; then echo "refusing to clean '$1': it climbs out of a directory that does not exist" >&2; exit 1; fi; \
          rest="/$part$rest"; base="$(dirname -- "$base")"; \
        done; \
        reached_base="$(cd -P -- "$base" && pwd -P)" || { echo "refusing to clean '$1': its nearest existing ancestor cannot be entered" >&2; exit 1; }; \
        case "$reached_base$rest" in "$built"/?*) exit 0;; \
          *) echo "refusing to clean '$1': it is outside this clone's build directory ($built)" >&2; exit 1;; \
        esac; \
      fi; \
      reached="$(cd -P -- "$1" && pwd -P)" || { echo "refusing to remove '$1': it is there but is not a directory this step can enter, so where it leads cannot be held against this clone's build directory — nothing was removed" >&2; exit 1; }; \
      case "$reached" in "$built"/?*) ;; \
        *) echo "refusing to remove '$reached': the instrumented tree has to sit under this clone's build directory ($built), which is where .cargo/config.toml pins every build in it — nothing was removed" >&2; exit 1;; \
      esac; \
      rm -rf -- "$reached" || { echo "could not remove instrumented tree '$reached'" >&2; exit 1; }
# llmlint: ignore-end[cli_output_contract]

# One tier of the offline suite, instrumented, as one coverage unit: its Nx `test`
# target's whole result is its `target/coverage-units/<project>.lcov`, so a tier whose
# inputs did not change replays that report and runs nothing. `scripts/coverage-unit.sh`
# owns the unit's contract, including `-failure-mode=all` over its profiles: the
# cancellation journeys kill instrumented children, which leaves truncated `.profraw`
# files, and one of those must not cost the tier its export. The test doubles under
# `crates/testfakes` are left out as `cargo llvm-cov report` leaves out a workspace member
# the run did not select; counting them would hold the floor to code no tier measures.
_tier-test unit filter:
    @bash scripts/ensure-test-archive.sh coverage
    @RUSTFLAGS="-D warnings" COVERAGE_UNIT_IGNORE_REGEX="${COVERAGE_UNIT_IGNORE_REGEX:-/crates/testfakes/}" bash scripts/coverage-unit.sh "$1" -- nextest --locked -E "$2" --final-status-level fail

# Explicit archive verb for warm builds and diagnostics. Executing test tiers
# build it lazily through ensure-test-archive.sh, so cache hits build nothing.
# Both paths use the same flags and archive the exact build the tiers test.
_crate-test-archive:
    @[ -z "${ONEPIPELINE_TEST_ARCHIVE:-}" ] || RUSTFLAGS="-D warnings" cargo llvm-cov --no-report nextest-archive --locked --archive-file "$ONEPIPELINE_TEST_ARCHIVE"

# The crate's own tier: its unit tests and the integration binaries no other
# project owns.
_crate-test-rest: (_tier-test "onepipeline-rest" rest-tier)

# The one floor, over every tier's report, replayed or run: `scripts/coverage-tiers.mjs`
# names the units from the project graph and refuses one this target would not count.
# 95.74 is 95 re-based onto the LCOV measure `coverage-merge.mjs` reads, rounded up: over
# the same profiles of every tier, it read 0.7397 points above `cargo llvm-cov report` on
# the commit measured when this floor was set.
_crate-coverage:
    @units="$(node scripts/coverage-tiers.mjs)" && node scripts/coverage-merge.mjs --fail-under-lines 95.74 --dir target/coverage-units --unit $units

# The test-tier projects' own targets (`onepipeline-e2e`, `onepipeline-contract`,
# `onepipeline-note-journeys`, `onepipeline-real-smoke`, `onepipeline-release-compat`),
# each scoped to the one test binary it owns. They are not the crate's targets
# narrowed for show: a project that declared the uniform set and ran nothing of
# its own would drop out of every repo-wide verb while appearing to be covered by
# it.
#
# `rustfmt` and `clippy` reach `tests/e2e/harness.rs` through the `#[path]`
# include in the note, smoke and release_channel binaries, which is right — it
# is part of what each compiles — and both are idempotent with the crate's own
# workspace-wide pass.
_tier-build bin:
    @RUSTFLAGS="-D warnings" cargo build --locked --test "$1" --quiet

_tier-format path:
    @rustfmt "$1"

_tier-fmt-check path:
    @rustfmt --check "$1" \
      || { echo "formatting drift above — run 'just format'" >&2; exit 1; }

_tier-lint bin:
    @cargo clippy --locked --quiet --test "$1" -- -D warnings

# Each tier's instrumented run, counted by `_crate-coverage` in the one floor.
# The e2e journeys are the ones that run the binary under `strace` and drive the
# released `onetaskgraph`, so that tier asks for both up front.
_e2e-test: _strace-preflight _onetaskgraph-preflight (_tier-test "onepipeline-e2e" e2e-tier)

_contract-test: (_tier-test "onepipeline-contract" contract-tier)

_pooled_slot-test: (_tier-test "onepipeline-pooled-slot" pooled-slot-tier)

_narrow_write-test: (_tier-test "onepipeline-narrow-write" narrow-write-tier)

# The note tier builds the instrumented doubles before nextest starts. Its first
# journeys run concurrently, so a cold compile inside them shares one 360s limit;
# a lockfile change missing main's warm cache timed out all four in CI run 48977272196.
_note-test: (_e2e-doubles-build "instrumented") (_tier-test "onepipeline-note-journeys" note-tier)

# Coverage instrumentation is measured on Linux only, so the cross-platform CI
# legs run the same suite through every project's `test-quick` target instead of
# `test`, one project at a time (each declares `parallelism: false`), which is the
# one nextest process at a time the suite ran as before it was split.
# The offline suite without coverage instrumentation.
test-quick:
    @ONEPIPELINE_NX_SHOW_OUTPUT=1 bash scripts/nx.sh run-many -t test-quick --outputStyle=stream-without-prefixes

# Streamed rather than summarised, and without Nx's per-line project prefix: the
# cross legs report a line per test as it finishes so that a leg cut short names
# where it stopped, and `rerun-failed` reads nextest's status lines off the
# start of each line.
# llmlint: ignore-block[diagnostics_error_or_absent] the runs here and the archive
# below have to build the same thing, so that each run finds the archived build
# fresh and the archive is the build the step tested; neither sets RUSTFLAGS, as
# the single `test-quick` recipe they were split out of did not. Warnings are
# denied by `just lint`, which `check-cross` runs before `test-quick`.
#
# `ONEPIPELINE_TEST_PARTITION` (`count:K/N`, which `scripts/test-partition.sh`
# checks) runs the K-th of N shards of every tier, so N jobs share one leg and
# each test runs in exactly one of them; unset, every test runs.
# A nonempty whole tier can have an empty shard. Check the unpartitioned listing
# before allowing that share to be empty; an empty filter still fails.
_tier-test-quick filter:
    @bash scripts/ensure-test-archive.sh quick
    @partition=$(bash scripts/test-partition.sh) && \
      no_tests=fail && \
      if [ -n "$partition" ]; then \
        selected=$(cargo nextest list --locked -E "$1" --message-format oneline) || exit $?; \
        if [ -n "$selected" ]; then no_tests=pass; fi; \
      fi && \
      bash scripts/nextest-run.sh cargo nextest run --locked --no-tests "$no_tests" ${partition:+--partition "$partition"} -E "$1"

_crate-test-quick: (_tier-test-quick rest-tier)

_e2e-test-quick: _strace-preflight _onetaskgraph-preflight (_tier-test-quick e2e-tier)

_contract-test-quick: (_tier-test-quick contract-tier)

_pooled_slot-test-quick: (_tier-test-quick pooled-slot-tier)

_narrow_write-test-quick: (_tier-test-quick narrow-write-tier)

_note-test-quick: (_tier-test-quick note-tier)

# The doubles the e2e harness compiles when a test first needs them
# (tests/e2e/harness.rs `build`), with its cargo arguments into the target
# directory the suite runs from: `instrumented` under cargo-llvm-cov's environment and
# `RUSTFLAGS="-D warnings"` into its tree, as `test-linux`'s coverage tiers run; `plain` into `target` with
# no RUSTFLAGS, as the cross-platform `test-quick` tiers and `test-linux`'s smoke
# do; or `plain-deny-warnings` into `target` under `RUSTFLAGS="-D warnings"`, as
# `test-linux`'s release-compat journeys do. RUSTFLAGS is part of what cargo
# fingerprints, so the two plain builds are separate units. `scripts/warm-rust-cache.sh`
# builds them so main's saved cache carries them, and a pull request's test-time build is
# a freshness check rather than a compile inside whichever journey asks first.
_e2e-doubles-build mode:
    @case "$1" in \
      instrumented) eval "$(cargo llvm-cov show-env --export-prefix)"; export RUSTFLAGS="-D warnings"; target="{{llvm-cov-target-dir}}" ;; \
      plain) unset RUSTFLAGS; target="{{justfile_directory()}}/target" ;; \
      plain-deny-warnings) export RUSTFLAGS="-D warnings"; target="{{justfile_directory()}}/target" ;; \
      *) echo "_e2e-doubles-build: name the build: instrumented, plain or plain-deny-warnings, not '$1'" >&2; exit 2 ;; \
    esac; \
    for selection in \
      "--package onepipeline-testfakes" \
      "--package oneagentgraph --bin oneagentgraph --locked" \
      "--package oneharness --bin oneharness --locked" \
      "--package onevcs --bin onevcs --locked"; do \
      cargo build --offline $selection --target-dir "$target"; \
    done

# Explicit uninstrumented archive verb, also used by the warm build. A test
# tier miss lazily builds the job's archive; a cache replay never invokes it.
_crate-test-quick-archive:
    @[ -z "${ONEPIPELINE_TEST_ARCHIVE:-}" ] || cargo nextest archive --locked --archive-file "$ONEPIPELINE_TEST_ARCHIVE"
# llmlint: ignore-end[diagnostics_error_or_absent]

# `ONEPIPELINE_TEST_ARCHIVE` (CI sets it; nothing local does) makes the
# Executing tiers archive their build once with nextest's own archive command,
# before running tests. A tier replay does not need a diagnostic test archive.
# Each run then finds that build fresh, so the archive is the build the step
# tested, and it holds every tier's binaries, so a test any tier failed can be
# re-run from it. `rerun-failed` re-runs from that archive and nothing else:
# nextest refuses cargo's build options beside `--archive-file`, so a re-run
# cannot compile.

# How many times `rerun-failed` re-runs each test a failed CI test step failed.
# Three tells "fails every time" from "fails some of the time" and stays bounded.
# A test that hangs every time is ended at `.config/nextest.toml`'s 360-second
# `terminate-after`, and each re-run first extracts the archive, allowed two
# minutes. Three of those are 24 minutes, inside the 25 `ci.yml` gives the step.
rerun-times := "3"

# What CI runs once a test step has failed: why any tests went unrun, then how
# often each failed test fails again on the build that step archived. Reports
# only; it never turns a failed run green. `scripts/known-flakes.txt` annotates
# and excuses nothing.
# Re-run a failed step's failed tests from the build it archived, given its LOG and ARCHIVE.
rerun-failed log archive:
    @bash scripts/rerun-failed.sh --log "$1" --archive "$2" --times {{rerun-times}} --known-flakes scripts/known-flakes.txt -- cargo nextest run

# The same for the gate's instrumented suite, whose archive `_crate-test-archive`
# makes with cargo-llvm-cov so the re-runs run under its coverage environment.
# cargo-llvm-cov extracts an archive into its own target directory every time,
# so each re-run after the first overwrites the one before.
# llmlint: ignore-block[changed_behavior_has_e2e] the script behind this recipe is
# driven end to end by tests/nextest_runs.rs; what only this recipe adds is the
# instrumented runner. A test of that needs cargo-llvm-cov, which the cross legs
# that run every test do not install, so it could only pass there by skipping.
# The gate job runs this recipe for real whenever one of its tests fails.
# Re-run a failed gate step's failed tests from its instrumented archive, given its LOG and ARCHIVE.
rerun-failed-coverage log archive:
    @RUSTFLAGS="-D warnings" bash scripts/rerun-failed.sh --log "$1" --archive "$2" --times {{rerun-times}} --known-flakes scripts/known-flakes.txt -- cargo llvm-cov --no-report nextest --extract-overwrite
# llmlint: ignore-end[changed_behavior_has_e2e]

# The one journey that is not offline: the real `onevcs`, real git against a real
# remote, and the real GitHub API opening and merging a pull request on a scratch
# repository. Deliberately outside `check` and `gate` — those stay offline and
# credential-free — and this is the same entry point CI's `smoke` job calls, so
# there is one definition of the journey rather than two.
#
# It needs `gh` and a credential (`gh auth login`, or GH_TOKEN). With neither it
# fails and names what is missing; it never skips and never falls back to a fake.
# It also needs ONEPIPELINE_SMOKE_REPO, the scratch repository it publishes to as
# owner/name (CI maps the secret of that name); unset, it fails naming the key.
# `--no-capture`, because its whole value is the evidence it prints,
# and streamed through Nx for the same reason. It runs the `onepipeline-real-smoke`
# project's uncached `smoke` target, which no `check` reaches.
# Real everything: onevcs, git, and the GitHub API, over one whole lifecycle.
smoke-real:
    @ONEPIPELINE_NX_SHOW_OUTPUT=1 bash scripts/nx.sh run onepipeline-real-smoke:smoke --outputStyle=stream-without-prefixes

# The `smoke` target's body. Arguments are passed through to nextest, so the
# target's wiring can be shown without the credential: `just nx run
# onepipeline-real-smoke:smoke --no-run` builds the binary and runs nothing.
_smoke-run *args:
    @cargo nextest run --locked -E 'binary(smoke)' --no-capture --status-level all "$@"

# The npm launcher's process-tree journeys alone: what the installed command
# runs as, on the host this runs on, and the spawn rule they start npm and the
# installed command by, which only Windows takes through cmd.exe. Two files of
# the `onepipeline-packaging` project's `test`, which `check` runs on Linux;
# `.github/workflows/launcher.yml` (Windows)
# and `ci.yml`'s `test-windows` and `test-macos` (`onepipeline-npm:test-launcher`) call this, where `check` never runs and the launcher
# takes paths Linux cannot reach. The engine it builds denies warnings, as every
# build the gate makes does.
npm-launcher:
    @RUSTFLAGS="-D warnings" node --test npm/test/packaging/launcher-process.test.mjs npm/test/packaging/spawn-support.test.mjs

# Outside `check` and `gate` because uv fetches the wheel from a package
# registry; CI's `release-compat` job calls this, and without uv it fails naming
# it. It runs the `onepipeline-release-compat` project's uncached target, which
# no `check` reaches.
# The 0.28.2 channel journeys: this build's channel against the pinned wheel's.
release-compat:
    @bash scripts/nx.sh run onepipeline-release-compat:release-compat

# The `release-compat` target's body. `harness::` is the shared harness's own
# self-tests, which the e2e tier already runs. Arguments are passed through to
# nextest, as `_smoke-run`'s are.
_release-compat-run *args:
    @RUSTFLAGS="-D warnings" cargo nextest run --locked -E 'binary(release_channel) and not test(/^harness::/)' "$@"

# The `onepipeline-stop-verdict` project's `test` target, which a pull request runs: every
# verdict, and the exact git executions, processes and workload-file reads of each counted call
# (`tests/stop_verdict/counts.rs`), under `strace`, timing nothing. Its debug test binary is
# the tree `_crate-build` builds under the same flags, which that target's edge builds first,
# so this compiles nothing of its own.
# `--test stop_verdict` is what keeps the run to its own binary: an expression
# filters what runs, not what builds, so `-E` alone has nextest build every
# integration binary in the workspace first.
_stop-verdict-counts: _strace-preflight
    @RUSTFLAGS="-D warnings" cargo nextest run --locked --test stop_verdict -E 'binary(stop_verdict) and not test(=timed_stop_verdict)' --no-tests=fail
    @node --test scripts/stop-guard-unpublished-budget.test.mjs

# The `onepipeline-stop-verdict` project's `timed` target, which ci.yml's push-to-main `timed`
# job runs: the journey, then its timing budgets checked from the record it wrote.
_stop-verdict-timed: stop-verdict-journeys _stop-verdict-budgets

# Builds the release binary, then times it over both workloads once, under an invocation
# identity that marks earlier records stale before anything starts; `_stop-verdict-budgets`
# reads what it writes under `target/budget-records/`.
# Run the timed stop-verdict journey by hand, writing the record its budgets read.
stop-verdict-journeys:
    @node scripts/stop-guard-unpublished-invocation.mjs just _stop-verdict-run

_stop-verdict-run: _strace-preflight _stop-verdict-build
    @ONEPIPELINE_BUDGET_BINARY="$PWD/target/release/onepipeline" RUSTFLAGS="-D warnings" cargo nextest run --locked --test stop_verdict -E 'binary(stop_verdict) and test(=timed_stop_verdict)' --no-tests=fail

# The release binary the journey times. Its flags are `_crate-build`'s, so the
# debug tree that build leaves serves the journey's test binary.
_stop-verdict-build:
    @RUSTFLAGS="-D warnings" cargo build --release --locked --quiet --bin onepipeline

# The stop-verdict timing budgets, checked from the record `stop-verdict-journeys` wrote and saved
# for the `timed` job's artifact. Each reads that record and times nothing; each is labelled
# `not-measured-on-pr`, which `budgets` leaves out.
_stop-verdict-budgets: _onebudgetspec-preflight
    @"{{onebudgetspec-root}}/bin/onebudgetspec" check budgets.yaml {{stop-verdict-budgets}} --save-results target/budget-results/onepipeline-stop-verdict.json

# Outside `check` and `gate`: each runs a whole host-shaped workload journey to
# measure it, which no per-change selection should pay for. Every project's
# `workload` target is uncached and reached by no `check`, `test`, coverage or
# `budgets` target, and no workflow runs it: it is run by hand.
# Run every workload journey and check the budgets each one records.
workload:
    @bash scripts/nx.sh run-many -t workload

# The `onepipeline-pool-workload` project's `workload` target: the journey writes
# `target/budget-records/pool-maintenance.json`, which the project's own budgets
# file reads. `harness::` is the shared harness's own self-tests, which the e2e
# tier already runs.
_pool-workload-run:
    @just _ensure-node-modules
    @RUSTFLAGS="-D warnings" cargo nextest run --locked -E 'binary(pool_workload) and not test(/^harness::/)' --no-tests=fail
    @node_modules/.bin/onebudgetspec check tests/pool_workload/budgets.yaml

_scratch-workload-run:
    @RUSTFLAGS="-D warnings" cargo nextest run --locked --test scratch_workload --test-threads 1 -E 'not test(/^harness::/)' --no-tests=fail
    @cd tests/scratch_workload && ../../node_modules/.bin/onebudgetspec check budgets.yaml

# The `onepipeline-journal-workload` project's `workload` target: the release-built
# driver adopts a synthesized run at each journal size of 1, 20, 80, 160 and 800 MB,
# the journey writes `target/budget-records/journal-workload.json`, and the project's
# own budgets file reads it. One size at a time, each process the journey starts bounded
# at 24 GiB of address space (`ulimit -v` bounds each process, not their sum), so a
# driver that regrew its memory with its journal fails its allocation rather than
# pressing a shared host into swap.
# Through libtest rather than nextest, whose per-test bound (360 s, for the offline
# tiers) is far under one journey of five sizes; the journey bounds each of its own
# phases instead.
_journal-workload-run:
    @RUSTFLAGS="-D warnings" cargo build --release --locked --bin onepipeline --quiet
    @ulimit -v $((24 * 1024 * 1024)) && JOURNAL_WORKLOAD_BINARY="$PWD/target/release/onepipeline" RUSTFLAGS="-D warnings" cargo test --locked --test journal_workload -- --skip harness:: --test-threads 1 --nocapture
    @cd tests/journal_workload && ../../node_modules/.bin/onebudgetspec check budgets.yaml

# The `human-items-e2e` project's `test` target, which a pull request runs: the exact counts of
# each warm host-wide read over the 100-run fixture, reused from `target/human-items-fixture/` or
# the store `HUMAN_ITEMS_FIXTURE_STORE` names and generated only when its key moves, and the
# fixture's lifecycle and the index's recoveries over a small one (`tests/human_items`). It times
# nothing and builds no release binary: its debug tree is the one `_crate-build` builds under the
# same flags, which that target's edge builds first. Through libtest rather than nextest, whose
# per-test bound is under one generation of the full fixture.
# llmlint: ignore-block[external_service_suite_stays_out_of_the_affected_tier] the store
# HUMAN_ITEMS_FIXTURE_STORE names is a cache this suite can do without: an absent or unanswered
# fetch, or no token, generates the fixture here, every restored fixture is shape-checked before
# it is read, and no verdict depends on GitHub's answer, so a fork's run passes on the same one.
_human-items-counts: _strace-preflight
    @RUSTFLAGS="-D warnings" cargo test --locked --test human_items_workload -- --skip harness:: --skip timed_human_items_reads
# llmlint: ignore-end[external_service_suite_stays_out_of_the_affected_tier]

# The `human-items-e2e` project's `timed` target, which ci.yml's push-to-main `timed` job runs:
# the journey, then its budget checked from the record it wrote and saved for that job's artifact.
_human-items-timed: human-items-journey _human-items-budgets

# Run the timed human-items journey by hand, writing `target/budget-records/human-items.json`:
# ten warm reads of each form through the release binary, which `_stop-verdict-build` builds
# under the same flags, so a `timed` job running both journeys builds it once.
human-items-journey: _stop-verdict-build
    @HUMAN_ITEMS_BINARY="$PWD/target/release/onepipeline" RUSTFLAGS="-D warnings" cargo test --locked --test human_items_workload -- --exact timed_human_items_reads --test-threads 1 --nocapture

# `human-items-read-seconds`, checked from the record `human-items-journey` wrote. It times
# nothing, and is labelled `not-measured-on-pr`, which `budgets` leaves out.
_human-items-budgets:
    @cd tests/human_items && ../../node_modules/.bin/onebudgetspec check budgets.yaml --save-results ../../target/budget-results/human-items-e2e.json

# The `onepipeline-status-read` project's `test` target: the release-built binary's
# `status`, `results` and `transcript` over a generated long run, written to
# `target/budget-records/status-read.json` and then checked against
# `tests/status_read/budgets.yaml` from that saved recording — never a second timed run.
status-read-budget:
    @RUSTFLAGS="-D warnings" cargo build --release --locked --bin onepipeline --quiet
    @STATUS_READ_BINARY="$PWD/target/release/onepipeline" RUSTFLAGS="-D warnings" cargo test --locked --test status_read_workload -- --test-threads 1 --nocapture
    @cd tests/status_read && ../../node_modules/.bin/onebudgetspec check budgets.yaml --save-results ../../target/budget-results/status-read.json

# The cargo profile `host-history` builds its programs under. `dev` is the tree `_crate-build`
# builds, which the journeys use: they prove what a record says, and hold no command to a time.
host-history-profile := env("HOST_HISTORY_PROFILE", "release")

# It builds this checkout's `onepipeline`, which it profiles unless `--binary` names another, and
# what a synthetic host runs beside it: the harness double and the linked `onevcs`.
# Profile one host command or a driver over a synthetic host or a runs root you name: `just host-history --help`.
host-history *args:
    @[ -n "${HOST_HISTORY_BUILT:-}" ] || just _host-history-programs
    @target/{{ if host-history-profile == "dev" { "debug" } else { host-history-profile } }}/examples/host-history "$@"

# What `host-history` runs. `HOST_HISTORY_BUILT` says it is built already, as the journeys do:
# even a fresh `cargo build` waits for whichever other target holds cargo's lock on `target`.
_host-history-programs:
    @RUSTFLAGS="-D warnings" cargo build --locked --quiet --profile "{{host-history-profile}}" --bin onepipeline --example host-history
    @RUSTFLAGS="-D warnings" cargo build --locked --quiet --profile "{{host-history-profile}}" --package onepipeline-testfakes
    @RUSTFLAGS="-D warnings" cargo build --locked --quiet --profile "{{host-history-profile}}" --package onevcs --bin onevcs

# Say where this host's past time went, from its own transcripts and run journals: `just host-past --help`.
host-past *args:
    @python3 tests/host_history/past.py "$@"

_host-history-build:
    @RUSTFLAGS="-D warnings" cargo build --locked --quiet --example host-history --test host_history

_host-history-format:
    @rustfmt tests/host_history/main.rs tests/host_history/journeys.rs

_host-history-fmt-check:
    @rustfmt --check tests/host_history/main.rs tests/host_history/journeys.rs \
      || { echo "formatting drift above — run 'just format'" >&2; exit 1; }

_host-history-lint:
    @cargo clippy --locked --quiet --example host-history --test host_history -- -D warnings

# The `onepipeline-host-history` project's `test` target: what a record says, held to programs
# that do a stated amount of work, and a small synthetic host, held to the real commands.
# Every program they run is built here, ahead of them, so no journey compiles inside its own limit.
# The journeys, then what unrelated history adds to each command's reading, counted over two
# hosts and checked from that record: bytes, which the debug tree reads as the release does.
_host-history-journeys: _strace-preflight
    @HOST_HISTORY_PROFILE=dev just _host-history-programs
    @RUSTFLAGS="-D warnings" cargo nextest run --locked --test host_history --no-tests=fail
    @target/debug/examples/host-history budget growth target/budget-records/host-read-growth.json
    @cd tests/host_history && ../../node_modules/.bin/onebudgetspec check budgets.yaml --id onepipeline-unrelated-history-read-growth --save-results ../../target/budget-results/host-history.json

# The `onepipeline-host-history` project's `timed` target, which ci.yml's push-to-main `timed` job
# runs: the release build's commands over the full-size host, each timed ten times and once only.
_host-history-timed: _strace-preflight
    @HOST_HISTORY_PROFILE=release just _host-history-programs
    @target/release/examples/host-history budget seconds target/budget-records/host-reads.json
    @cd tests/host_history && ../../node_modules/.bin/onebudgetspec check budgets.yaml --id onepipeline-host-reads-seconds --save-results ../../target/budget-results/onepipeline-host-history.json

_host-actions-build:
    @RUSTFLAGS="-D warnings" cargo build --locked --quiet --test host_actions

_host-actions-format:
    @rustfmt tests/host_actions/main.rs

_host-actions-fmt-check:
    @rustfmt --check tests/host_actions/main.rs \
      || { echo "formatting drift above — run 'just format'" >&2; exit 1; }

_host-actions-lint:
    @cargo clippy --locked --quiet --test host_actions -- -D warnings

# The `host-actions-e2e` project's `test` target, which a pull request runs: what the commands
# that act for a person refuse, leave behind and wait for, and the GitHub questions each asks,
# checked from the record that journey wrote. Every program they run is built ahead of them.
_host-actions-journeys:
    @HOST_HISTORY_PROFILE=dev just _host-history-programs
    @RUSTFLAGS="-D warnings" cargo nextest run --locked --test host_actions -E 'binary(host_actions) and not test(=measured::timed_host_actions)' --no-tests=fail
    @cd tests/host_actions && ../../node_modules/.bin/onebudgetspec check budgets.yaml --exclude-label not-measured-on-pr --save-results ../../target/budget-results/host-actions-e2e.json

# The `host-actions-e2e` project's `timed` target, which ci.yml's push-to-main `timed` job runs:
# the journey, then its budget checked from the record it wrote and saved for that job's artifact.
_host-actions-timed: host-actions-journey _host-actions-budgets

# Time the commands that act for a person by hand, writing `target/budget-records/host-actions.json`:
# eighty invocations of the release build over a synthetic host of this one's size. Through libtest
# rather than nextest, whose per-test bound is under one generation and one run of the set.
host-actions-journey:
    @HOST_HISTORY_PROFILE=release just _host-history-programs
    @HOST_ACTIONS_PROGRAMS="$PWD/target/release" RUSTFLAGS="-D warnings" cargo test --locked --test host_actions -- --exact measured::timed_host_actions --test-threads 1 --nocapture

# `onepipeline-host-actions-seconds`, checked from the record `host-actions-journey` wrote. It
# times nothing, and is labelled `not-measured-on-pr`.
_host-actions-budgets:
    @cd tests/host_actions && ../../node_modules/.bin/onebudgetspec check budgets.yaml --label not-measured-on-pr --save-results ../../target/budget-results/host-actions-e2e.json

# Drives the compiled binary — never an in-process `main()`.
# The end-to-end binary journeys in isolation (also run by `test`/`check`),
# narrowed to the journeys a nextest filter names when one is given.
test-e2e filter="":
    @just _strace-preflight
    @just _onetaskgraph-preflight
    @cargo nextest run --locked -E '{{e2e-tier}}{{ if filter == "" { "" } else { " and (" + filter + ")" } }}'

# Each journey starts a real two-party conversation and holds one side's turn
# open, which is what makes them their own binary and their own Nx project.
# The note delivery journeys in isolation (also run by `test`/`check`).
test-note:
    @cargo nextest run --locked -E '{{note-tier}}'

# Build the crate's docs with warnings denied.
_crate-doc:
    @RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked --quiet

# Run the CLI, e.g. `just run validate examples/graph.yaml`.
run *ARGS:
    cargo run --locked --quiet -- {{ARGS}}

# Upgrade dependencies, then re-run the full gate.
upgrade:
    @cargo update --quiet
    @npm update --silent --no-audit --no-fund
    @just check

# Separate from `check`: `cargo deny` needs a network-fetched advisory DB. A
# repo-level target of the crate's project (`onepipeline:deps-check`), uncached,
# because what it reads is the advisory database as of now.
# Advisory + license audit and unused-dependency check.
deps-check:
    @bash scripts/nx.sh run onepipeline:deps-check

_crate-deps-check:
    @command -v cargo-deny >/dev/null || { echo "cargo-deny not installed: cargo install cargo-deny --locked" >&2; exit 1; }
    @command -v cargo-machete >/dev/null || { echo "cargo-machete not installed: cargo install cargo-machete --locked" >&2; exit 1; }
    @cargo deny --log-level error check
    @# machete prints the unused deps it finds on stdout, so keep it: hiding
    @# them would leave a failing gate with no actionable detail.
    @cargo machete

# llmlint: ignore-block[comments_earn_their_place] the line above a recipe is not a
# comment on it — `just` prints it as that recipe's description, and `just --list`
# is this repository's documented index of its command surface. Read as prose each
# one restates the name below it, which is what a one-line help string does;
# deleting them empties the index rather than tightening it.

# llmlint: ignore-block[changed_behavior_has_e2e] driven by running it: its measurement runs a
# whole e2e journey, which a test inside the suite would run a second time per gate, and
# `tests/budgets.rs` holds the file, the result and the command it checks.
# Offline: the Linear budget journey runs against a loopback endpoint. `check` reaches this recipe
# through the crate's `budgets` Nx target, after the tier that writes the stacked-spikes record. Its command
# builds the e2e binary through `test-e2e`, so warnings are denied here as every gate build denies them.
# A budget labelled `release-binary` is left to `host-view-budget`: it times an installed
# release build, which the gate does not make. One labelled `release-tail` is measured after a
# release by release.yml's `publish`, `host-variable` by `just gate` itself, and
# `not-measured-on-pr` by no pull-request job: the stop-verdict timing budgets among them are
# checked by `_stop-verdict-budgets` on main.
# `settlement-readability-latency`'s command (budgets.yaml): the journey that writes its journal-stamp
# delta. A budget command names `just` rather than the script, so a job without `just` reads the
# budget as unavailable from its argv instead of starting a journey it cannot finish.
settlement-latency-budget:
    @bash scripts/settlement-latency-budget.sh

# `onepipeline-pool-maintenance-seconds`' command (pool-maintenance/budgets.yaml), named for the same
# reason: the pass builds this clone twice.
pool-maintenance-budget:
    @bash pool-maintenance/measure.sh

# Measure every budget in budgets.yaml against its threshold.
budgets: _onebudgetspec-preflight
    @RUSTFLAGS="-D warnings" "{{onebudgetspec-root}}/bin/onebudgetspec" check budgets.yaml --exclude-label release-binary --exclude-label release-tail --exclude-label host-variable --exclude-label not-measured-on-pr --save-results target/budget-results/onepipeline.json
# llmlint: ignore-end[changed_behavior_has_e2e]

# CI's `install` job runs this on the binary its `cargo install --path .` has just built,
# which is the binary users run, so the budget adds measuring time and no build: the
# fixture, one cold read and the timed reads (`scripts/host-view-measure.mjs`), then the
# check, through the prebuilt checker `npm ci` installs with the SDK. Linux only, where the
# fixture's live dispatches prove their start tokens. One further, untimed read per
# scaling size runs under `strace`, so the record says which journals each size opened.
# `built_by` names the step that built the binary, which the record and report carry
# as its provenance.
# Measure `host-view-time` against an installed release binary, and check it.
host-view-budget binary built_by="":
    @just _ensure-strace
    @just _ensure-node-modules
    @ONEPIPELINE_HOST_VIEW_BUILT_BY="$2" node scripts/host-view-measure.mjs "$1"
    @node_modules/.bin/onebudgetspec check budgets.yaml --id host-view-time --exclude-label release-tail --exclude-label host-variable --save-results target/budget-results/host-view.json

# What onevcs runs in each idle warm-pool slot of this repository (`onevcs.toml`). `target`
# is every directory this clone's cargo builds write to: `.cargo/config.toml` sets it, and
# the pruner finds the nested ones (`target/llvm-cov-target`, `target/wheel-*`) inside it.
# Each unit's newest build, and every build modified within the window, is kept.
# Remove this clone's superseded cargo builds older than 2 days.
pool-maintenance:
    @command -v cargo-prune-superseded >/dev/null 2>&1 \
      || { echo "cargo-prune-superseded is not on PATH: run 'just bootstrap' (or 'just _ensure-prune-superseded'), then re-run" >&2; exit 1; }
    @cargo-prune-superseded --keep-within 2d target

# Outside `check` and `gate`: the one host budget, `pool-maintenance/budgets.yaml`'s, builds
# this clone twice to stage what it times. No workflow runs it: it is run by hand.
# Measure every project's host-labelled budgets against their thresholds.
budgets-host:
    @bash scripts/nx.sh run-many -t budgets-host

# The `pool-maintenance` project's `budgets-host` target.
_pool-maintenance-budgets: _onebudgetspec-preflight
    @"{{onebudgetspec-root}}/bin/onebudgetspec" check pool-maintenance/budgets.yaml --label host

# Both are outside `check` for the reason `deps-check` is: they read the
# crates.io index, and the deterministic gate stays offline. The split half of
# this check needs no index and `tests/linked_engines.rs` reaches it there, so
# `check` covers that rule without the network.
# Fail when Cargo.lock resolves a sibling engine older than Cargo.toml admits, or twice; say which newer release a pin holds back.
engines-current:
    @bash scripts/linked-engines.sh --format check

# Compose the release note recording the engine versions this build links.
linked-engines:
    @bash scripts/linked-engines.sh --format notes

# Offline, so release.yml's `publish` job can refuse a release on it before uploading anything.
# Fail when Cargo.lock resolves a sibling engine at more than one version.
engines-split:
    @bash scripts/linked-engines.sh --format split

# Outside `check` and `gate` because it pulls the manylinux image and a toolchain
# over the network and needs Docker. release.yml's `build-linux` and
# `build-linux-arm64` jobs (through `release-linux` and `release-linux-arm64`)
# and ci.yml's `wheel` job all build with this script, so there is one Linux
# wheel build.
# Build the Linux wheel for TARGET inside the release's manylinux image, into OUT.
wheel-linux target out="dist":
    @bash scripts/build-linux-wheel.sh --target {{quote(target)}} --out {{quote(out)}}
# llmlint: ignore-end[comments_earn_their_place]

# One recipe per release.yml build job, run there one phase per step: `build`
# builds each target once, packages archive, wheel and npm package from that one
# binary and test-installs them; `publish` uploads them; `verify` installs them
# back from the registries and runs them. `plan` lists every file, package and
# wheel tag without building; `dry-run` builds and test-installs, then lists what
# it would publish and publishes nothing. Outside
# `check` and `gate`: building needs Docker (Linux) or that platform's own
# toolchain, and publishing needs the release's credentials.
# Release the Linux (x86-64) artifacts, one PHASE at a time (plan, build, publish, verify, dry-run).
release-linux phase="dry-run": (_release "linux" phase)

# Release the Linux (arm64) artifacts, one PHASE at a time, on an arm64 Linux host.
release-linux-arm64 phase="dry-run": (_release "linux-arm64" phase)

# Release the macOS (Apple silicon) artifacts, one PHASE at a time.
release-macos phase="dry-run": (_release "macos" phase)

# Release the Windows artifacts, one PHASE at a time.
release-windows phase="dry-run": (_release "windows" phase)

# release.yml's `publish` job: refuse a split engine graph, confirm every
# platform is out, then publish and install the crate and the npm launcher.
# Publish the platform-independent artifacts (PHASE: plan, publish or dry-run).
release-publish phase="dry-run":
    @case "$1" in \
      plan) just _release-python plan common ;; \
      publish) just _release-python publish-common ;; \
      dry-run) just _release-python publish-common --dry-run ;; \
      *) echo "unknown phase '$1': choose plan, publish or dry-run" >&2; exit 2 ;; \
    esac

# Compose release-outcome.json from what every release job did and attach it to the Release.
release-outcome:
    @just _release-python outcome

# Outside `check` and `gate`: the Linux journey builds in the manylinux image
# (Docker, and a toolchain over the network) and compiles the release binary,
# and the release-plz journey needs the `release-plz` binary. Each refuses,
# naming what is missing, rather than skipping.
# The release journeys: the Linux recipe and publish against local registries, and release-plz.yml's job over a scratch repository.
release-journeys:
    @ONEPIPELINE_NX_SHOW_OUTPUT=1 bash scripts/nx.sh run onepipeline-release-journeys:release-journeys --outputStyle=stream-without-prefixes

_release platform phase:
    @case "$2" in \
      plan | build | publish | verify | dry-run) just _release-python "$2" "$1" ;; \
      *) echo "unknown phase '$2': choose plan, build, publish, verify or dry-run" >&2; exit 2 ;; \
    esac

# Windows runners carry `python`, not `python3`.
_release-python *args:
    @case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) py=python ;; *) py=python3 ;; esac; \
      "$py" release/release.py "$@"

# Reads the floor from Cargo.toml's `rust-version`; that toolchain must be
# installed (`rustup toolchain install <version>`). Warnings are errors here too.
# A repo-level target of the crate's project (`onepipeline:msrv`), uncached,
# because its answer is the installed toolchain's as much as the tree's.
# Build under the declared MSRV.
msrv:
    @bash scripts/nx.sh run onepipeline:msrv

_crate-msrv:
    @RUSTFLAGS="-D warnings" cargo +{{msrv-version}} check --locked --all-targets --quiet \
      || { echo "the {{msrv-version}} floor no longer builds — install that toolchain, or raise rust-version in Cargo.toml (and clippy.toml)" >&2; exit 1; }

# Ensures `just`, verifies the rest, then runs setup-llmlint. Runs automatically
# via the Claude Code SessionStart hook; this is the manual entry point.
# Provision the dev toolchain for a session. Idempotent, no-ops in CI.
session-setup:
    ./scripts/session-setup.sh

# Install/refresh the llmlint toolchain (oneharness + llmlint). Idempotent.
setup-llmlint:
    @if [ "${GITHUB_ACTIONS:-}" = true ]; then just setup-llmlint-ci; else ./scripts/setup-llmlint.sh; fi

# CI installs the exact lint and harness versions declared in its tracked tool pins.
setup-llmlint-ci:
    bash .github/setup-llmlint.sh

# Out of the gate for the reason `deps-check` is: these need third-party tools
# `just check` deliberately does not install.

# Install the pinned capture renderer (`freeze`) on demand. Needs Go.
screenshots-tools:
    @command -v go >/dev/null || { echo "go not found: needed to install freeze; see https://go.dev/dl" >&2; exit 1; }
    go install github.com/charmbracelet/freeze@v{{freeze-version}}
    @echo "installed freeze to $(go env GOPATH)/bin (ensure it is on PATH)"

# Capture the screenshots: build the binaries, drive the real CLI against the
# offline fixtures, render each scene to shots/current/<arch>/ and
# screenshots/images/. Needs `freeze` on PATH (`just screenshots-tools`).
screenshots:
    @bash scripts/nx.sh run onepipeline-visual-docs:screenshots

# Regenerate the animated README hero (screenshots/images/demo.gif): the same
# real binary against the same offline fixtures, rendered frame by frame with
# the same vendored font. Informational and deliberately NOT hash-gated — a GIF
# is not byte-reproducible across Pillow versions — so it is regenerated on
# demand and committed. Needs Python 3 + Pillow (`pip install Pillow`).
screenshots-gif:
    @command -v python3 >/dev/null || { echo "python3 not found: needed to render the demo GIF" >&2; exit 1; }
    @python3 -c "import PIL" 2>/dev/null || { echo "Pillow not installed: pip install Pillow" >&2; exit 1; }
    RUSTFLAGS="-D warnings" cargo build --release --locked --bin onepipeline
    RUSTFLAGS="-D warnings" cargo build --release --locked --package onevcs --bin onevcs
    RUSTFLAGS="-D warnings" cargo build --release --locked --package onepipeline-testfakes
    python3 screenshots/demo-gif.py

# Refresh the committed digest baseline from a fresh capture, after an INTENDED
# output change. Rewrites this host's lane only (screenshots/host-arch.sh names it,
# which manual classification also uses); commit shots/baseline/ and
# screenshots/images/ together.
screenshots-bless:
    @bash scripts/nx.sh run onepipeline-visual-docs:screenshots-bless

# The `onepipeline-visual-docs` project's own target bodies. The capture is its
# own project rather than a target of the CLI application: it is slow, it needs
# two third-party tools the gate does not install, and hanging it off the
# application would put it behind that project's whole dependency surface.
# Through Nx so its inputs are declared in the build graph — `visualDocsSource`
# in nx.base.json enumerates every path that can change a rendered shot — rather than
# being a command nothing knows the inputs of.
_visual-docs-capture:
    @bash screenshots/capture.sh

_visual-docs-bless:
    @bash screenshots/bless.sh
    @echo "baseline refreshed for the $(bash screenshots/host-arch.sh) lane; commit shots/baseline/ + screenshots/images/"

# Kept OUT of `check` on purpose: the deterministic gate stays offline and
# credential-free. Config is the composed `llmlint.yml`.
# LLM-judge lint — the non-deterministic, harness-backed tier.
lint-llm *paths:
    @command -v llmlint >/dev/null 2>&1 || { echo "llmlint not installed — run 'just setup-llmlint'" >&2; exit 1; }
    llmlint {{paths}}

# CI runs this before the model tier so a broken config fails in milliseconds
# instead of spending a harness call.
# Fast, deterministic llmlint gate — no model calls, no harness credential.
lint-llm-validate *args:
    @command -v llmlint >/dev/null 2>&1 || { echo "llmlint not installed — run 'just setup-llmlint'" >&2; exit 1; }
    llmlint validate {{args}}

# The cached `onepipeline-lint-llm:lint-llm-diff` target (`lint-llm/project.json` says why it has a project of its own) runs llmlint itself, keyed on the
# tree, the resolved base commit and `llmlint fingerprint`, so an unchanged pass
# replays and a failure is judged again; `--skip-nx-cache` forces a fresh judgement.
# NX_RUN_COMMANDS_DIRECTLY=false: Nx 23.1 resolves a run-commands task on the
# child's `exit` before reading its pipes, losing a fast-failing task's output
# when its stdout is not a terminal (spike-nx-output-loss-report); remove it once
# Nx collects run-commands output on `close`.
# The blocking `llmlint` PR check; `just gate` runs it before you push.
# llmlint scoped to the files this branch changed since it forked from main.
lint-llm-diff base="origin/main" *nx_args:
    #!/usr/bin/env bash
    set -euo pipefail
    base="$1"
    shift
    sha="$(git rev-parse --verify --quiet "${base}^{commit}")" || {
      echo "lint-llm-diff: '$base' does not resolve to a commit" >&2
      exit 2
    }
    echo "lint-llm-diff: judging the diff against $base ($sha)"
    LLMLINT_DIFF_BASE_SHA="$sha" ONEPIPELINE_NX_SHOW_OUTPUT=1 NX_RUN_COMMANDS_DIRECTLY=false \
      exec bash scripts/nx.sh run onepipeline-lint-llm:lint-llm-diff "$@"


# The double's own protocol/backstop checks, with an independent cache edge.
_codex-server-test: (_tier-test "onepipeline-codex-server" codex-server-tier)

_codex-server-test-quick: (_tier-test-quick codex-server-tier)

# Version-reading test: its own cache key retains the crate version.
_version-contract-test: (_tier-test "onepipeline-version-contract" version-contract-tier)

_version-contract-test-quick: (_tier-test-quick version-contract-tier)

# Version-reading test: its own cache key retains the crate version.
_version-e2e-test: (_tier-test "onepipeline-version-e2e" version-e2e-tier)

_version-e2e-test-quick: (_tier-test-quick version-e2e-tier)

# Version-reading test: its own cache key retains the crate version.
_version-package-test: (_tier-test "onepipeline-version-package" version-package-tier)

_version-package-test-quick: (_tier-test-quick version-package-tier)

# Isolated output/review read-count journey; shared harness tests stay in e2e.
_plan_output_reads-test: (_tier-test "onepipeline-plan-output-reads" plan-output-reads-tier)

_plan_output_reads-test-quick: (_tier-test-quick plan-output-reads-tier)
