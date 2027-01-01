"""Launching a plan from a board, and approving its design, as this host runs them: the recipes of a
private copy of ai-orchestrator, over a synthetic host and a loopback board.

    board_launch.py prepare ROOT --built OUT --orchestrator CHECKOUT    ROOT/host is what `host-history generate` wrote
    board_launch.py launch ROOT [--repeat 10] [--only today,one,light,cold] [--json FILE]
    board_launch.py approve ROOT [--repeat 10] [--only today,version,here,keep,tidy] [--json FILE]
        --record adds each ten's times and request counts, and nothing else, to `timings.json` beside this file
    board_launch.py changed ROOT           what each launch does after each change since the review
    board_launch.py trouble ROOT           what each approval does when something goes wrong
    board_launch.py steps ROOT             what each whole operation does and when, process by process
    board_launch.py serve ROOT             the loopback and the environment, for one command by hand

Delays are `delays.json` beside this file, each measured from this host; the report says where.
"""
import argparse, collections, contextlib, fcntl, json, os, pathlib, re, shutil, signal, statistics, subprocess, sys, tempfile, time, urllib.request

here = pathlib.Path(__file__).resolve().parent
# Each body ends in the 34 KB of notes this host's own task template adds.
PLAN, TASKS, BYTES = "launched", 20, 1_200_000 - 20 * 34_500
# What each version is: which scripts of the checkout, and what the patched programs are told.
AHEAD = "streams,asked,ahead"
LAUNCHES = {
    "today": {"scripts": "today"},
    # One read with every body, and the check told the result.
    "one": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "one", "ONEPIPELINE_SPIKE": "streams,asked"},
    # The same with the plan held, which it does not look at.
    "one-held": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "one", "ONEPIPELINE_SPIKE": "streams,asked"},
    # One read of what moved; bodies this host holds. `light-plain` leaves out asking this host ahead.
    "light": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "light", "ONEPIPELINE_SPIKE": AHEAD},
    "light-plain": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "light", "ONEPIPELINE_SPIKE": "streams"},
    "cold": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "light", "ONEPIPELINE_SPIKE": AHEAD},
    # Launched on what this host holds; the driver asks the board before it dispatches anything.
    "behind": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "held", "ONEPIPELINE_SPIKE": AHEAD},
    "behind-cold": {"scripts": "spike", "ORCHESTRATOR_SPIKE_READ": "held", "ONEPIPELINE_SPIKE": AHEAD},
}
APPROVALS = {
    "today": {"scripts": "today"},
    "version": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "version"},
    "version-cold": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "version"},
    "here": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "here"},
    "here-cold": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "here"},
    "tidy-cold": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "tidy"},
    "keep": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "keep"},
    "tidy": {"scripts": "spike", "ORCHESTRATOR_SPIKE_APPROVAL": "tidy"},
}


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def reference():
    """Milliseconds of one fixed piece of arithmetic: this machine is a virtual one, and the same
    work has taken it 1.6 times as long an hour later."""
    began = time.perf_counter()
    sum(at * at for at in range(300_000))
    return (time.perf_counter() - began) * 1000


class Bench:
    def __init__(self, root):
        self.root, self.aio = root, root / "aio"
        host = json.loads((root / "host/host.json").read_text())
        self.env = {**host["env"], "HOME": str(root / "home"), "TMPDIR": str(root / "tmp"),
                    "PATH": f"{root}/aio/.venv/bin:{root}/bin:/usr/local/bin:/usr/bin:/bin", "GH_PROJECTS_TOKEN": "loopback-token", "XDG_CONFIG_HOME": str(root / "home/.config"), "XDG_CACHE_HOME": str(root / "home/.cache"),
                    "ONEVCS_GH": str(here / "gh"), "ORCHESTRATOR_SPIKE_ENGINE": str(root / "aio/node_modules/onepipeline-cli-linux-arm64/bin/onepipeline")}
        for name in [n for n in self.env if n.startswith("ONETASKGRAPH_") and "SPIKE" not in n]:
            del self.env[name]
        for name in ("ONEPIPELINE_LAUNCHER_SESSION", "ONEPIPELINE_NODE_GRAPH", "ONEPIPELINE_PROJECT_DIR"):
            self.env.pop(name, None)
        self.env["ONEPIPELINE_LAUNCHER_SESSION"] = "synthetic"
        self.held = {"ORCHESTRATOR_SPIKE_HELD": str(root / "held")}
        self.runs = pathlib.Path(self.env["ONEPIPELINE_RUNS_DIR"])

    def post(self, path, given=None):
        return urllib.request.urlopen(urllib.request.Request(self.endpoint + path, json.dumps(given).encode()), timeout=60).read()

    def get(self, path):
        return json.loads(urllib.request.urlopen(self.endpoint + path, timeout=60).read())

    @contextlib.contextmanager
    def board(self):
        at = self.root / "board"
        shutil.rmtree(at, ignore_errors=True)
        at.mkdir()
        schema = max(pathlib.Path(os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo"), "registry/src").glob("*/onetaskgraph-github-projects-*")) / "tests/fixtures/schema.graphql"
        child = subprocess.Popen([sys.executable, str(here / "plan_board.py"), str(at), str(schema), str(here / "delays.json")], stderr=open(at / "err", "w"))
        try:
            while not (at / "endpoint").exists():
                if child.poll() is not None:
                    sys.exit((at / "err").read_text())
                time.sleep(0.05)
            self.endpoint = (at / "endpoint").read_text()
            self.env["HOST_HISTORY_ENDPOINT"] = self.endpoint
            yaml = (self.aio / "onetaskgraph.template.yaml").read_text()
            write(self.aio / "onetaskgraph.yaml", yaml.replace("@endpoint", self.endpoint))
            yield self
        finally:
            child.terminate()
            child.wait()

    def run(self, words, extra=None, stdin=None, check=True):
        done = subprocess.run(words, cwd=self.aio, env={**self.env, **(extra or {})}, input=stdin, capture_output=True, text=True)
        if check and done.returncode:
            sys.exit(f"{' '.join(map(str, words))[:300]}: exit {done.returncode}\n{done.stdout[-1500:]}\n{done.stderr[-3000:]}")
        return done

    def store(self, *words, **more):
        return self.run([".venv/bin/onetaskgraph", *words, "--no-interactive"], **more)

    def scripts(self, which):
        for name in ("plan-attestation-check.sh", "design-approval.sh"):
            shutil.copy(here / "orchestrator" / name if which == "spike" else self.root / "scripts-today" / name, self.aio / "scripts" / name)

    def forget(self):
        """End and remove every run a launch left, its driver with it."""
        for run in self.runs.glob(PLAN + "*"):
            self.run([self.env["ORCHESTRATOR_SPIKE_ENGINE"], "stop", run.name, "--force"], check=False)
            shutil.rmtree(run, ignore_errors=True)

    def reset(self, state):
        self.forget()
        # An answer the pass before kept here is told to that pass's board, never to this one's.
        for _ in range(300):
            if not list((self.root / "held/approvals").glob("*.json")):
                break
            time.sleep(0.1)
        shutil.rmtree(self.root / "held/approvals", ignore_errors=True)
        self.post("/restore", state)
        shutil.rmtree(self.runs / "human-items", ignore_errors=True)
        if (self.root / "items").exists():
            shutil.copytree(self.root / "items", self.runs / "human-items")

    def timed(self, words, extra, held=True, behind=False):
        """One command with the board's answers held: how long it took, and who asked for what."""
        self.post("/forget")
        self.post("/delays", held)
        began, clock = time.time(), time.monotonic()
        done = self.run(words, extra, check=False)
        wall, ended = time.monotonic() - clock, time.time()
        settled = None
        # What the command left to be done once it had answered: the board asked, or told.
        while behind and time.time() - began < 30 and settled is None:
            time.sleep(0.01)
            if any(self.runs.glob(PLAN + "*/confirmed.json")) or list((self.root / "held/approvals").glob("*.told")):
                settled = time.time() - began
        asked = self.get("/log")["requests"]
        self.post("/delays", False)
        mine = [r for r in asked if r["began"] <= ended]
        waited, last = 0.0, began
        for r in sorted(mine, key=lambda r: r["began"]):
            waited += max(0.0, min(r["ended"], ended) - max(r["began"], last))
            last = max(last, min(r["ended"], ended))
        return {"wall": wall, "zero": began, "github": waited, "asked": [(r["kind"], r["by"]) for r in mine], "spans": [(round(r["began"] - began, 3), round(r["ended"] - began, 3), r["kind"]) for r in mine], "after": len(asked) - len(mine), "later": [(r["kind"], r["by"]) for r in asked if r["began"] > ended], "settled": settled, "exit": done.returncode, "out": done.stdout[-3000:], "err": done.stderr[-3000:], "load": os.getloadavg()[0], "reference": reference()}


def bars(bench):
    bar = bench.run([".venv/bin/oneagentgraph", "run", "graphs/planner.yaml", "--judge-only", "--member", "worker", "--persona", "graphs/../personas/planner.yaml", "--bar-fingerprint"]).stdout.strip()
    design = json.loads(bench.run([bench.env["ORCHESTRATOR_SPIKE_ENGINE"], "template", "resolve", "design-doc", "--json"], {"ONEPIPELINE_TEMPLATE_ROOT": str(bench.aio / "templates")}).stdout)["digest"]
    return bar, design


def checkout(root, built, orchestrator):
    """A copy of ai-orchestrator whose tools are its own, but for the two programs under test."""
    aio = root / "aio"
    subprocess.run(["git", "clone", "--quiet", "--shared", str(orchestrator), str(aio)], check=True)
    for name in (".venv/bin", "node_modules/.bin", "node_modules/onepipeline-cli-linux-arm64/bin"):
        (aio / name).mkdir(parents=True, exist_ok=True)
    for program in (orchestrator / ".venv/bin").iterdir():
        if program.name != "onetaskgraph":
            (aio / ".venv/bin" / program.name).symlink_to(program.resolve() if program.name.startswith("python") else program)
    (aio / ".venv/pyvenv.cfg").symlink_to(orchestrator / ".venv/pyvenv.cfg")
    shutil.copytree(orchestrator / "node_modules/onepipeline-cli", aio / "node_modules/onepipeline-cli")
    shutil.copy(orchestrator / "node_modules/onepipeline-cli-linux-arm64/package.json", aio / "node_modules/onepipeline-cli-linux-arm64/package.json")
    (aio / "node_modules/.bin/onepipeline").symlink_to("../onepipeline-cli/bin/onepipeline.js")
    (root / "scripts-today").mkdir(exist_ok=True)
    for name in ("plan-attestation-check.sh", "design-approval.sh"):
        shutil.copy(aio / "scripts" / name, root / "scripts-today" / name)
    (root / "bin").mkdir(exist_ok=True)
    for name in ("just", "jq", "node", "uv", "bun"):
        if found := shutil.which(name):
            (root / "bin" / name).unlink(missing_ok=True)
            (root / "bin" / name).symlink_to(os.path.realpath(found) if name != "node" else subprocess.run(["node", "-p", "process.execPath"], capture_output=True, text=True).stdout.strip())
    yaml = (aio / "onetaskgraph.yaml").read_text()
    yaml = yaml.replace("owner: nickderobertis", "owner: synthetic").replace("repository: nickderobertis/ai-orchestrator", "repository: synthetic/plans").replace("creation_owners: [nickderobertis]", "creation_owners: [synthetic]")
    yaml = re.sub(r"project_number: \d+", "project_number: 1", yaml).replace("token_env: GH_PROJECTS_TOKEN", 'token_env: GH_PROJECTS_TOKEN\n      endpoint: "@endpoint/board/1/graphql"')
    yaml = yaml.replace("Needs attention", "Needs Attention").replace("Cancelled", "Canceled").replace("urgent: Critical", "urgent: Urgent")
    write(aio / "onetaskgraph.template.yaml", yaml)


def programs(root, built):
    for name, at in (("onetaskgraph", ".venv/bin/onetaskgraph"), ("onepipeline", "node_modules/onepipeline-cli-linux-arm64/bin/onepipeline")):
        (root / "aio" / at).unlink(missing_ok=True)
        shutil.copy(built / name, root / "aio" / at)


def plan(bench):
    """Twenty rendered tasks holding 1.2 MB between them and a rendered design, reviewed in the
    authoring folder as `just review-plan` records it, then copied to the board."""
    shutil.rmtree(bench.aio / ".plans", ignore_errors=True)
    for name in (".plans", ".follow-ups/runs", ".test-fixtures"):
        (bench.aio / name).mkdir(parents=True, exist_ok=True)
    tmp = bench.root / "tmp"
    roots = {"ONEPIPELINE_TEMPLATE_ROOT": str(bench.aio / "templates")}
    engine = bench.env["ORCHESTRATOR_SPIKE_ENGINE"]
    words = [{"quote": "make it quick"}]
    for name in ("plan-task", "design-doc"):
        write(tmp / f"{name}.json", bench.run([engine, "template", "resolve", name, "--json"], roots).stdout)
    write(tmp / "description.md", "A plan of twenty long tasks.\n")
    bench.store("project", "create", "authoring", "--id", PLAN, "--title", PLAN, "--metadata", "onepipeline.schema_version=3", "--metadata", 'onepipeline.goal={"text":"Act on eight repositories"}', "--metadata", "onepipeline.concurrency=4", "--body-file", str(tmp / "description.md"))
    ids = []
    for at in range(TASKS):
        line = f"Step {at} changes one thing and says why it may. It touches nothing another step owns. "
        write(tmp / "answers.json", json.dumps({"user_words": words, "what": "\n\n".join([line * 6] * (BYTES // TASKS // (len(line) * 6))), "why": "People wait less.", "goals": ["Step %d is done." % at], "acceptance_criteria": ["Step %d is done and proven." % at]}))
        more = ["--depends-on", ids[-1]] if at else []
        made = bench.store("task", "create", "authoring", "--project", f"authoring:{PLAN}", "--title", f"feat: step {at}", "--status", "todo", "--repository", f"github.com/synthetic/r{at % 8}", "--metadata", f'onepipeline.id="step-{at}"', "--metadata", 'onepipeline.persona="engineer"', "--metadata", "onepipeline.parked=true",
                           "--template-loader", str(tmp / "plan-task.json"), "--answers", str(tmp / "answers.json"), *more, "--json")
        ids.append(re.search(r'"(authoring:[^"]+)"', made.stdout)[1])
    write(tmp / "answers.json", json.dumps({"what": "What will be built. " * 1500, "why": "People wait less.", "goals": ["It is quick."], "architecture": "One read.", "units": [], "acceptance_criteria": ["It is quick."]}))
    bench.store("document", "create", "authoring", "--id", PLAN + "-design", "--project", f"authoring:{PLAN}", "--title", "The design", "--template-loader", str(tmp / "design-doc.json"), "--answers", str(tmp / "answers.json"))
    bar, design = bars(bench)
    keys = [line.split()[1] for line in bench.run([engine, "plan", "writeback-keys"]).stdout.splitlines()]
    excludes = [w for key in sorted(set(keys)) for w in ("--exclude", key)]
    attest = lambda record, one, under: bench.store(record, "attest", one, "--kind", "plan-review", "--by", "synthetic", "--bar", under, *excludes)
    for one in ids:
        attest("task", one, bar)
    attest("project", f"authoring:{PLAN}", bar)
    digest = tmp / "plan-digest"
    bench.scripts("spike")
    bench.run([engine, "plan", "check", "--require-rendered", "true", "--check", "scripts/plan-attestation-check.sh", f"authoring:{PLAN}"], {**roots, "ORCHESTRATOR_SPIKE_READ": "one", "ONEPIPELINE_SPIKE_PLAN_DIGEST": str(digest)}, check=False)
    attest("document", f"authoring:{PLAN}-design", f"{bar}@plan:{digest.read_text()}")
    bench.store("project", "copy", f"authoring:{PLAN}", "--to", "plans", "--documents")
    issues = bench.get("/issues")
    project = next(n for n, held in issues.items() if held["title"] == PLAN)
    members = {held["title"]: n for n, held in issues.items() if held["parent"] == project}
    size = sum(held["bytes"] for n, held in issues.items() if held["parent"] == project or n == project)
    print(f"a plan of {len(ids)} tasks and a design: {len(members)} items filed on the board under it, {size / 1e6:.2f} MB of bodies")
    return {"project": project, "design": next(n for t, n in members.items() if t.startswith("DESIGN: ")), "tasks": [members[f"feat: step {at}"] for at in range(TASKS)], "bar": bar, "template": design}


def states(bench):
    """The board unapproved, with the question a refused launch raised; and approved."""
    ids = plan(bench)
    bench.post("/change", {"what": "age"})
    bench.post("/save", "unapproved")
    bench.scripts("today")
    shutil.rmtree(bench.root / "items", ignore_errors=True)
    shutil.rmtree(bench.runs / "human-items", ignore_errors=True)
    refused = bench.run(launch_words(ids), check=False)
    found = re.search(r'"id":\s*"([^"]+)"', bench.run([bench.env["ORCHESTRATOR_SPIKE_ENGINE"], "human-items", "list", "--json"], check=False).stdout)
    if not refused.returncode or not found:
        sys.exit(f"the unapproved plan was not refused with a question:\n{refused.stdout[-1500:]}{refused.stderr[-3000:]}")
    ids["item"] = found[1]
    # As many open questions as this host has open items.
    for at in range(104):
        write(bench.root / "tmp/ask.json", json.dumps({"schema_version": 1, "dedup_key": f"q-{at}", "kind": "question", "title": f"Decide {at}", "body": "What a person is needed for. " * 40, "priority": "medium", "choices": [{"id": "yes", "title": "yes", "description": "yes"}], "owner": {"session": "synthetic", "run": None, "plan": None}, "block": {"scope": "nothing"}, "approval": None}))
        bench.run([bench.env["ORCHESTRATOR_SPIKE_ENGINE"], "human-items", "raise", "--input", str(bench.root / "tmp/ask.json")])
    shutil.copytree(bench.runs / "human-items", bench.root / "items")
    bench.run(answer_words(ids))
    bench.post("/change", {"what": "age"})
    bench.post("/save", "approved")
    (bench.root / "ids.json").write_text(json.dumps(ids))
    return ids


def launch_words(ids):
    return ["just", "orchestrate", f"plans:{ids['project']}", "--detach", "--dag-graph", "off", "--success-hook", "", "--failure-hook", ""]


def answer_words(ids):
    return ["just", "human-items", "answer", ids["item"], "--choice", "approve"]


def told(bench, version):
    """What a version's programs are told; today's are told nothing, and hold nothing."""
    return {**bench.held, **{key: value for key, value in version.items() if key != "scripts"}} if len(version) > 1 else {}


def show(name, records):
    """A candidate's ten, as the report's table has them."""
    wall = [r["wall"] for r in records]
    kinds = collections.Counter(kind for kind, _ in records[0]["asked"])
    mid = statistics.median
    print(f"{name:8} {len(wall):3} runs  median {mid(wall):6.2f}  slowest {max(wall):6.2f} s   GitHub {mid(r['github'] for r in records):6.2f}  this host {mid(r['wall'] - r['github'] for r in records):5.2f} s (slowest {max(r['wall'] - r['github'] for r in records):.2f})  requests {sorted({len(r['asked']) for r in records})}, after it {sorted({r['after'] for r in records})}  exits {sorted({r['exit'] for r in records})}  load {min(r['load'] for r in records):.1f}-{max(r['load'] for r in records):.1f}, reference {mid(r['reference'] for r in records):.0f} ms", flush=True)
    print(f"          the whole operation, what follows the answer included: {sorted({len(r['asked']) + r['after'] for r in records})} requests")
    print(f"          each: " + " ".join(f"{w:.2f}" for w in wall))
    for (kind, by), count in collections.Counter(tuple(a) for a in records[0]["asked"]).items():
        print(f"          {count:2} x {kind:48} {by}")
    for kind, by in records[0]["later"]:
        print(f"           then {kind:46} {by}")
    if records[0]["settled"]:
        print(f"           the board asked or told after {mid(r['settled'] for r in records):.2f} s, at the slowest {max(r['settled'] for r in records):.2f}")


def measure(bench, args, versions, words, state):
    ids, kept = states(bench), {}
    for name in args.only.split(",") if args.only else versions:
        version = versions[name]
        bench.scripts(version["scripts"])
        records = []
        shutil.rmtree(bench.root / "held", ignore_errors=True)
        if words is launch_words:
            warm(bench, name, ids, state)
        elif name != "today" and not name.endswith("cold"):
            # The question that showed the design holds what its key was made of.
            bench.reset(state)
            bench.store("document", "approval", "snapshot", f"plans:{ids['design']}", "--kind", "design-approval", "--bar", ids["template"], extra=bench.held)
        for _ in range(args.repeat):
            bench.reset(state)
            if name.endswith("cold"):
                shutil.rmtree(bench.root / "held", ignore_errors=True)
            records.append(bench.timed(words(ids), told(bench, version), behind=name.startswith(("behind", "here"))))
            if records[-1]["exit"]:
                print(records[-1]["out"][-800:], records[-1]["err"][-1800:])
                break
        bench.forget()
        show(name, records)
        kept[name] = records
        if args.record:
            at = here / "timings.json"
            sets = json.loads(at.read_text()) if at.exists() else []
            commit = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=here, capture_output=True, text=True).stdout.strip()
            sets.append({"operation": "launch" if words is launch_words else "approval", "candidate": name, "commit": commit, "seconds": [round(r["wall"], 2) for r in records],
                         "requests_before_answer": sorted({len(r["asked"]) for r in records}), "requests_whole": sorted({len(r["asked"]) + r["after"] for r in records}),
                         "told_after_seconds": [round(r["settled"], 2) for r in records if r["settled"]], "github_median": round(statistics.median(r["github"] for r in records), 2),
                         "load": [round(min(r["load"] for r in records), 1), round(max(r["load"] for r in records), 1)], "reference_ms": round(statistics.median(r["reference"] for r in records), 1)})
            at.write_text("[\n" + ",\n".join(json.dumps(one) for one in sets) + "\n]\n")
    if args.json:
        pathlib.Path(args.json).write_text(json.dumps(kept))


def warm(bench, name, ids, state):
    """What this host holds after reading the plan as it was reviewed."""
    shutil.rmtree(bench.root / "held", ignore_errors=True)
    if name.startswith(("light", "behind", "one-held", "x")):
        bench.reset(state)
        bench.store("project", "attestation", "check-all", f"plans:{ids['project']}", "--require", "plan-review", extra={**bench.held, "ORCHESTRATOR_SPIKE_READ": "light"}, check=False)
        # The launch before this one: which repositories the plan names.
        bench.run(launch_words(ids), told(bench, {**LAUNCHES["light"]}), check=False)


def confirmed(bench, done):
    """What the driver of a launch made before the board was asked found, and when."""
    began = time.monotonic()
    while time.monotonic() - began < 20:
        for run in bench.runs.glob(PLAN + "*"):
            if (run / "confirmed.json").exists():
                return
            if (run / "refused-by-the-board.json").exists():
                # Nothing may have been dispatched: the journal says what the run did.
                kinds = collections.Counter(json.loads(line)["kind"] for line in open(run / "events.jsonl"))
                done["err"] += " REFUSED BEHIND: " + json.loads((run / "refused-by-the-board.json").read_text())["why"] + f"; its journal: {dict(kinds)}"
                shutil.rmtree(run)
                return
        time.sleep(0.02)
    done["err"] += " the driver never said"


Bench.confirmed = confirmed


def outcome(bench, done):
    """Whether a launch started, and what refused it, with this board's ids named by what they are."""
    said = done["err"] + done["out"]
    for id_, name in bench.names.items():
        said = said.replace(id_, name)
    reasons = sorted(set(re.findall(r"plans:([\w -]+: (?:plan-review|design-approval) is \w+(?: \([\w -]+\))?)", said)))
    started = bool(list(bench.runs.glob(PLAN + "*/launch.json")))
    if behind := re.search(r"REFUSED BEHIND: (.*)", done["err"]):
        return "ended", [behind[1]], ""
    other = "" if reasons or started else " ".join(said.split())[-300:]
    return ("LAUNCHED" if started else "refused"), reasons, other


def name_all(bench, ids):
    bench.names = {ids["project"]: "the project", ids["design"]: "the design", **{t: f"step {n}" for n, t in enumerate(ids["tasks"])}}


def changed(bench, args):
    ids = states(bench)
    name_all(bench, ids)
    task, last = ids["tasks"][7], ids["tasks"][-1]
    text = lambda id_: {"what": "body", "id": id_, "from": "one thing", "to": "another thing"}
    cases = {
        "nothing": [],
        "a task's body": [text(task)],
        "a task's title": [{"what": "title", "id": task}],
        "a dependency added": [{"what": "depend", "id": task, "on": ids["tasks"][2]}],
        "a dependency removed": [{"what": "undepend", "id": last}],
        "a task's status, to in progress": [{"what": "status", "id": last, "to": "In Progress"}],
        "a task's status, to done": [{"what": "status", "id": ids["tasks"][0], "to": "Done"}],
        "a task's status, to cancelled": [{"what": "status", "id": last, "to": "Canceled"}],
        "the project's description": [{"what": "body", "id": ids["project"], "from": "twenty long", "to": "other"}],
        "the design document": [{"what": "body", "id": ids["design"], "from": "will be", "to": "may be"}],
        "the design document's title": [{"what": "title", "id": ids["design"]}],
        "a task added": [{"what": "add", "like": last, "from": "step-19", "to": "step-20"}],
        "a task removed": [{"what": "remove", "id": last}],
        "the approval withdrawn": [{"what": "withdraw", "id": ids["design"]}],
        "a body, in the second it was read": "second",
    }
    table = {}
    for name in args.only.split(",") if args.only else ("today", "one", "light", "behind"):
        bench.scripts(LAUNCHES[name]["scripts"])
        for case, steps in cases.items():
            warm(bench, name, ids, "approved")
            bench.reset("approved")
            if steps == "second":
                # Edited, read, and edited again with the clock showing the same second.
                bench.post("/change", {"what": "recent", "id": task})
                bench.store("project", "attestation", "check-all", f"plans:{ids['project']}", "--require", "plan-review", extra={**told(bench, LAUNCHES[name])}, check=False)
                steps = [{**text(task), "same": True}]
            for step in steps:
                bench.post("/change", step)
            # Today's reading of the whole session history decides nothing here and takes 7 s.
            done = bench.timed(launch_words(ids), {"ONEPIPELINE_SPIKE": "streams", **told(bench, LAUNCHES[name])}, held=False)
            if name == "behind" and not done["exit"]:
                bench.confirmed(done)
            table[case, name] = (*outcome(bench, done), len(done["asked"]), [kind for kind, _ in done["asked"]])
            verdict, reasons, other, asked, kinds = table[case, name]
            same = "" if name == "today" or (case, "today") not in table else "  as today" if table[case, "today"][:2] == (verdict, reasons) else "  NOT AS TODAY"
            print(f"{name:6} {case:36} {verdict:9} {asked:2} requests{same}  {'; '.join(reasons)[:420]} {other}", flush=True)
    bench.forget()


def trouble(bench, args):
    ids = states(bench)
    name_all(bench, ids)
    design = ids["design"]
    edit = {"what": "body", "id": design, "from": "will be", "to": "may be"}

    def answer(name, **more):
        return bench.timed(answer_words(ids), told(bench, APPROVALS[name]), held=False, **more)

    def item(name=None):
        """The items this design still waits on, and whether the one answered is settled."""
        for one in json.loads(bench.run([bench.env["ORCHESTRATOR_SPIKE_ENGINE"], "human-items", "list", "--json"], check=False).stdout):
            if (one.get("item") or one)["id"] == ids["item"]:
                return "still open"
        return "settled"

    def tell(name, case, done):
        # What an answer kept here still has to tell the board, told.
        for _ in range(100):
            if name != "here" or not list((bench.root / "held/approvals").glob("*.json")):
                break
            time.sleep(0.2)
        comments = [c for c in bench.get("/issues")[design]["comments"] or []]
        launched = bench.timed(launch_words(ids), {**told(bench, LAUNCHES["today" if name == "today" else "one"]), **told(bench, APPROVALS[name])}, held=False)
        verdict, reasons, other = outcome(bench, launched)
        bench.forget()
        said = " ".join((done["err"] + done["out"]).split()) if done else ""
        print(f"{name:8} {case:44} exit {done['exit'] if done else '-'}, {len(done['asked']) if done else 0} requests; {len(comments)} approval comments; the question is {item()}; a launch then: {verdict} {'; '.join(reasons)} {other}\n{'':9}said: {said[:330]}", flush=True)

    for name in args.only.split(",") if args.only else ("today", "version", "here", "tidy"):
        bench.scripts(APPROVALS[name]["scripts"])

        def fresh():
            shutil.rmtree(bench.root / "held", ignore_errors=True)
            bench.reset("unapproved")
            if name != "today":
                bench.store("document", "approval", "snapshot", f"plans:{design}", "--kind", "design-approval", "--bar", ids["template"], extra=bench.held)

        fresh()
        tell(name, "nothing wrong", answer(name))
        fresh()
        bench.post("/change", edit)
        tell(name, "the document changed since it was read", answer(name))
        for when in ("before", "after"):
            fresh()
            bench.post("/arm", {when: edit})
            tell(name, f"it changed just {when} the comment landed", answer(name))
        fresh()
        answer(name)
        shutil.rmtree(bench.runs / "human-items")
        shutil.copytree(bench.root / "items", bench.runs / "human-items")
        tell(name, "the same approval already stood", answer(name))
        fresh()
        bench.post("/arm", {"refuse": 99})
        refused = answer(name)
        bench.post("/arm", {"refuse": 0})
        tell(name, "the board refused", refused)
        fresh()
        bench.post("/arm", {"hold": True})
        (bench.root / "board/held").unlink(missing_ok=True)
        killed = subprocess.Popen(answer_words(ids), cwd=bench.aio, env={**bench.env, **told(bench, APPROVALS[name])}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        for _ in range(400):
            if (bench.root / "board/held").exists():
                break
            time.sleep(0.05)
        os.killpg(killed.pid, signal.SIGKILL)
        bench.post("/arm", {"hold": False})
        killed.wait()
        tell(name, "killed once the comment was written", None)
        tell(name, "  and answered again", answer(name))
        # Approved, then changed, then approved again as it now is.
        fresh()
        answer(name)
        bench.post("/change", edit)
        bench.timed(launch_words(ids), {**told(bench, LAUNCHES["today" if name == "today" else "one"]), **told(bench, APPROVALS[name])}, held=False)
        listed = bench.run([bench.env["ORCHESTRATOR_SPIKE_ENGINE"], "human-items", "list", "--json"], check=False).stdout
        asked = [i for i in json.loads(listed) if "design" in json.dumps(i).lower() and "launched" in json.dumps(i)]
        mine, kept = [i for i in asked if (i.get("item") or i).get("id") != ids["item"]], ids["item"]
        if mine:
            ids["item"] = (mine[-1].get("item") or mine[-1])["id"]
            tell(name, "approved again after a change", answer(name))
        else:
            print(f"{name:8} approved again after a change: no new question was raised: {listed[:300]}")
        ids["item"] = kept


def steps(bench, args):
    """What each whole operation spends its time on: its scripts by their own clock, the engine by
    its own account, each board request by the board's. Tracing the processes would slow them."""
    ids = states(bench)
    for what, versions, words, state in (("launch", LAUNCHES, launch_words, "approved"), ("approval", APPROVALS, answer_words, "unapproved")):
        for name in args.only.split(",") if args.only else ("today", "light" if what == "launch" else "version"):
            version = versions[name]
            bench.scripts(version["scripts"])
            if what == "launch":
                warm(bench, name, ids, state)
            elif name != "today":
                bench.store("document", "approval", "snapshot", f"plans:{ids['design']}", "--kind", "design-approval", "--bar", ids["template"], extra=bench.held)
            bench.reset(state)
            spans, trace = bench.root / "tmp/spans", bench.root / "tmp/trace"
            shutil.rmtree(spans, ignore_errors=True)
            spans.mkdir()
            trace.unlink(missing_ok=True)
            for script in ("orchestrate.sh", "onepipeline.sh", "plan-attestation-check.sh", "design-approval.sh", "plan-store.sh"):
                at = bench.aio / "scripts" / script
                text = at.read_text()
                if "HOST_HISTORY_CLOCK" not in text:
                    first, rest = text.split("\n", 1)
                    at.write_text(f"{first}\nexec 7>>{trace}; BASH_XTRACEFD=7; PS4='+T $EPOCHREALTIME {script} $$ '; set -x # HOST_HISTORY_CLOCK\n{rest}")
            done = bench.timed(words(ids), {**told(bench, version), "ONEPIPELINE_PROFILE_SPANS": str(spans)})
            print(f"== {what}, {name}: {done['wall']:.2f} s, exit {done['exit']}")
            lines = [m.groups() for line in open(trace, errors="replace") if (m := re.match(r"\++T ([\d.]+) (\S+) (\d+) (.*)", line))]
            zero = done["zero"]
            by = collections.defaultdict(list)
            for at, script, pid, said in lines:
                by[script, pid].append((float(at), said))
            for (script, pid), ran in by.items():
                ends = [at for at, _ in ran[1:]] + [None]
                print(f"   {script}: from {ran[0][0] - zero:.2f} to {ran[-1][0] - zero:.2f} s")
                for (at, said), end in zip(ran, ends):
                    if end and end - at > 0.004:
                        print(f"      at {at - zero:6.2f}  for {end - at:6.3f} s  {' '.join(os.path.basename(w) if w.startswith('/') else w for w in said.split())[:120]}")
            for path in sorted(spans.glob("*.json")):
                account = json.loads(path.read_text())
                if account["verb"] not in ("drive-run", "stop"):
                    print(f"   the engine, {account['verb']}: from {account['started_at'] - zero:.2f} s for {account['wall_ms'] / 1000:.2f}; " + ", ".join(f"{s['name']} x{s['count']} {s['self_wall_ms']:.0f} ms" for s in sorted(account["spans"], key=lambda s: -s["self_wall_ms"])[:12] if s["self_wall_ms"] >= 2))
            for start, end, kind in done["spans"]:
                print(f"   the board: at {start:6.2f}  for {end - start:6.3f} s  {kind}")
            subprocess.run(["git", "checkout", "-q", "--", "scripts"], cwd=bench.aio, check=True)
    bench.forget()


def prepare(args):
    args.root.mkdir(exist_ok=True)
    for name in ("tmp", "home/.config", "home/.cache"):
        (args.root / name).mkdir(parents=True, exist_ok=True)
    if not (args.root / "aio").exists():
        checkout(args.root, args.built, args.orchestrator)
    programs(args.root, args.built)
    host = json.loads((args.root / "host/host.json").read_text())
    write(args.root / "host/vcs/home/rules.yml", "version: 4\nrules:\n  - match: {owner: synthetic}\n    visibility: public\n    publication: change-auto\ndefault: {publication: change-auto, approvals: none}\n")
    print("prepared over", host["facts"]["runs"], "runs")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("verb", choices=["prepare", "launch", "approve", "changed", "trouble", "steps", "serve"])
    ap.add_argument("root", type=lambda p: pathlib.Path(p).resolve())
    ap.add_argument("--built", type=lambda p: pathlib.Path(p).resolve())
    ap.add_argument("--orchestrator", type=lambda p: pathlib.Path(p).resolve())
    ap.add_argument("--repeat", type=int, default=10)
    ap.add_argument("--only")
    ap.add_argument("--json")
    ap.add_argument("--record", action="store_true")
    args = ap.parse_args()
    if args.verb == "prepare":
        prepare(args)
        raise SystemExit
    # One measurement at a time in a root: two would time each other and share one board's files.
    only = open(args.root / "lock", "w")
    fcntl.flock(only, fcntl.LOCK_EX | fcntl.LOCK_NB)
    bench = Bench(args.root)
    with bench.board():
        if args.verb == "launch":
            measure(bench, args, LAUNCHES, launch_words, "approved")
        elif args.verb == "approve":
            measure(bench, args, APPROVALS, answer_words, "unapproved")
        elif args.verb == "changed":
            changed(bench, args)
        elif args.verb == "trouble":
            trouble(bench, args)
        elif args.verb == "steps":
            steps(bench, args)
        elif args.verb == "serve":
            print(json.dumps({"ids": states(bench), "env": bench.env}), flush=True)
            signal.pause()
