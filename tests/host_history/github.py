"""GitHub's answer time from this host, over a small number of ordinary reads.

    python3 tests/host_history/github.py [--each N]

Reads only the public one-stack repositories, prints aggregates, and says how many requests it
made. `inner` is what `gh` itself reports the request took; `whole` is the process, which is
what a command that starts `gh` waits.
"""
import json, os, re, statistics, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

EACH = int(sys.argv[sys.argv.index("--each") + 1]) if "--each" in sys.argv else 10
REPOS = ["onepipeline", "onevcs", "onetaskgraph", "oneagentgraph"]
VISIBILITY = "query($o:String!,$n:String!){repository(owner:$o,name:$n){visibility}}"
FACTS = "visibility defaultBranchRef{rules(first:100){nodes{type parameters{...on RequiredStatusChecksParameters{requiredStatusChecks{context}}}}} branchProtectionRule{requiredStatusCheckContexts}}"


def batched(count):
    """The one question a plan over `count` repositories needs, the four repositories in turn."""
    return "query{" + " ".join(f'r{n}: repository(owner: "nickderobertis", name: "{REPOS[n % len(REPOS)]}"){{{FACTS}}}' for n in range(count)) + "}"


KINDS = {
    "repository (REST)": lambda r: [f"repos/nickderobertis/{r}", "--include"],
    "branch rules (REST)": lambda r: [f"repos/nickderobertis/{r}/rules/branches/main"],
    "visibility (GraphQL)": lambda r: ["graphql", "-f", "query=" + VISIBILITY, "-f", "o=nickderobertis", "-f", "n=" + r],
    "8 repositories in one question": lambda r: ["graphql", "-f", "query=" + batched(8)],
    "their visibility alone in one": lambda r: ["graphql", "-f", "query=" + batched(8).replace(FACTS, "visibility")],
}


def ask(args):
    began = time.monotonic()
    done = subprocess.run(["gh", "api", *args], capture_output=True, text=True, env={**os.environ, "GH_DEBUG": "api"})
    whole = time.monotonic() - began
    took = re.findall(r"Request took ([\d.]+)(ms|s|µs)", done.stderr)
    if done.returncode or not took:
        sys.exit("a read failed: exit %d" % done.returncode)
    return whole, sum(float(n) * {"s": 1, "ms": 1e-3, "µs": 1e-6}[unit] for n, unit in took), len(took)


def show(name, values):
    values = sorted(values)
    at = lambda q: values[min(len(values) - 1, int(q * len(values)))]
    print(f"{name:42} load {os.getloadavg()[0]:4.1f}  n {len(values):3}  median {statistics.median(values):.3f}  p90 {at(.9):.3f}  slowest {values[-1]:.3f}")


made, inner, whole = 0, [], []
for kind, args in KINDS.items():
    got = [ask(args(REPOS[n % len(REPOS)])) for n in range(EACH)]
    made += sum(g[2] for g in got)
    whole += [g[0] for g in got]
    inner += [g[1] for g in got]
    show(kind + ", inner", [g[1] for g in got])
show("all, one at a time, inner", inner)
show("all, one at a time, whole", whole)
began = time.monotonic()
with ThreadPoolExecutor(8) as pool:
    got = list(pool.map(ask, [KINDS["repository (REST)"](REPOS[n % 4]) for n in range(8)]))
made += sum(g[2] for g in got)
show("8 side by side, whole", [g[0] for g in got])
print(f"8 side by side ended after {time.monotonic() - began:.3f} s in all")
one = json.loads(subprocess.run(["gh", "api", "graphql", "-f", "query=" + batched(4)], capture_output=True, text=True, check=True).stdout)["data"]
rest = lambda path: json.loads(subprocess.run(["gh", "api", path], capture_output=True, text=True).stdout or "null")
same = 0
for n, name in enumerate(REPOS):
    branch = one[f"r{n}"]["defaultBranchRef"]
    names = lambda lists: sorted(check["context"] for checks in lists if checks for check in checks)
    asked = (one[f"r{n}"]["visibility"].lower(), names(rule["parameters"].get("requiredStatusChecks") for rule in branch["rules"]["nodes"] if rule["parameters"]), sorted((branch["branchProtectionRule"] or {}).get("requiredStatusCheckContexts", [])))
    path = "repos/nickderobertis/" + name
    apart = (rest(path)["visibility"], names((rule.get("parameters") or {}).get("required_status_checks") for rule in rest(path + "/rules/branches/main")), sorted((rest(path + "/branches/main/protection/required_status_checks") or {}).get("contexts", [])))
    same += asked == apart
made += 1 + 3 * len(REPOS)
print(f"the one question said what the three reads said of {same} of {len(REPOS)} repositories")
print(f"requests made: {made}")
