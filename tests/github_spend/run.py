#!/usr/bin/env python3
"""Run the throwaway real-boundary spike and retain its numerical evidence."""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scale", choices=["small", "large", "all"], default="all")
    parser.add_argument("--reuse-fixtures", action="store_true")
    parser.add_argument("--large-sweeps", choices=[2, 6], type=int, default=6)
    parser.add_argument("--deadline-unix", type=float)
    args = parser.parse_args()
    if args.deadline_unix is not None:
        assert math.isfinite(args.deadline_unix) and args.deadline_unix > 0
    scratch = Path(os.environ["ONEPIPELINE_NODE_SCRATCH_DIR"])
    assert scratch.is_absolute() and scratch.is_dir(), "dispatch scratch must exist"
    root = Path(__file__).resolve().parents[2]
    cohorts = [(1, 1), (1, 4), (10, 40)]
    cohorts = [(scale, drivers) for scale, drivers in cohorts
               if args.scale == "all" or (scale == 1) == (args.scale == "small")]
    if not args.reuse_fixtures:
        for scale in {scale for scale, _ in cohorts}:
            fixture = scratch / f"spend-fixture-{scale}"
            if fixture.exists():
                shutil.rmtree(fixture)
    began = time.monotonic()
    build = subprocess.run(["cargo", "build", "--locked", "--release", "--bin", "onepipeline", "--config", "profile.release.package.onepipeline.debug-assertions=true"], cwd=root, check=False)
    if build.returncode:
        raise RuntimeError("release engine build failed")
    engine = root / "target" / "release" / "onepipeline"
    result_path = scratch / "github-spend-results.json"
    selected = {(23*scale, drivers) for scale, drivers in cohorts}
    results = ([row for row in json.loads(result_path.read_text())
                if (row["repositories"], row["drivers"]) not in selected]
               if args.scale != "all" and result_path.exists() else [])
    outer_deadline = args.deadline_unix or (time.time() + 5400)
    for scale, drivers in cohorts:
        for candidate in [0, 1]:
            env = dict(os.environ, SPEND_SCALE=str(scale), SPEND_DRIVERS=str(drivers),
                       SPEND_CANDIDATE=str(candidate), SPEND_ENGINE_BIN=str(engine),
                       SPEND_SWEEPS=str(args.large_sweeps if scale == 10 else 6))
            if scale == 10:
                remaining_cases = 2 - candidate
                env["SPEND_DEADLINE_UNIX"] = str(time.time() + max(0, outer_deadline-time.time())/remaining_cases)
            log = scratch / f"spend-{scale}-{drivers}-{candidate}.log"
            print(f"running scale={scale} drivers={drivers} candidate={candidate}; log={log}", flush=True)
            with log.open("w") as output:
                result = subprocess.run(["cargo", "test", "--locked", "--features", "github-spend-spike",
                                         "--test", "github_spend", "measure", "--", "--exact", "--nocapture"],
                                        cwd=root, env=env, stdout=output, stderr=subprocess.STDOUT, check=False)
            if result.returncode:
                raise RuntimeError(f"measurement failed ({result.returncode}): {log.read_text()[-12000:]}")
            # llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This
            # consumes output from the Rust measurement just run, with required-key
            # reads that fail this command on drift. It is point-in-time evidence, not
            # an independently released format requiring a permanent quality gate.
            analysis_began = time.monotonic()
            measured = json.loads((scratch / f"measurement-{scale}-{drivers}-{candidate}.json").read_text())
            telemetry = measured.pop("observer_telemetry")
            measured["observer"] = {"requests": len(telemetry), "hits": sum(v["hit"] for v in telemetry),
                                    "process_seconds": sum(v["seconds"] for v in telemetry)}
            measured["analysis_seconds"] = time.monotonic() - analysis_began
            results.append(measured)
            print(json.dumps({"repositories": measured["repositories"], "drivers": drivers,
                              "complete": measured.get("complete", True), "candidate": candidate, "discovery": measured["discovery"]["calls"]["total"],
                              "sweeps": [v["calls"]["total"] for v in measured["sweeps"]],
                              "seconds": measured["total_seconds"], "observer": measured["observer"]}), flush=True)
            (scratch / "github-spend-results.json").write_text(json.dumps(results, indent=2) + "\n")
            # llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
    print(f"measurement_command_seconds={time.monotonic() - began:.3f}", flush=True)


if __name__ == "__main__":
    main()
