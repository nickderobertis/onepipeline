"""What a person sits and waits for: each command a person acts with, today and prototyped.

    actions.py prepare ROOT            add the plan, the board, the items and the waits to a generated host
    actions.py measure ROOT --harness BIN --binary BIN --delay MS [--repeat N] [--only NAME] [--json FILE]

    actions.py refused ROOT --harness BIN --binary BIN     what a person sees of a board write that fails later
    actions.py recipes CHECKOUT        what the orchestrator's own recipes add to a command

Every scenario puts back what it changed ahead of each pass. `--delay` and `--question` are the host's
median answers as `github.py` measured them. The prototype is the same binary under `ONEPIPELINE_SPIKE`.
"""
import argparse, collections, json, os, pathlib, re, shutil, statistics, subprocess, sys, time, urllib.request

here = pathlib.Path(__file__).resolve().parent
TOKEN = "HOST_HISTORY_BOARD_TOKEN"
REPOSITORIES = 8
RULES = "version: 1\nrules: []\ndefault: {publication: change-auto, approvals: none}\n"
CHOICES = [{"id": i, "title": i, "description": i} for i in ("yes", "no")]


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def plan(root, name, criteria, parked):
    """`REPOSITORIES` tasks in a row, each of its own hosted repository."""
    write(root / f"store/projects/{name}.md", f"---\ntitle: {name}\nmetadata:\n  onepipeline.schema_version: 3\n  onepipeline.goal: {{\"text\": \"Act on eight repositories\"}}\n  onepipeline.concurrency: 4\n---\n\n\n")
    for at in range(REPOSITORIES):
        after = f'depends_on: ["{name}/{at - 1:03}-step"]\n' if at else ""
        write(root / f"store/tasks/{name}/{at:03}-step.md",
              f'---\ntitle: "feat: step {at}"\nproject: {name}\n{after}repositories: ["github.com/synthetic/r{at}"]\nmetadata:\n  onepipeline.id: step-{at}\n  onepipeline.persona: engineer\n'
              + ("  onepipeline.parked: true\n" if parked else "") + f"---\n\n## What\nDo step {at}.\n\n## Why\nSo the plan has it.\n\n## Acceptance criteria\n\n" + criteria.format(at=at))


GATED = "- Step {at} is done.\n  Check: `tests/step.rs`, run on the merge path by `test`.\n"


def item(key, kind, **more):
    return {"schema_version": 1, "dedup_key": key, "kind": kind, "title": f"Decide {key}", "body": "What a person is needed for. " * 40, "priority": "medium",
            "owner": {"session": "synthetic", "run": None, "plan": None}, "block": {"scope": "nothing"}, "approval": None, **more}


def prepare(root, binary):
    host = json.loads((root / "host.json").read_text())
    live, env = host["live"][1], host["env"]
    env[TOKEN] = "loopback-token"
    env["HOST_HISTORY_BINARY"] = binary
    (root / "host.json").write_text(json.dumps(host, indent=1))
    plan(root, "gated", "### Merge-path-verified\n\n" + GATED, False)
    plan(root, "parked", "- Step {at} is done.\n", True)
    write(root / "vcs/home/rules.yml", RULES)
    # An approval authority that takes as long as `approve-design` does where every visibility is declared.
    approval = "human_items:\n  enabled: true\n  approval_adapters:\n    board:\n      command: [sh, -c, \"sleep 4.5; jq -c '{board_copy,key}'\"]\n  hooks:\n    - {phase: design, kind: task, title: Approve the design, body: Read it and say., priority: high, block: {scope: nothing}, approval: {adapter: board}}\n"
    write(root / "xdg/onepipeline/config.yaml", approval + "  task_source: people\n")
    write(root / "onetaskgraph.board.yaml", f"""write_policy:
  visibility_command: [{env["ONEPIPELINE_ONEVCS_BIN"]}, boundary, inspect, --input, "-"]
  check_command: [{env["ONEPIPELINE_ONEVCS_BIN"]}, boundary, check, --destination, public, --input, "-"]
sources:
  people:
    plugin: github-projects
    visibility: public
    task_projection:
      host: {pathlib.Path("/proc/sys/kernel/hostname").read_text().strip()}
      directory: {root}/intents
      project: home
    config: &board
      owner: synthetic
      project_number: 1
      repository: synthetic/plans
      token_env: {TOKEN}
      endpoint: "@endpoint/board/1/graphql"
      status_mapping: {{todo: Todo, queued: Queued, in-progress: In Progress, unknown: Needs Attention, done: Done, cancelled: Canceled}}
      priority_mapping: {{urgent: Urgent, high: High, medium: Medium, low: Low}}
  board:
    plugin: github-projects
    visibility: public
    config: *board
""")
    plans = json.loads((root / "runs" / live / "launch.json").read_text())["project"]
    write(root / "runs" / live / "plan-reach.json", json.dumps({"plan": plans, "repositories": [f"github.com/synthetic/r{n}" for n in range(3)]}))
    write(root / "lengths.json", json.dumps({run: (root / "runs" / run / "events.jsonl").stat().st_size for run in host["live"]}))
    # The items: raised by the engine over an empty runs root, then moved beside the runs.
    apart, seeds = root / "items-made", root / "tmp/items"
    shutil.rmtree(apart, ignore_errors=True)
    calm = {**env, "ONEPIPELINE_RUNS_DIR": str(apart), "ONEPIPELINE_CONFIG": str(root / "calm.yaml")}
    write(root / "calm.yaml", approval)
    # Looked for upwards from the working directory: this one is the nearest, so none above it is read.
    write(root / ".onepipeline/config.yaml", "human_items:\n  enabled: true\n")
    check = lambda seconds: {"when": "check", "command": ["sh", "-c", f"sleep {seconds}; echo '{{\"expired\": false}}'"], "cwd": str(root), "interval_seconds": 3600, "timeout_seconds": 60}
    made = [item(f"task-{n}", "task") for n in range(75)] + [item(f"question-{n}", "question", choices=CHOICES) for n in range(30)]
    made[0]["expiry"] = [check(1.0)]
    for n, one in enumerate(made):
        write(seeds / f"{n}.json", json.dumps(one))
        done = subprocess.run([binary, "human-items", "raise", "--input", str(seeds / f"{n}.json")], env=calm, cwd=root, capture_output=True, text=True)
        if done.returncode:
            sys.exit("an item was not raised: " + done.stderr[:800])
        if one["dedup_key"] == "question-0":
            write(root / "question", json.loads(done.stdout)["item"]["item"]["id"])
    write(seeds / "phase.json", json.dumps({"owner": {"session": "synthetic", "run": None, "plan": None}, "dedup_key": "design-0", "approval": {"board_copy": "board:I_1", "key": "v1:0"}}))
    done = subprocess.run([binary, "human-items", "raise", "--phase", "design", "--context", str(seeds / "phase.json")], env=calm, cwd=root, capture_output=True, text=True)
    if done.returncode:
        sys.exit("the approval was not raised: " + done.stderr[:800])
    write(root / "design-item", json.loads(done.stdout)["item"]["item"]["id"])
    shutil.rmtree(root / "runs/human-items", ignore_errors=True)
    shutil.copytree(apart / "human-items", root / "runs/human-items")
    # One read runs the check and folds every run, so what a scenario waits for is what it adds.
    subprocess.run([binary, "human-items", "report"], env={**env, "ONEPIPELINE_CONFIG": str(root / "calm.yaml")}, cwd=root, stdout=subprocess.DEVNULL, check=True)
    shutil.rmtree(root / "items-seed", ignore_errors=True)
    shutil.copytree(root / "runs/human-items", root / "items-seed")
    # A run of the eight-repository plan with nothing to dispatch, for a reply to it.
    plan(root, "waiting", "- Step {at} is done.\n", True)
    write(root / "store/tasks/waiting/008-approve.md", "---\ntitle: Approve it\nproject: waiting\nmetadata:\n  onepipeline.id: approve\n  onepipeline.kind: human\n---\n\nApprove it, which only a person can do.\n")
    forget(root, host, "waiting")
    write(root / "vcs/home/rules.yml", "version: 4\nrules:\n  - match: {owner: synthetic}\n    visibility: public\ndefault: {publication: change-auto, approvals: none}\n")
    write(root / "onetaskgraph.yaml", "{}\n")
    started = subprocess.run([binary, "start", "plans:waiting", "--detach"], env={**env, "ONEPIPELINE_CONFIG": str(root / "calm.yaml")}, cwd=root, capture_output=True, text=True)
    if started.returncode:
        sys.exit("the waiting run did not start: " + started.stderr[-800:])
    time.sleep(2)
    subprocess.run([binary, "stop", "waiting", "--force"], env=env, cwd=root, capture_output=True, check=True)
    write(root / "vcs/home/rules.yml", RULES)
    print("prepared:", len(made), "open items")


NOTE = [{"op": "note", "id": "step-7", "addressee": "worker", "text": "Mind the edge at @n.", "deliver": "next"}]
ADD = [{"op": "add", "node": {"id": "added-@n", "title": "feat: added", "persona": "engineer", "parked": True, "repo": "github.com/synthetic/r1", "task":
        "## What\nDo it.\n\n## Why\nSo the plan has it.\n\n## Acceptance criteria\n\n### Merge-path-verified\n\n- It is done.\n  Check: `tests/step.rs`, run on the merge path by `test`.\n"}}]

# Name: the command, what is prototyped, and what each scenario sets up. `today` is always measured.
SCENARIOS = {
    "plan-check": ("plan check plans:gated", ["together", "once"], {}),
    "plan-check-declared": ("plan check plans:gated", ["once"], {"declared": True}),
    "plan-check-again": ("plan check plans:gated", ["once,shared"], {"asked": True}),
    "launch-after-check": ("start plans:parked --detach", ["once,shared,streams"], {"launches": True, "asked": True}),
    "launch": ("start plans:parked --detach", ["streams", "together,streams", "once,streams"], {"launches": True}),
    "report": ("human-items report", [], {}),
    "report-run-moved": ("human-items report", [], {"moved": True}),
    "report-check-due": ("human-items report", ["checks"], {"check": True}),
    "report-pass-due": ("human-items report", ["later", "once,later"], {"pass": True, "linger": 8}),
    "raise-task": ("human-items raise --input raise.json", ["together", "once", "once,later"], {"linger": 5}),
    "raise-question": ("human-items raise --input ask.json", [], {}),
    "answer-question": ("human-items answer @question --choice yes", [], {}),
    "answer-behind-approval": ("human-items answer @question --choice yes", ["apart"], {"approving": True}),
    "reply-note": ("reply waiting", ["once"], {"envelope": NOTE}),
    "reply-note-driven": ("reply waiting", ["together", "once", "once,shared", "once,shared,wake"], {"envelope": NOTE, "driven": "waiting"}),
    "reply-edit-driven": ("reply waiting", ["together", "once", "once,shared", "once,shared,wake"], {"envelope": ADD, "driven": "waiting"}),
    "approve-design": ("document approval record --kind design-approval --bar bar --label Design --input approval.json --no-interactive", ["once"], {"tool": "onetaskgraph", "approves": True}),
    "copy-plan": ("project copy plans:parked --to board --documents --no-interactive", ["once"], {"tool": "onetaskgraph"}),
}


def reset(root, name, prototype):
    """Put back what one pass of `name` changed, and give the next one a key of its own."""
    _, _, setup = SCENARIOS[name]
    host, now = json.loads((root / "host.json").read_text()), str(time.time_ns())
    if name.startswith(("report", "raise", "answer")):
        # What an earlier pass left running ends before the store it writes to is replaced.
        for _ in range(200):
            if not finishing(root) and not approving_still(root):
                break
            time.sleep(0.05)
        shutil.rmtree(root / "runs/human-items")
        shutil.copytree(root / "items-seed", root / "runs/human-items")
        shutil.rmtree(root / "intents", ignore_errors=True)
        for run, length in json.loads((root / "lengths.json").read_text()).items():
            os.truncate(root / "runs" / run / "events.jsonl", length)
        # Ten minutes separate one recovery pass from the next, so most commands find none due.
        write(root / "runs/human-items/projection-retries.json", json.dumps({"passed_ms": 1 if setup.get("pass") else int(time.time() * 1000)}))
        checks = root / "runs/human-items/checks.json"
        record = json.loads(checks.read_text())
        for entry in record["checks"].values():
            entry["ran_at_ms"] = 0 if setup.get("check") else int(time.time() * 1000)
        checks.write_text(json.dumps(record))
        owner = {"session": "synthetic", "run": host["live"][1], "plan": json.loads((root / "runs" / host["live"][1] / "launch.json").read_text())["project"]}
        write(root / "raise.json", json.dumps(item("raise-" + now, "task", owner=owner)))
        write(root / "ask.json", json.dumps(item("ask-" + now, "question", choices=CHOICES)))
        if setup.get("approving"):
            # Somebody approved a design a moment ago, and the authority is still being asked.
            approving = subprocess.Popen([host["env"]["HOST_HISTORY_BINARY"], "human-items", "complete", (root / "design-item").read_text()], cwd=root, start_new_session=True,
                                         env={**host["env"], "ONEPIPELINE_CONFIG": str(root / "calm.yaml"), "ONEPIPELINE_SPIKE": prototype}, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            write(root / "tmp/approving", str(approving.pid))
            time.sleep(0.5)
        if setup.get("moved"):
            for run in host["live"]:
                with open(root / "runs" / run / "events.jsonl", "a") as journal:
                    journal.write(json.dumps({"v": 2, "ts": "2026-12-31T00:00:00.000Z", "stream": "synthetic-moved", "seq": int(now), "source": "pipeline", "kind": "pool-maintenance", "labels": {"run_id": run}, "payload": {}, "artifacts": []}) + "\n")
    if setup.get("tool"):
        (root / "tmp/asked.json").unlink(missing_ok=True)
        if setup.get("approves"):
            design(root, host)
        elif loopback := address(root):
            urllib.request.urlopen(loopback + "/fresh-board").read()
        # A copy marks its source with where it went.
        plan(root, "parked", "- Step {at} is done.\n", True)
    if setup.get("driven"):
        # What the driver still writes of the pass before is not this one's to wait for.
        urllib.request.urlopen(address(root) + "/quiet").read()
        # A driver up for more than a minute holds no answer it still trusts.
        write(root / "lapsed", now)
    if setup.get("asked"):
        # Another command of this host asked about the same repositories ten seconds ago.
        kept = {f"synthetic/r{n}": {"at": int(time.time() * 1000) - 10_000, "public": True, "required": ["test"]} for n in range(REPOSITORIES)}
        write(root / "runs/.spike-asked.json", json.dumps(kept))
    if setup.get("envelope"):
        write(root / "envelope.json", json.dumps({"version": 4, "author": "planner", "commands": setup["envelope"]}).replace("@n", now))
        (root / "runs/.spike-asked.json").unlink(missing_ok=True)
    if setup.get("launches"):
        forget(root, host, "parked")


def address(root):
    """Where this measurement's loopback answers, as the store's configuration names it."""
    named = re.search(r'"(http://[^/"]+)', (root / "onetaskgraph.yaml").read_text())
    return named and named[1]


def design(root, host):
    """A plan and its design document on the board, and the request that approves it: what the
    engine hands the adapter an approving answer runs. Asked of the loopback without its delay."""
    endpoint = address(root)
    copied = root / "tmp/copied-to"
    if copied.exists() and copied.read_text() == endpoint:
        return
    env = {**host["env"], "ONEVCS_GH": str(here / "gh"), "HOST_HISTORY_ENDPOINT": endpoint, "KEEP": str(root / "tmp/asked.json"), "REPOSITORIES": " ".join(f"synthetic/r{n}" for n in range(REPOSITORIES))}

    def ask(*words):
        done = subprocess.run([shutil.which("onetaskgraph"), *words, "--no-interactive"], env=env, cwd=root, capture_output=True, text=True)
        if done.returncode:
            sys.exit(f"{' '.join(words[:3])}: {done.stderr[:900]}")
        return done.stdout

    urllib.request.urlopen(endpoint + "/setting-up").read()
    plan(root, "approved", "- Step {at} is done.\n", True)
    write(root / "store/documents/approved-design.md", "---\ntitle: The design\nproject: approved\n---\n\nWhat will be built, and why.\n")
    ask("project", "copy", "plans:approved", "--to", "board", "--documents")
    copy = json.loads(ask("document", "list", "--source", "board", "--json"))["items"][-1]["id"]
    board_copy, key = ask("document", "approval", "snapshot", copy, "--kind", "design-approval", "--bar", "bar").split("\n")[0].split("\t")
    write(root / "approval.json", json.dumps({"board_copy": board_copy, "key": key, "actor": "synthetic", "on_behalf_of": None}))
    (root / "tmp/asked.json").unlink(missing_ok=True)
    urllib.request.urlopen(endpoint + "/set-up").read()
    write(copied, endpoint)


def finishing(root):
    """Whether a process this harness left finishing a write of `root` is still running."""
    for entry in pathlib.Path("/proc").glob("[0-9]*/environ"):
        try:
            held = entry.read_bytes()
        except OSError:
            continue
        if b"ONEPIPELINE_SPIKE_FINISH=" in held and str(root).encode() in held:
            return True
    return False


def approving_still(root):
    """Whether the approval an earlier pass began is still going."""
    pid = root / "tmp/approving"
    return pid.exists() and "human-items" in (pathlib.Path("/proc") / pid.read_text() / "cmdline").read_text() if pid.exists() and (pathlib.Path("/proc") / pid.read_text()).exists() else False


def forget(root, host, plan):
    """End and remove every run a launch of `plan` left."""
    for run in (root / "runs").glob(plan + "*"):
        subprocess.run([host["env"]["HOST_HISTORY_BINARY"], "stop", run.name, "--force"], env=host["env"], cwd=root, capture_output=True)
        shutil.rmtree(run, ignore_errors=True)


def measure(args):
    root, host = args.root, json.loads((args.root / "host.json").read_text())
    os.environ["HOST_HISTORY_QUESTION_MS"] = str(args.question)
    os.environ["HOST_HISTORY_VISIBILITY_MS"] = str(args.visibility)
    names = args.only.split(",") if args.only else list(SCENARIOS)
    rows = []
    print(f"GitHub's answer {args.delay} ms, {args.question} ms to one question about eight repositories, {args.visibility} ms to one of their visibility alone, {args.repeat} repeats, medians; load {os.getloadavg()[0]:.1f}")
    print(f"{'scenario':21}{'prototype':17}{'wall s':>8}{'slowest':>8}{'GitHub s':>9}{'locks s':>8}{'CPU s':>7}{'peak MB':>8}{'read MB':>8}{'opens':>7}{'again':>7}{'procs':>6}{'asked':>6}{'at once':>8}{'after':>6}")
    for name in names:
        command, prototypes, setup = SCENARIOS[name]
        write(root / "vcs/home/rules.yml", "version: 4\nrules:\n  - match: {owner: synthetic}\n    visibility: public\n    publication: change-auto\ndefault: {publication: change-auto, approvals: none}\n" if setup.get("declared") else RULES)
        for prototype in ["today"] + prototypes:
            words = [args.harness, "run", str(root), "--binary", shutil.which("onetaskgraph") if setup.get("tool") else args.binary, "--host-delay", str(args.delay), "--repeat", str(args.repeat),
                     "--each", f"{sys.executable} {here}/actions.py reset {root} --only {name} --prototype {prototype}", "--linger", str(setup.get("linger", 0) if "later" in prototype else 0)]
            for pair in [f"ONEPIPELINE_SPIKE={prototype}"] + ([f"ONEPIPELINE_SPIKE_LAPSED={root}/lapsed"] if setup.get("driven") else []):
                words += ["--env", pair]
            if setup.get("tool"):
                asks = f'[{host["env"]["ONEPIPELINE_ONEVCS_BIN"]}, boundary, inspect, --input, "-"]'
                board = (root / "onetaskgraph.board.yaml").read_text()
                if prototype == "once":
                    words += ["--env", f"KEEP={root}/tmp/asked.json", "--env", "REPOSITORIES=" + " ".join(f"synthetic/r{n}" for n in range(REPOSITORIES))]
                    (root / "onetaskgraph.board.yaml").write_text(board.replace(asks, f"[{here}/inspect-once.sh]"))
            if setup.get("driven"):
                words += ["--driven", setup["driven"]]
            if setup.get("envelope"):
                words += ["--stdin", str(root / "envelope.json")]
            done = subprocess.run(words + ["--"] + command.replace("@question", (root / "question").read_text()).split(), capture_output=True, text=True)
            if setup.get("tool"):
                (root / "onetaskgraph.board.yaml").write_text(board)
            records = [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]
            if len(records) != args.repeat or any(r["exit_status"] for r in records):
                print(f"{name} {prototype}: FAILED\n{done.stderr[-1500:]}")
                continue
            mid = lambda key: statistics.median(r[key] for r in records)
            print(f"{name:21}{prototype:17}{mid('wall_seconds'):8.2f}{max(r['wall_seconds'] for r in records):8.2f}{mid('host_seconds'):9.2f}{mid('lock_seconds'):8.2f}{mid('cpu_seconds'):7.2f}{mid('peak_rss_bytes') / 1e6:8.0f}{mid('read_bytes') / 1e6:8.1f}{mid('opens'):7.0f}{mid('repeat_opens'):7.0f}{mid('processes'):6.0f}{mid('host_requests'):6.0f}{mid('host_requests_together'):8.0f}{mid('host_requests_after'):6.0f}", flush=True)
            spans = collections.defaultdict(list)
            for r in records:
                for s in r["spans"].get("spans", []):
                    spans[s["name"]].append(s["self_wall_ms"])
            top = sorted(((statistics.median(v), k) for k, v in spans.items()), reverse=True)[:5]
            print("    " + ", ".join(f"{k} {v:.0f} ms" for v, k in top if v >= 5), flush=True)
            rows.append({"scenario": name, "prototype": prototype, "load": os.getloadavg()[0], "delay_ms": args.delay, "question_ms": args.question, "visibility_ms": args.visibility, "records": records})
    write(root / "vcs/home/rules.yml", RULES)
    if args.json:
        kept = json.loads(pathlib.Path(args.json).read_text()) if os.path.exists(args.json) else []
        fresh = {(r["scenario"], r["prototype"]) for r in rows}
        pathlib.Path(args.json).write_text(json.dumps([r for r in kept if (r["scenario"], r["prototype"]) not in fresh] + rows))


def refused(args):
    """Raise a task whose board answers nothing but 502, today and finished later, and print what
    the command said, what was kept, and what the next `report` and `show` say of it."""
    root, host = args.root, json.loads((args.root / "host.json").read_text())
    for prototype in ("today", "once,later"):
        reset(root, "raise-task", prototype)
        script = root / "tmp/refused.sh"
        write(script, f"""{args.binary} human-items raise --input raise.json >receipt.json 2>said.txt; echo "exit $?"
i=0; while [ ! -s runs/human-items/projection-retries.json ] || ! grep -q '"failures":1' runs/human-items/projection-retries.json; do sleep 0.2; i=$((i+1)); [ $i -lt 100 ] || break; done
echo "raise said: $(cut -c1-420 said.txt)"
echo "kept for later: $(cut -c1-420 runs/human-items/finish.log 2>/dev/null)"
id=$(jq -r .item.item.id receipt.json); echo "tracker in the receipt: $(jq -c .item.item.tracker receipt.json)"
echo "failures kept: $(jq -c --arg id "$id" '.tasks[$id] | {{failures, waits: (.due_ms / 1000 - now | round)}}' runs/human-items/projection-retries.json)"
echo "report says of it: $({args.binary} human-items report --all 2>&1 | grep -c -i -E 'board|tracker|projection')" lines about a board
echo "show says of it: $({args.binary} human-items show "$id" 2>&1 | grep -i -E 'board|tracker|projection' | head -3)"
""")
        print(f"== {prototype}")
        done = subprocess.run([args.harness, "run", str(root), "--binary", "/bin/dash", "--host-delay", str(args.delay), "--env", f"ONEPIPELINE_SPIKE={prototype}", "--print", "--", str(script)],
                              env={**os.environ, "HOST_HISTORY_BOARD_REFUSES": "1"}, capture_output=True, text=True)
        print(done.stderr[done.stderr.find("said:"):][:2600])


def recipes(checkout):
    """What a recipe of the orchestrator's `checkout` spends before and beside the engine: each
    asked for the verb's help, which the engine answers at once and nothing else."""
    engine = str(checkout / "node_modules/.bin/onepipeline")
    asked = {"the engine alone": [engine, "reply", "--help"], "just human-items": ["just", "human-items", "--help"], "just channel-reply": ["just", "channel-reply", "--help"],
             "orchestrate's `start`": ["scripts/onepipeline.sh", "start", "--help"], "check-plan's `plan check`": ["scripts/plan-store.sh", "scripts/onepipeline.sh", "plan", "check", "--help"]}
    print(f"load {os.getloadavg()[0]:.1f}, 5 of each")
    for name, words in asked.items():
        took = []
        for _ in range(5):
            began = time.monotonic()
            done = subprocess.run(words, cwd=checkout, stdin=subprocess.DEVNULL, capture_output=True)
            took.append(time.monotonic() - began)
            if done.returncode:
                sys.exit(f"{name} failed: {done.stderr[-300:]}")
        print(f"  {name:28} median {statistics.median(took):.3f} s, slowest {max(took):.3f}")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("verb", choices=["prepare", "measure", "reset", "recipes", "refused"])
    ap.add_argument("root", type=lambda p: pathlib.Path(p).resolve())
    ap.add_argument("--harness")
    ap.add_argument("--binary", default="onepipeline")
    ap.add_argument("--delay", type=int, default=600, help="milliseconds of one read, as github.py measured it")
    ap.add_argument("--question", type=int, default=740, help="and of one question about eight repositories")
    ap.add_argument("--visibility", type=int, default=600, help="and of one asking their visibility alone")
    ap.add_argument("--repeat", type=int, default=5)
    ap.add_argument("--only")
    ap.add_argument("--prototype", default="today")
    ap.add_argument("--json")
    args = ap.parse_args()
    args.binary = os.path.realpath(shutil.which(args.binary) or args.binary)
    if args.verb == "prepare":
        prepare(args.root, args.binary)
    elif args.verb == "refused":
        refused(args)
    elif args.verb == "recipes":
        recipes(args.root)
    elif args.verb == "reset":
        reset(args.root, args.only, args.prototype)
    else:
        measure(args)
