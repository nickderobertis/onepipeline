"""What this host's own request log says of the plans board: how long each kind of request took, and
what each real approval of a design asked for, in order. Reads only; prints counts and durations.

    python3 tests/host_history/log.py FIRST-DAY LAST-DAY        e.g. 2026-12-24 2026-12-31
"""
import collections, datetime, glob, gzip, json, os, statistics, sys

first, last = (datetime.date.fromisoformat(day) for day in sys.argv[1:3])
at = lambda record: datetime.datetime.fromisoformat(record["at"].replace("Z", "+00:00")).timestamp()
records, day = [], first
while day <= last:
    for name in glob.glob(os.path.expanduser(f"~/.onevcs/usage/records/{day}/*")):
        for line in (gzip.open if name.endswith("gz") else open)(name, "rt"):
            try:
                record = json.loads(line)
            except ValueError:
                continue
            if record["labels"].get("onetaskgraph.source") == "plans" and record["outcome"] == "answered":
                records.append(record)
    day += datetime.timedelta(1)
kinds = collections.defaultdict(list)
for record in records:
    kinds[record["operation"]].append(record["duration_ms"] / 1000)
for kind, times in sorted(kinds.items(), key=lambda item: -len(item[1]))[:30]:
    print(f"{str(kind)[:66]:66} n {len(times):4}  median {statistics.median(times):.3f}  slowest {max(times):.3f} s")
approvals, before = [], None
for record in sorted((r for r in records if r["labels"].get("onetaskgraph.verb") == "document approval record"), key=at):
    if before is None or at(record) - before > 20:
        approvals.append([])
    before = at(record)
    approvals[-1].append(record)
print(f"{len(approvals)} approvals")
for asked in approvals:
    print(f"  {len(asked)} requests, {sum(r['duration_ms'] for r in asked) / 1000:.1f} s of GitHub's time, the last: {asked[-1]['operation']}")
