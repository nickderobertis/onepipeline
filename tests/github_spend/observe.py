#!/usr/bin/env python3
"""Throwaway shared observer experiment; only the GitHub subprocess is substituted.

This caches unanswered reads as unanswered, never as absence. The two-hour freshness
tradeoff is deliberately a proposed contract, not a production implementation. Running
the generated workload is its point-in-time proof; a second durable suite would retain
the spike's process and repository cost after the experiment has served its purpose.
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from urllib.parse import parse_qs, urlparse


def main():
    root = Path(os.environ["ONEPIPELINE_FAKE_DIR"])
    # llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] Rust generates
    # this private configuration immediately before this reader runs. Required-key and
    # shape checks refuse drift in the measurement itself; it publishes no format that
    # a permanent quality-gate reconciliation would protect after this one-off spike.
    configuration = json.loads((root / "observer.json").read_text())
    assert root.is_absolute() and root.is_dir()
    assert isinstance(configuration, dict)
    assert all(isinstance(configuration[key], str) and Path(configuration[key]).is_absolute()
               for key in ["clock", "fake_gh"])
    assert all(isinstance(key, str) and isinstance(value, str) and Path(value).is_absolute()
               for key, value in configuration["repositories"].items())
    assert all(isinstance(key, str) and isinstance(value, str)
               for key, value in configuration["changes"].items())
    # llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
    args = sys.argv[1:]
    assert args and all(isinstance(arg, str) for arg in args)
    if args[0] == "pr":
        assert (len(args) == 7 and args[:2] == ["pr", "view"] and args[2].isdecimal()
                and int(args[2]) > 0 and args[3] == "--repo" and args[5] == "--json"
                and len(args[4].split("/")) == 2 and all(args[4].split("/")) and args[6])
    else:
        assert len(args) == 3 and args[0] == "api" and args[2] == "--include"
        parsed = urlparse(args[1])
        route_parts = parsed.path.split("/")
        assert (len(route_parts) == 4 and route_parts[0] == "repos" and all(route_parts)
                and route_parts[3] == "pulls" and "head" in parse_qs(parsed.query))
    started = time.monotonic()
    mode = os.environ.get("SPEND_CANDIDATE", "0")
    assert mode in {"0", "1"}
    candidate = mode == "1"
    cache = root / "observer-cache"
    cache.mkdir(exist_ok=True)
    epoch = int(Path(configuration["clock"]).read_text())
    checkout = None
    branch = None
    repo = None
    number = None
    if "--repo" in args:
        repo = args[args.index("--repo") + 1]
        checkout = configuration["repositories"].get(repo)
        if args[:2] == ["pr", "view"]:
            number = int(args[2])
            branch = configuration["changes"].get(f"{repo}#{args[2]}")
        elif "--head" in args:
            branch = args[args.index("--head") + 1]
    elif args[0] == "api" and args[1].startswith("repos/"):
        route = urlparse(args[1])
        parts = route.path.split("/")
        repo = "/".join(parts[1:3])
        checkout = configuration["repositories"].get(repo)
        head = parse_qs(route.query).get("head", [""])[0]
        branch = head.split(":", 1)[-1] or None
        number = next((int(key.rsplit("#", 1)[1]) for key, value in configuration["changes"].items()
                       if key.startswith(f"{repo}#") and value == branch), None)
    tip = ""
    if checkout and branch:
        read = subprocess.run(["git", "rev-parse", "--verify", f"refs/heads/{branch}"],
                              cwd=checkout, capture_output=True, text=True, check=False)
        tip = f"{read.returncode}:{read.stdout.strip()}"
    local_state = []
    if number is not None:
        token = f"retained-{number - 1:04}"
        # llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This layout is
        # the locked release's measurement fixture, not a published observer contract.
        # The same invocation creates it and proves invalidation through real retirement;
        # retaining a separate quality gate would turn the throwaway spike into upkeep.
        for path in [root.parent / "onevcs-home" / "sessions" / f"{token}.json",
                     root.parent / "onevcs-home" / "streams" / f"{token}.ndjson"]:
            local_state.append(hashlib.sha256(path.read_bytes()).hexdigest() if path.exists() else "absent")
        # llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
    key = hashlib.sha256(json.dumps([args, tip, local_state]).encode()).hexdigest()
    entry = cache / f"{key}.json"
    # A kernel-owned lock is released on process death; PID reuse is immaterial.
    with (cache / f"{key}.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if "SPEND_HOLD_GATE" in os.environ:
            gate = Path(os.environ["SPEND_HOLD_GATE"])
            assert gate.is_absolute() and gate.parent == root
            gate.with_suffix(".entered").write_text(str(os.getpid()))
            while not gate.exists():
                time.sleep(0.01)
        held = json.loads(entry.read_text()) if candidate and entry.exists() else None
        hit = held is not None and (
            (held["code"] == 0 and 0 <= epoch - held["epoch"] < 7_200_000)
            or (held["code"] != 0 and epoch == held["epoch"]))
        if hit:
            answer = held
        else:
            if args[:2] == ["pr", "view"] and (int(args[2]) - 1) % 110 >= 105:
                with (root / "invocations.jsonl").open("a") as ledger:
                    ledger.write(json.dumps({"tool": "gh", "args": args}) + "\n")
                answer = {"code": 1, "stdout": "", "stderr": "error connecting to api.github.com\n"}
            else:
                result = subprocess.run([configuration["fake_gh"], *args], capture_output=True,
                                        text=True, check=False)
                answer = {"code": result.returncode, "stdout": result.stdout, "stderr": result.stderr}
            answer["epoch"] = epoch
            if candidate:
                staged = entry.with_suffix(f".{os.getpid()}.staged")
                staged.write_text(json.dumps(answer))
                staged.replace(entry)
        with (root / "observer-telemetry.jsonl").open("a") as telemetry:
            telemetry.write(json.dumps({"hit": hit, "seconds": time.monotonic() - started,
                                        "candidate": candidate, "args": args}) + "\n")
    sys.stdout.write(answer["stdout"])
    sys.stderr.write(answer["stderr"])
    return answer["code"]


if __name__ == "__main__":
    sys.exit(main())
