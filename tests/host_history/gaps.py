#!/usr/bin/env python3
"""What a driver does between one graph's end and the next one's start, and between a run's
last settlement and its driver's exit, from this host's run journals. Aggregates alone.

`python3 tests/host_history/gaps.py [--since DATE]`: each gap is split at the records inside
it, and each piece is named by the two kinds it lies between.
"""
import collections, glob, json, os, sys
from stalls import seconds

QUIET = {"turn-activity", "member-heartbeat"}
def quantile(values, at):
    return sorted(values)[min(len(values) - 1, int(len(values) * at))]

since = seconds((sys.argv[sys.argv.index("--since") + 1] if "--since" in sys.argv else "2026-12-13") + "T00:00:00Z")
wholes, pieces, runs = collections.defaultdict(list), collections.defaultdict(lambda: collections.defaultdict(list)), 0
for file in glob.glob(os.environ.get("ONEPIPELINE_RUNS_DIR", "runs") + "/*/events.jsonl"):
    records = []
    for line in open(file, errors="replace"):
        if any(f'"kind":"{kind}"' in line for kind in QUIET):
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if "ts" in record and seconds(record["ts"]) >= since:
            records.append((seconds(record["ts"]), record["kind"], (record.get("labels") or {}).get("node")))
    records.sort(key=lambda record: record[0])
    runs += bool(records)
    def split(name, inside):
        wholes[name].append(inside[-1][0] - inside[0][0])
        for (a, was, _), (b, now, _) in zip(inside, inside[1:]):
            pieces[name][f"{was} > {now}"].append(b - a)
    by_node = collections.defaultdict(list)
    for record in records:
        if record[2]:
            by_node[record[2]].append(record)
    for mine in by_node.values():
        ended = None
        for at, (_, kind, _) in enumerate(mine):
            if kind == "graph-settled":
                ended = at
            elif kind == "graph-started" and ended is not None:
                if not any(k in ("node-dispatched", "node-settled", "gate-run", "change-check") for _, k, _ in mine[ended:at]):
                    split("graph end to next graph start", mine[ended:at + 1])
                ended = None
    settled = None
    for at, (_, kind, _) in enumerate(records):
        if kind == "node-settled":
            settled = at
        elif kind == "driver-exited" and settled is not None:
            split("last settlement to driver exit", records[settled:at + 1])
            settled = None
print(f"{runs} runs since {sys.argv[-1] if '--since' in sys.argv else '2026-12-13'}")
for name, values in wholes.items():
    print(f"{name}: n {len(values)}, p50 {quantile(values, .5):.2f} s, p90 {quantile(values, .9):.2f} s, slowest {max(values):.1f} s, total {sum(values) / 3600:.2f} h")
    for piece, spent in sorted(pieces[name].items(), key=lambda item: -sum(item[1]))[:7]:
        print(f"  {100 * sum(spent) / sum(values):5.1f}%  n {len(spent):5}  p50 {quantile(spent, .5):6.2f}  p90 {quantile(spent, .9):7.2f}  {piece}")
