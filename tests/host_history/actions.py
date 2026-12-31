"""What a person sits and waits for: each command a person acts with, today and prototyped.

    actions.py prepare ROOT            add the plan, the board, the items and the waits to a generated host
    actions.py measure ROOT --harness BIN --binary BIN --delay MS [--repeat N] [--only NAME] [--json FILE]

Every scenario puts back what it changed ahead of each pass. `--delay` is the host's median answer
as `github.py` measured it. The prototype is the same binary under `ONEPIPELINE_SPIKE`.
"""
import argparse, collections, json, os, pathlib, shutil, statistics, subprocess, sys, time

here = pathlib.Path(__file__).resolve().parent
TOKEN = "HOST_HISTORY_BOARD_TOKEN"
REPOSITORIES = 8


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
    # A pass is due where a scenario says so, and nowhere else.
    env["ONEPIPELINE_HUMAN_ITEM_RECOVERY_SECONDS"] = "999999999"
    (root / "host.json").write_text(json.dumps(host, indent=1))
    plan(root, "gated", "### Merge-path-verified\n\n" + GATED, False)
    plan(root, "parked", "- Step {at} is done.\n", True)
    write(root / "vcs/home/rules.yml", "version: 1\nrules: []\ndefault: {publication: change-auto, approvals: none}\n")
    write(root / "xdg/onepipeline/config.yaml", "human_items:\n  enabled: true\n  task_source: people\n")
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
    # The items: raised by the engine over an empty runs root, then moved beside the runs.
    apart, seeds = root / "items-made", root / "tmp/items"
    shutil.rmtree(apart, ignore_errors=True)
    calm = {**env, "ONEPIPELINE_RUNS_DIR": str(apart), "ONEPIPELINE_CONFIG": str(root / "calm.yaml")}
    write(root / "calm.yaml", "human_items:\n  enabled: true\n")
    check = lambda seconds: {"when": "check", "command": ["sh", "-c", f"sleep {seconds}; echo '{{\"expired\": false}}'"], "cwd": str(root), "interval_seconds": 3600, "timeout_seconds": 60}
    made = [item(f"task-{n}", "task") for n in range(75)] + [item(f"question-{n}", "question", choices=[{"id": i, "title": i, "description": i} for i in ("yes", "no")]) for n in range(30)]
    made[0]["expiry"] = [check(1.0)]
    for n, one in enumerate(made):
        write(seeds / f"{n}.json", json.dumps(one))
        done = subprocess.run([binary, "human-items", "raise", "--input", str(seeds / f"{n}.json")], env=calm, cwd=root, capture_output=True, text=True)
        if done.returncode:
            sys.exit("an item was not raised: " + done.stderr[:800])
        if one["dedup_key"] == "question-0":
            write(root / "question", json.loads(done.stdout)["item"]["item"]["id"])
    shutil.rmtree(root / "runs/human-items", ignore_errors=True)
    shutil.copytree(apart / "human-items", root / "runs/human-items")
    # One read runs the check and folds every run, so what a scenario waits for is what it adds.
    subprocess.run([binary, "human-items", "report"], env={**env, "ONEPIPELINE_CONFIG": str(root / "calm.yaml")}, cwd=root, stdout=subprocess.DEVNULL, check=True)
    shutil.rmtree(root / "items-seed", ignore_errors=True)
    shutil.copytree(root / "runs/human-items", root / "items-seed")
    print("prepared:", len(made), "open items")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("verb", choices=["prepare", "measure"])
    ap.add_argument("root", type=lambda p: pathlib.Path(p).resolve())
    ap.add_argument("--harness")
    ap.add_argument("--binary", default="onepipeline")
    ap.add_argument("--delay", type=int, default=560)
    ap.add_argument("--repeat", type=int, default=5)
    ap.add_argument("--only")
    ap.add_argument("--json")
    args = ap.parse_args()
    args.binary = os.path.realpath(shutil.which(args.binary) or args.binary)
    if args.verb == "prepare":
        prepare(args.root, args.binary)
