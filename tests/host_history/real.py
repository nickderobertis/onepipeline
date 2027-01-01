"""The board reads of a launch timed on the real board, by the programs that send them, each in a
process of its own as a person's command is. Reads only; prints counts and durations.

    scripts/plan-store.sh python3 .../real.py PROJECT DOCUMENT --built OUT --scratch DIR [--each 10]
                                                          (from ai-orchestrator, which holds the token)

`today` is the installed release. Its requests are told apart by whether the process had already
connected, because connecting is part of the first. Each request's time is the store's own record.
"""
import argparse, collections, glob, json, os, pathlib, shutil, statistics, subprocess, sys, time

ap = argparse.ArgumentParser()
ap.add_argument("project")
ap.add_argument("document")
ap.add_argument("--built", type=lambda p: pathlib.Path(p).resolve())
ap.add_argument("--scratch", type=lambda p: pathlib.Path(p).resolve())
ap.add_argument("--each", type=int, default=10)
args = ap.parse_args()
held, usage = args.scratch / "held", args.scratch / "vcs"
shutil.rmtree(args.scratch, ignore_errors=True)
usage.mkdir(parents=True)
base = {k: v for k, v in os.environ.items() if not k.startswith(("ONEVCS_", "ORCHESTRATOR_SPIKE"))} | {"ONEVCS_HOME": str(usage), "XDG_CACHE_HOME": str(args.scratch / "cache")}
check = ["project", "attestation", "check-all", args.project, "--require", "plan-review", "--json", "--no-interactive"]
snapshot = ["document", "approval", "snapshot", args.document, "--kind", "design-approval", "--bar", "timing", "--json", "--no-interactive"]
built, installed = str(args.built / "onetaskgraph"), ".venv/bin/onetaskgraph"
path = held / (args.project.split(":", 1)[1] + ".json")


def moved():
    """This host lost one body, as it would after somebody edited one."""
    kept = json.loads(path.read_text())
    kept["settled"].remove(kept["items"][-1]["id"])
    path.write_text(json.dumps(kept))


MODES = {
    "today's check": (installed, check, {}, None),
    "today's approval key": (installed, snapshot, {}, None),
    "one read, with every body": (built, check, {"ORCHESTRATOR_SPIKE_READ": "one"}, None),
    "one light read": (built, check, {"ORCHESTRATOR_SPIKE_READ": "light"}, None),
    "a light read, one body moved": (built, check, {"ORCHESTRATOR_SPIKE_READ": "light"}, moved),
    "one document alone": (built, snapshot, {}, None),
}
seen = set()


def records():
    fresh = []
    for name in glob.glob(str(usage / "usage/records/*/*")):
        for line in open(name):
            if line not in seen:
                seen.add(line)
                fresh.append(json.loads(line))
    return sorted(fresh, key=lambda r: r["at"])


took, whole, answers = collections.defaultdict(list), collections.defaultdict(list), {}
subprocess.run([built, *check], env=base | {"ORCHESTRATOR_SPIKE_HELD": str(held), "ORCHESTRATOR_SPIKE_READ": "light"}, check=True, capture_output=True)
records()
for _ in range(args.each):
    for mode, (program, words, told, before) in MODES.items():
        if before:
            before()
        env = base | told | ({"ORCHESTRATOR_SPIKE_HELD": str(held)} if program == built else {})
        began = time.monotonic()
        done = subprocess.run([program, *words], env=env, capture_output=True, text=True)
        whole[mode].append(time.monotonic() - began)
        if done.returncode not in (0, 3):
            sys.exit(f"{mode}: {done.stderr[-600:]}")
        answers.setdefault(mode, done.stdout)
        for at, record in enumerate(records()):
            name = record["operation"] if record["operation"] != "talking to GitHub" else mode if at == 0 else "the bodies that moved"
            took[mode, at, name].append(record["duration_ms"] / 1000)
print(f"load {os.getloadavg()[0]:.1f}, {args.each} of each, in turn, a process each")
for (mode, at, name), times in took.items():
    print(f"{mode:30} request {at + 1}, {name[:60]:60} n {len(times):2}  median {statistics.median(times):.3f}  slowest {max(times):.3f}  fastest {min(times):.3f} s{'  (connecting included)' if at == 0 else ''}")
for mode, times in whole.items():
    print(f"{mode:30} the whole process: median {statistics.median(times):.3f}  slowest {max(times):.3f} s, over one second {sum(t > 1 for t in times)} of {len(times)}")
checks = {mode: answers[mode] for mode in MODES if MODES[mode][1] is check}
print("every check answered alike:", len({json.dumps(json.loads(a), sort_keys=True) for a in checks.values()}) == 1, "; records checked:", len(json.loads(checks["today's check"])["entries"]))
print("requests made:", sum(len(t) for t in took.values()))
