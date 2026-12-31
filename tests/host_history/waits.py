"""Two waits read from this host's own records, as aggregates alone; read only.

    python3 tests/host_history/waits.py [--orchestrator DIR] [--since ISO] [--until ISO]

`answer`: each `human-items answer` a transcript ran alone, split by what its item was: a plain
question, or one whose approval runs an adapter and releases a step into its run. `readjust`: the
longest call, and what the run's own journal, and the sessions it names, recorded while it ran.
"""
import argparse, collections, datetime, glob, json, os, re, statistics

ap = argparse.ArgumentParser()
ap.add_argument("--orchestrator", default="/home/nick.guest/ai-orchestrator")
ap.add_argument("--since", default="2026-12-13T00:00:00")
ap.add_argument("--until", default="2026-12-31T13:30:00")
args = ap.parse_args()
runs = os.path.join(args.orchestrator, "runs")
at = lambda text: datetime.datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()
since, until = (at(t + "+00:00") for t in (args.since, args.until))

kinds = {}
for line in open(os.path.join(runs, "human-items/events.ndjson")):
    item = json.loads(line)["payload"]["item"]
    kinds[item["id"]] = "approval" if item.get("approval") or item.get("approval_action") else "plain " + item["kind"]

ANSWER = re.compile(r"human-items\s+answer\s[^\n]*?(hi-[0-9a-f]+)")
# What may stand beside a command without taking time a person would notice.
BESIDE = re.compile(r"^\(?\s*(?:cd|set|\.|source|export|echo|tail|head|jq|cat|grep|sed|cut|true|date)\b|^[A-Z_]+=\S*$|^\)?$")


def sole(command):
    """Whether `command` runs one `human-items answer` and nothing else that takes time."""
    bare = re.sub(r"'[^']*'|\"(?:[^\"\\]|\\.)*\"", "Q", command, flags=re.S)
    parts = [part.strip() for part in re.split(r"[;|&\n]+", re.sub(r"\d?>&\d|&>", "", bare))]
    return "<<" not in bare and sum("human-items answer" in part for part in parts) == 1 and all("human-items answer" in part or BESIDE.search(part) for part in parts)


READJUST = re.compile(r"(?:just readjust-stack|onepipeline(?:\.sh)? readjust)\s+(\S+)")
answers, readjusts = collections.defaultdict(list), []
for path in glob.glob(os.path.expanduser("~/.claude*/projects/*/*.jsonl")):
    asked = {}
    with open(path, errors="replace") as lines:
        for line in lines:
            if "human-items answer" in line or "readjust" in line or asked:
                try:
                    record = json.loads(line)
                except ValueError:
                    continue
                if "timestamp" not in record:
                    continue
                content = (record.get("message") or {}).get("content")
                for part in content if isinstance(content, list) else []:
                    if part.get("type") == "tool_use" and isinstance((part.get("input") or {}).get("command"), str):
                        command = part["input"]["command"]
                        if (m := ANSWER.search(command)) and sole(command):
                            asked[part["id"]] = ("answer", m[1], record["timestamp"])
                        elif m := READJUST.search(command):
                            asked[part["id"]] = ("readjust", m[1], record["timestamp"])
                    elif part.get("type") == "tool_result" and part.get("tool_use_id") in asked:
                        what, name, began = asked.pop(part["tool_use_id"])
                        a, b = at(began), at(record["timestamp"])
                        if since <= a < until:
                            if what == "answer":
                                answers[kinds.get(name, "unknown")].append(b - a)
                            else:
                                readjusts.append((b - a, a, b, name))

print("answer, run alone, by what its item was:")
for kind, seconds in sorted(answers.items()):
    seconds.sort()
    print(f"  {kind:16} n {len(seconds):3}  median {statistics.median(seconds):6.2f}  p90 {seconds[min(len(seconds) - 1, int(.9 * len(seconds)))]:6.2f}  slowest {seconds[-1]:7.2f}")

print("readjust calls:", len(readjusts), [round(r[0], 1) for r in sorted(readjusts, reverse=True)][:8])
for took, a, b, name in sorted(readjusts, reverse=True)[:3]:
    print(f"one took {took:.0f} s:")
    journal = os.path.join(runs, name.strip("'\""), "events.jsonl")
    if not os.path.exists(journal):
        print("  its run is not on this host by that name")
        continue
    inside, sessions = [], set()
    for line in open(journal):
        record = json.loads(line)
        moment = at(record["ts"])
        if a - 1 <= moment <= b + 1:
            inside.append((moment, record["source"], record["kind"], (record.get("labels") or {}).get("node")))
            if session := (record.get("labels") or {}).get("session"):
                sessions.add(session)
    # What onevcs wrote in the same minutes on the streams of the sessions the run opened.
    opened = {json.loads(line)["labels"].get("session") for line in open(journal) if '"session-opened"' in line}
    for session in opened - {None}:
        stream = os.path.expanduser(f"~/.onevcs/streams/{session}.ndjson")
        for line in open(stream) if os.path.exists(stream) else []:
            record = json.loads(line)
            if a - 1 <= at(record["ts"]) <= b + 1:
                inside.append((at(record["ts"]), "stream", record["kind"], session))
    inside.sort(key=lambda one: one[0])
    nodes = {}
    for moment, source, kind, node in inside:
        nodes.setdefault(node, f"subject {len(nodes)}")
    # How much of the call at least one agent turn was open for, and what the rest went to.
    turning, open_turns, since_open, rest, last, last_kind = 0.0, {}, None, collections.Counter(), a, None
    for moment, source, kind, node in inside + [(b, "", "the command ended", None)]:
        moment = min(max(moment, a), b)
        if open_turns:
            turning += moment - last
        else:
            rest[f"until {source} {kind}".replace("  ", " ")] += moment - last
        last = moment
        if kind == "turn-started":
            open_turns[node] = True
        elif kind in ("turn-completed", "member-settled", "fallback-advanced", "graph-completed", "graph-settled"):
            open_turns.pop(node, None)
    print(f"  {turning:.0f} s with an agent's turn open, {took - turning:.0f} s without; the most of those:", {k: round(v, 1) for k, v in rest.most_common(6)})
    print("  records by kind:", dict(collections.Counter(f"{s} {k}" for _, s, k, _ in inside).most_common(14)))
