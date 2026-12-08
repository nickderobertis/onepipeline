#!/usr/bin/env python3
"""One-off observer overhead calibration; the real batch is quoted in the report.

A permanent suite would retain a subprocess benchmark after this spike has served
its purpose. This command instead asserts on real refused reads and cache hits.
"""
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import time


def main():
    scratch = Path(os.environ["ONEPIPELINE_NODE_SCRATCH_DIR"])
    assert scratch.is_absolute() and scratch.is_dir()
    repository = Path(__file__).resolve().parents[2]
    fixture = scratch / "spend-fixture-1"
    assert fixture.is_dir(), "run the small measurement first"
    isolated = scratch / "observer-overhead-world"
    assert not isolated.exists(), "calibration directory must be fresh"
    shutil.copytree(fixture, isolated)
    try:
        fakes = isolated / "fakes"
        # llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This adapts
        # the same invocation's private measurement fixture, not a released format.
        # The real observer below validates and consumes it; a permanent drift gate
        # would retain a benchmark that this point-in-time task does not need.
        config_path = fakes / "observer.json"
        config = json.loads(config_path.read_text())
        assert isinstance(config["repositories"], dict)
        config["repositories"] = {
            key: str(isolated / Path(value).relative_to(scratch / "spend-1"))
            for key, value in config["repositories"].items()
        }
        config["clock"] = str(isolated / "journey-clock" / "offset")
        config["fake_gh"] = str(repository / "target/debug/fake-gh")
        assert Path(config["fake_gh"]).is_file()
        config_path.write_text(json.dumps(config))
        # llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
        observer = repository / "tests/github_spend/observe.py"
        args = ["pr", "view", "106", "--repo", "owner/repo-013", "--json",
                "state,mergeCommit,headRefOid,closingIssuesReferences"]
        durations = {}
        for mode in ["0", "1"]:
            env = dict(os.environ, ONEPIPELINE_FAKE_DIR=str(fakes), SPEND_CANDIDATE=mode,
                       GIT_CONFIG_GLOBAL=str(isolated / "gitconfig"), DBUS_SESSION_BUS_ADDRESS="disabled:")
            elapsed = []
            for _ in range(100):
                began = time.monotonic()
                result = subprocess.run([str(observer), *args], env=env, capture_output=True,
                                        text=True, check=False)
                elapsed.append(time.monotonic() - began)
                assert result.returncode == 1 and "error connecting to api.github.com" in result.stderr
            durations[mode] = elapsed
        # llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] These are
        # records just produced by this calibration's observer. Required-key reads
        # fail this one-off command on drift; there is no independently released
        # telemetry format requiring a permanent quality gate.
        analysed = time.monotonic()
        rows = [json.loads(line) for line in (fakes / "observer-telemetry.jsonl").read_text().splitlines()]
        assert len(rows) == 200 and sum(row["hit"] for row in rows) == 99
        analysis_seconds = time.monotonic() - analysed
        summary = {}
        for index, mode in enumerate(["0", "1"]):
            inner = sum(row["seconds"] for row in rows[index * 100:(index + 1) * 100])
            summary[mode] = {"requests": 100, "subprocess_wall_seconds": sum(durations[mode]),
                             "median_wall_seconds": statistics.median(durations[mode]),
                             "inner_wall_seconds": inner,
                             "startup_config_exit_seconds": sum(durations[mode]) - inner}
        replay = scratch / "telemetry-append-replay.jsonl"
        assert not replay.exists()
        began = time.monotonic()
        for row in rows:
            with replay.open("a") as output:
                output.write(json.dumps(row) + "\n")
        append_seconds = time.monotonic() - began
        result = {"observer": summary, "analysis_seconds": analysis_seconds,
                  "serialization_append_close_replay_seconds": append_seconds,
                  "replay_records": len(rows), "replay_bytes": replay.stat().st_size}
        # llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
        (scratch / "observer-overhead.json").write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps(result))
    finally:
        shutil.rmtree(isolated)


if __name__ == "__main__":
    main()
