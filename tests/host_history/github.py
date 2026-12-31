"""GitHub's answer time from this host, over a small number of ordinary reads.

    python3 tests/host_history/github.py [--each N]

Reads only the public one-stack repositories, prints aggregates, and says how many requests it
made. `inner` is what `gh` itself reports the request took; `whole` is the process, which is
what a command that starts `gh` waits.
"""
import re, statistics, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

EACH = int(sys.argv[sys.argv.index("--each") + 1]) if "--each" in sys.argv else 10
REPOS = ["onepipeline", "onevcs", "onetaskgraph", "oneagentgraph"]
VISIBILITY = "query($o:String!,$n:String!){repository(owner:$o,name:$n){visibility}}"
KINDS = {
    "repository (REST)": lambda r: [f"repos/nickderobertis/{r}", "--include"],
    "branch rules (REST)": lambda r: [f"repos/nickderobertis/{r}/rules/branches/main"],
    "visibility (GraphQL)": lambda r: ["graphql", "-f", "query=" + VISIBILITY, "-f", "o=nickderobertis", "-f", "n=" + r],
}


def ask(args):
    began = time.monotonic()
    done = subprocess.run(["gh", "api", *args], capture_output=True, text=True, env={**__import__("os").environ, "GH_DEBUG": "api"})
    whole = time.monotonic() - began
    took = re.findall(r"Request took ([\d.]+)(ms|s|µs)", done.stderr)
    if done.returncode or not took:
        sys.exit("a read failed: exit %d" % done.returncode)
    return whole, sum(float(n) * {"s": 1, "ms": 1e-3, "µs": 1e-6}[unit] for n, unit in took), len(took)


def show(name, values):
    values = sorted(values)
    at = lambda q: values[min(len(values) - 1, int(q * len(values)))]
    print(f"{name:42} n {len(values):3}  median {statistics.median(values):.3f}  p90 {at(.9):.3f}  slowest {values[-1]:.3f}")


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
print(f"requests made: {made}")
