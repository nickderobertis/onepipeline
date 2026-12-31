#!/usr/bin/env python3
"""Every figure of `spike-host-reads`'s report: `just host-reads PART SCRATCH`, then `just host-reads tables SCRATCH`.

Build first with `just host-reads-build`. SCRATCH/host is the full-size synthetic host and
SCRATCH/real/runs a copy of this host's run records (`copy`), so no prototype writes beside a
live run; onevcs's home is read where it is. Each part appends JSON lines to SCRATCH/figures and
prints aggregates alone. "Apart" replays each landing answer, and GitHub's comments, from a file
the same command wrote, which takes the cost of asking away and changes nothing else.
"""
import collections, json, os, re, shutil, statistics, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parents[2]
PART, SCRATCH = sys.argv[1], Path(sys.argv[2]).resolve()
REST = sys.argv[3:]
HOST, REAL, FIGURES = SCRATCH / "host", SCRATCH / "real/runs", SCRATCH / "figures"
BINARY = HERE / "target/host-reads/onepipeline"
ORCHESTRATOR = Path(os.environ.get("AI_ORCHESTRATOR", Path.home() / "ai-orchestrator"))
SESSION = os.environ.get("ONEPIPELINE_LAUNCHER_SESSION", "none")
FIGURES.mkdir(parents=True, exist_ok=True)

def harness():
    said = subprocess.run(["cargo", "test", "--release", "--locked", "--no-run", "--test", "host_history"], cwd=HERE, capture_output=True, text=True,
                          env={**os.environ, "CARGO_TERM_QUIET": "false", "CARGO_PROFILE_RELEASE_LTO": "off", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16", "CARGO_PROFILE_RELEASE_STRIP": "false"}).stderr
    return HERE / re.search(r"\((target/\S+)\)", said)[1]
RUN = harness() if PART != "tables" else None

def ran(name, words, env=None, cwd=None):
    """Run the harness and keep its records under `name`, whatever else it said beside them."""
    done = subprocess.run([str(RUN), *words], cwd=cwd or HERE, env={**os.environ, **(env or {})}, capture_output=True, text=True)
    records = [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]
    said = re.sub(re.escape(SESSION), "SESSION", done.stderr)
    with open(FIGURES / "records.jsonl", "a") as out:
        for record in records:
            record["name"], record["said"] = name, said
            record["command"] = record.get("command", "").replace(SESSION, "SESSION")
            out.write(json.dumps(record) + "\n")
    shown = [f"{r.get('wall_seconds', r.get('whole_seconds', 0)):.3f}" for r in records]
    print(name, shown or done.stderr[-600:], flush=True)
    return records, said

def variants(world):
    """Today and the prototype, each with the landing reads and GitHub included and apart."""
    stub = {"HOST_READS_LANDINGS": SCRATCH / f"{world}-landings.json", "HOST_READS_REVIEWS": SCRATCH / f"{world}-reviews.json"}
    proto = {"HOST_READS_PROTOTYPE": "1", "HOST_READS_CACHE": SCRATCH / f"{world}-cache"}
    return {"today included": {}, "today apart": stub, "prototype included": proto, "prototype apart": {**proto, **stub}}

def env_words(env):
    return [word for name, value in env.items() for word in ("--env", f"{name}={value}")]

SYNTHETIC = {
    "status settled": ["status", "@large"], "status live": ["status", "@live"], "status live, large queue": ["status", "@queued"],
    "results settled": ["results", "@large"], "results live": ["results", "@live"],
    "unwatched": ["unwatched", "--session", "synthetic"], "unpublished": ["unpublished", "--session", "synthetic", "--format", "json"], "next": ["next", "@queued"],
}
LISTINGS = {"runs": ["runs"], "goals": ["goals"]}
MINE = {name: words for name, words in SYNTHETIC.items() if name not in ("next", "status live, large queue")} | {
    "unwatched": ["unwatched", "--session", SESSION], "unpublished": ["unpublished", "--session", SESSION, "--format", "json"]}

def over_synthetic(names, only, repeat):
    channel = HOST / "runs/synthetic-live-0/channel"
    if not (SCRATCH / "channel").exists():
        # One surface claimed first, so every variant reads the journal in the same state.
        subprocess.run([str(RUN), "run", str(HOST), "--binary", str(BINARY), "--", *SYNTHETIC["next"]], capture_output=True)
    kept = SCRATCH / "channel"
    if not kept.exists():
        # What a manager reads: the run's queue holding surfaces nobody has read.
        shutil.copytree(channel, kept)
    for label, env in variants("synthetic").items():
        if only and only not in label:
            continue
        for name, words in names.items():
            each = ["--each", f"rm -rf '{channel}' && cp -a '{kept}' '{channel}'"] if name == "next" else []
            if "apart" in label:
                subprocess.run([str(RUN), "run", str(HOST), "--binary", str(BINARY), *each, *env_words(env), "--", *words], capture_output=True)
            ran(f"synthetic | {name} | {label}", ["run", str(HOST), "--binary", str(BINARY), "--repeat", str(repeat), *each, *env_words(env), "--", *words])

def over_real(names, only, repeat):
    for label, env in variants("real").items():
        if only and only not in label:
            continue
        for name, words in names.items():
            settings = {"ONEPIPELINE_RUNS_DIR": str(REAL)}
            if "apart" in label:
                subprocess.run([str(RUN), "here", "--binary", str(BINARY), *env_words(env), "--", *words], capture_output=True, env={**os.environ, **settings})
            ran(f"real | {name} | {label}", ["here", "--binary", str(BINARY), "--repeat", str(repeat), *env_words(env), "--", *words], settings)

def shadow():
    """A checkout of ai-orchestrator's recipes whose engine is the spike's binary."""
    at = SCRATCH / "shadow"
    if not at.exists():
        for name in ("scripts", "orchestrator", "config", "graphs"):
            shutil.copytree(ORCHESTRATOR / name, at / name, ignore=shutil.ignore_patterns("__pycache__"))
        for file in ORCHESTRATOR.glob("*"):
            if file.is_file() and file.stat().st_size < 1_000_000:
                shutil.copy2(file, at / file.name)
        (at / ".venv").symlink_to(ORCHESTRATOR / ".venv")
        (at / "templates").symlink_to(ORCHESTRATOR / "templates")
        (at / "node_modules/.bin").mkdir(parents=True)
        (at / "node_modules/.bin/onepipeline").symlink_to(BINARY)
    return at

def main():
    pick = REST[0] if REST else ""
    if PART == "copy":
        keep = {"events.jsonl", "checkpoint.json", "plan.json"}
        for run in Path(os.environ["ONEPIPELINE_RUNS_DIR"]).iterdir():
            if (run / "launch.json").is_file() and not (REAL / run.name).exists():
                (REAL / run.name).mkdir(parents=True)
                for file in run.iterdir():
                    if file.is_file() and (file.name in keep or file.stat().st_size < 200_000):
                        shutil.copy2(file, REAL / run.name)
                    elif file.name in ("channel", "acknowledgements"):
                        shutil.copytree(file, REAL / run.name / file.name)
    elif PART == "quick":
        over_synthetic(SYNTHETIC, pick, 5)
    elif PART == "listings":
        over_synthetic(LISTINGS, pick, 3 if "today included" == pick else 5)
    elif PART == "real":
        over_real(MINE, pick, 3)
    elif PART == "real-listings":
        over_real(LISTINGS, pick, 2 if "today included" == pick else 3)
    elif PART == "github":
        for label, env in {"today": {}, "prototype": {"HOST_READS_PROTOTYPE": "1", "HOST_READS_CACHE": SCRATCH / "github-cache"},
                           "prototype, waits 0.3 s": {"HOST_READS_PROTOTYPE": "1", "HOST_READS_CACHE": SCRATCH / "github-cache", "HOST_READS_REVIEW_WAIT_MS": "300"}}.items():
            ran(f"synthetic | status live, GitHub answering in 0.7 s | {label}", ["run", str(HOST), "--binary", str(BINARY), "--repeat", "5", "--host-delay", "700", *env_words({**env, "HOST_READS_LANDINGS": SCRATCH / "synthetic-landings.json"}), "--", "status", "@live"])
    elif PART == "recipes":
        # The recipe over the installed engine as people run it, then over the spike's, on the copy.
        words = {"unfinished": ["unfinished"], "unwatched": ["unwatched", "--session", SESSION], "unpublished": ["unpublished", "--session", SESSION], "status settled": ["status", "@large"],
                 "results settled": ["results", "@large"], "an engine that does nothing": ["status", "--help"]}
        both = {"installed": (ORCHESTRATOR, {}), "prototype included": (shadow(), variants("real")["prototype included"]), "prototype apart": (shadow(), variants("real")["prototype apart"])}
        for label, (cwd, env) in both.items():
            for name, asked in words.items():
                if label == "installed" or name != "an engine that does nothing":
                    ran(f"recipe | {name} | {label}", ["here", "--binary", "just", "--tree", "--repeat", "5", *env_words(env), "--", *asked], {"ONEPIPELINE_RUNS_DIR": str(REAL)}, cwd)
        for name in ("runs", "goals"):
            subprocess.run(["just", name], cwd=shadow(), capture_output=True, env={**os.environ, "ONEPIPELINE_RUNS_DIR": str(REAL), **{k: str(v) for k, v in variants("real")["prototype apart"].items()}})
            ran(f"recipe | {name} | prototype apart", ["here", "--binary", "just", "--tree", "--repeat", "5", *env_words(variants("real")["prototype apart"]), "--", name], {"ONEPIPELINE_RUNS_DIR": str(REAL)}, shadow())
        for name, program, asked in (("engine alone, --version", BINARY, ["--version"]), ("npm's launcher, --version", ORCHESTRATOR / "node_modules/.bin/onepipeline", ["--version"]),
                                     ("python alone", ORCHESTRATOR / ".venv/bin/python3", ["-c", "pass"]), ("unfinished's module, --help", ORCHESTRATOR / ".venv/bin/python3", ["-m", "orchestrator.unfinished", "--help"])):
            timed = []
            for _ in range(7):
                began = time.perf_counter()
                subprocess.run([str(program), *asked], cwd=ORCHESTRATOR, capture_output=True, env={**os.environ, "PYTHONPATH": str(ORCHESTRATOR)})
                timed.append(time.perf_counter() - began)
            with open(FIGURES / "records.jsonl", "a") as out:
                out.write(json.dumps({"name": f"part | {name} | installed", "wall_seconds": statistics.median(timed), "command": name}) + "\n")
            print(name, f"{statistics.median(timed):.4f}")
    elif PART == "driver":
        # A host of its own for each, for a driver leaves records behind that the next one reads.
        at = SCRATCH / "driver-host"
        # Settling, then a window, each in seconds: a minute holds one relay of the run's settled
        # sessions, and `sweep` holds one maintenance sweep and no relay.
        shapes = {
            "idle": (["--settle", "45", "--seconds", "61"], {"ONEPIPELINE_MAINTENANCE_PACE_SECONDS": "600"}, "idle, one minute"),
            "sweep": (["--settle", "24", "--seconds", "24"], {"ONEPIPELINE_MAINTENANCE_PACE_SECONDS": "26"}, "idle, one sweep"),
            "idle-paths": (["--settle", "45", "--seconds", "31", "--attribute"], {"ONEPIPELINE_MAINTENANCE_PACE_SECONDS": "600"}, "idle, one minute, attributed"),
            "sweep-paths": (["--settle", "24", "--seconds", "12", "--attribute"], {"ONEPIPELINE_MAINTENANCE_PACE_SECONDS": "26"}, "idle, one sweep, attributed"),
            "refused": (["--attached", "--store-refuses", "--settle", "25", "--seconds", "12"], {}, "board refusing writes"),
        }
        for shape, (words, env, title) in shapes.items():
            apart = {"HOST_READS_LANDINGS": str(SCRATCH / "driver-landings.json")}
            for label, on, stub in (("today", "0", {}), ("prototype", "1", {}), ("today apart", "0", apart)):
                if pick and pick != shape or stub and shape != "idle":
                    continue
                shutil.rmtree(at, ignore_errors=True)
                at.mkdir()
                subprocess.run([str(RUN), "generate", str(at)], check=True, capture_output=True)
                ran(f"driver | {title} | {label}", ["driver", str(at), "--binary", str(BINARY), *words, *env_words({**env, "ONEPIPELINE_LOAD1": "0", "HOST_READS_PROTOTYPE": on, **stub})])
        shutil.rmtree(at, ignore_errors=True)
    elif PART == "journey":
        stub = {"HOST_READS_LANDINGS": SCRATCH / "journey-landings.json"}
        for label, env in {"today included": {}, "prototype included": {"HOST_READS_PROTOTYPE": "1"}, "today apart": stub, "prototype apart": {"HOST_READS_PROTOTYPE": "1", **stub}}.items():
            if pick and pick not in label:
                continue
            for nth in range(3 + ("apart" in label)):
                root = SCRATCH / "journey"
                shutil.rmtree(root, ignore_errors=True)
                root.mkdir()
                spans = SCRATCH / "journey-spans"
                shutil.rmtree(spans, ignore_errors=True)
                spans.mkdir()
                words = ["journey", str(root), "--binary", str(BINARY), *env_words({**env, "ONEPIPELINE_PROFILE_SPANS": spans})]
                if "apart" in label and nth == 0:
                    subprocess.run([str(RUN), *words], capture_output=True)
                    continue
                ran(f"journey | one size, full host | {label}", words)
            shutil.rmtree(SCRATCH / "journey", ignore_errors=True)
    elif PART == "journey-paths":
        for label, on in (("today", "0"), ("prototype", "1")):
            root = SCRATCH / "journey"
            shutil.rmtree(root, ignore_errors=True)
            root.mkdir()
            ran(f"journey, attributed | closing out | {label}", ["journey", str(root), "--binary", str(BINARY), "--attribute", "--env", f"HOST_READS_PROTOTYPE={on}"])
            shutil.rmtree(root, ignore_errors=True)
    elif PART == "arenas":
        for words in ([], ["--trim"], ["--arenas", "2"], ["--arenas", "2", "--trim"]):
            ran("arenas | eight threads, three rounds | " + (" ".join(words) or "as today"), ["arenas", str(HOST), "--threads", "8", "--rounds", "3", *words])
    elif PART == "paths":
        for name, words in ({**SYNTHETIC, **LISTINGS}).items():
            if not pick or pick == name:
                # `next` consumes what it reads, so its queue is put back ahead of each execution.
                channel = HOST / "runs/synthetic-live-0/channel"
                each = ["--each", f"rm -rf '{channel}' && cp -a '{SCRATCH / 'channel'}' '{channel}'"] if name == "next" else []
                ran(f"paths | {name} | today", ["run", str(HOST), "--binary", str(BINARY), "--attribute", *each, *env_words(variants("synthetic")["today apart"]), "--", *words])
    elif PART == "relay":
        # This host's own run that asked for this: what its driver's minutely relay reads, read only.
        for name, words in (("each settled session", []), ("each settled session, attributed", ["--attribute"])):
            ran(f"relay | {name} | today", ["relay", str(Path(os.environ["ONEPIPELINE_RUNS_DIR"]) / os.environ["ONEPIPELINE_RUN_ID"]), *words])
    elif PART == "agree":
        # Does the prototype print what today's code prints? On the copy of this host's runs, ages aside.
        age, large, live = re.compile(r"\b\d+(ms|s|m|h|d)\b"), *(subprocess.run([str(RUN), "here", "--binary", str(BINARY), "--name", word], capture_output=True, text=True, env={**os.environ, "ONEPIPELINE_RUNS_DIR": str(REAL)}).stdout.strip() for word in ("@large", "@live"))
        printed = {}
        for name, words in ({**MINE, **LISTINGS}).items():
            words = [{"@large": large, "@live": live}.get(word, word) for word in words]
            for label in ("today apart", "prototype apart"):
                env = {**os.environ, "ONEPIPELINE_RUNS_DIR": str(REAL), **{key: str(value) for key, value in variants("real")[label].items()}}
                printed[name, label] = age.sub("T", subprocess.run([str(BINARY), *words], env=env, capture_output=True, text=True).stdout).splitlines()
            one, other = printed[name, "today apart"], printed[name, "prototype apart"]
            print(f"{name}: {len(one)} lines, {sum(a != b for a, b in zip(one, other)) + abs(len(one) - len(other))} differ")
        # A run's tally as each listing prints it: `runs` on the run's own line, `goals` two under it.
        def tallies(lines, below):
            found = {}
            for at, line in enumerate(lines):
                words = line.lstrip("* ").split()
                tally = re.search(r"\d+/\d+ done(, \d+ [a-z ]+)*", lines[at + below] if at + below < len(lines) else "")
                if words and tally and (REAL / words[0]).is_dir():
                    found[words[0]] = tally[0].strip()
            return found
        runs, goals = tallies(printed["runs", "today apart"], 0), tallies(printed["goals", "today apart"], 2)
        apart = [run for run in runs if run in goals and runs[run] != goals[run]]
        print(f"today's `runs` and `goals` over {len(runs)} runs: {len(apart)} tallies disagree, such as {[(goals[run], runs[run]) for run in apart][:5]} (goals, runs)")
    elif PART == "waits":
        # The long readings' candidate mechanisms: pages dropped, onevcs's own cache gone, a queue's lock held.
        vcs = HOST / "vcs/home"
        for name in ("unwatched", "unpublished", "status settled"):
            ran(f"waits | {name} | pages dropped", ["run", str(HOST), "--binary", str(BINARY), "--repeat", "3", "--cold", str(HOST), "--", *SYNTHETIC[name]])
        ran("waits | unpublished | onevcs cache and decisions gone", ["run", str(HOST), "--binary", str(BINARY), "--repeat", "3", "--each", f"rm -rf '{vcs}/cache' '{vcs}/decisions'", "--", *SYNTHETIC["unpublished"]])
        # Every onevcs lock held at once, as closing one session's clone holds its repository's.
        hold = f"find '{vcs}' -name '*.lock' | while read lock; do flock -x \"$lock\" sleep 5 > /dev/null 2>&1 & done; sleep 0.3"
        for name in ("unpublished", "unwatched", "status live"):
            ran(f"waits | {name} | onevcs locks held 5 s", ["run", str(HOST), "--binary", str(BINARY), "--each", hold, "--", *SYNTHETIC[name]])
        for queue in ("surfaces", "commands"):
            path = HOST / f"runs/synthetic-live-0/channel/.lock/{queue}.lock"
            path.parent.mkdir(exist_ok=True)
            hold = f"flock -x '{path}' sleep 5 > /dev/null 2>&1 & sleep 0.1"
            ran(f"waits | next | {queue} lock held 5 s", ["run", str(HOST), "--binary", str(BINARY), "--each", hold, "--", *SYNTHETIC["next"]])
    elif PART == "tables":
        tables()

def tables():
    rows = collections.defaultdict(list)
    for line in open(FIGURES / "records.jsonl"):
        record = json.loads(line)
        rows[record["name"]].append(record)
    middle = lambda records, key: statistics.median(r.get(key, 0) for r in records)
    print("name | n | load | wall s (range) | cpu s | peak MB | read MB | opens | re-opens | processes | GitHub")
    for name, records in rows.items():
        if "wall_seconds" not in records[0]:
            continue
        loads = [float(n) for r in records[:1] for n in re.findall(r"load ([\d.]+)", r.get("said", ""))] or [0]
        walls = [r["wall_seconds"] for r in records]
        print(f"{name} | {len(records)} | {min(loads):.1f}-{max(loads):.1f} | {statistics.median(walls):.3f} ({min(walls):.3f}-{max(walls):.3f}) | {middle(records, 'cpu_seconds'):.3f} | {middle(records, 'peak_rss_bytes') / 1e6:.0f} | "
              f"{middle(records, 'read_bytes') / 1e6:.1f} | {middle(records, 'opens'):.0f} | {middle(records, 'repeat_opens'):.0f} | {middle(records, 'processes'):.0f} | {middle(records, 'host_requests'):.0f}")
    for name, records in rows.items():
        if "session" in records[0] and "seconds" in records[0]:
            print(f"{name} | n {len(records)} | " + ", ".join(f"{middle(records, key):.2f} {key}" for key in ("seconds", "read_bytes")) + f", {len({r['session'] for r in records})} sessions")
        if "whole_seconds" in records[0] or "arena_limit" in records[0]:
            keys = [k for k, v in records[0].items() if isinstance(v, (int, float)) and not isinstance(v, bool)]
            last = records if "whole_seconds" in records[0] else records[-1:]
            print(f"{name} | n {len(last)} | loads {[r.get('load') for r in last]} | " + ", ".join(f"{k} {middle(last, k) / (1e6 if k.endswith('bytes') else 1):.2f}{' MB' if k.endswith('bytes') else ''}" for k in keys))

main()
