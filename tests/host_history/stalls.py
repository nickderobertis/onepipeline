#!/usr/bin/env python3
"""Were the longest readings of the stack's quick commands the command, or the host? Aggregates alone.

`just host-past-stalls [--over SECONDS]`: every call in this host's Claude transcripts that ran
one of the named commands alone and took that long, beside what unrelated trivial calls (a file
read, `ls`, `git status`) did in the same seconds. Trivial calls stalled as long: the host did.
Others began and ended in under three seconds throughout: only the command did. And beside the
longest silence of everything this host records: run journals, onevcs streams and transcripts
together. A silence as long as the reading is the machine stopped, whichever command was open.
"""
import bisect, datetime, glob, json, multiprocessing, os, re, sys

NAMED = re.compile(r"\bjust (unfinished|channel-next|unwatched|unpublished|status|results|goals|runs)\b|onepipeline (next|unwatched|unpublished|status|results|runs|goals)\b")
# What may stand beside it and take no time worth counting: a `cd`, and a pipe into a text filter.
BESIDE = re.compile(  # noqa: E501
    r"cd [^&;|\n]+&& |2>&1|2>/dev/null|\|\s*(head|tail|cat|grep|sed|cut|wc|jq|python3 -c)\b[^|]*|^\s*(\. |source |export |[A-Za-z_]+=|echo )[^;&|\n]*[;\n]|[;\n]\s*(echo|tail|cut|head)\b[^;&|\n]*")
SHARED = re.compile(r"sleep|\bwatch\b|\bwait\b|until|while|timeout|&|;|\||\n")
TRIVIAL = re.compile(r"\s*(git (status|log|diff|show)|ls|cat|sed|grep|rg|head|tail|wc|echo)\b[^|;&]*$")

def seconds(stamp):
    return datetime.datetime.fromisoformat(stamp.replace("Z", "+00:00")).timestamp()

def calls(file):
    asked, made = {}, []
    for line in open(file, errors="replace"):
        if '"tool_use' not in line and '"tool_result' not in line:
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        message = record.get("message")
        content = message.get("content") if isinstance(message, dict) else None
        if not isinstance(content, list) or "timestamp" not in record:
            continue
        for part in content:
            if not isinstance(part, dict):
                continue
            if part.get("type") == "tool_use" and part.get("name") in ("Bash", "Read", "Grep", "Edit", "Write"):
                command = (part.get("input") or {}).get("command", "") if part["name"] == "Bash" else ""
                named = NAMED.search(command)
                kind = "trivial" if part["name"] != "Bash" or TRIVIAL.match(command) else "other"
                if named and not SHARED.search(BESIDE.sub("", command)):
                    kind = named[1] or named[2]
                asked[part["id"]] = (seconds(record["timestamp"]), kind)
            elif part.get("type") == "tool_result" and part.get("tool_use_id") in asked:
                began, kind = asked.pop(part["tool_use_id"])
                made.append((began, seconds(record["timestamp"]), kind))
    return made

STAMP = re.compile(rb'"(?:ts|timestamp)":\s*"(\d{4}-\d\d-\d\dT[\d:.]+)Z"')
def instants(asked):
    file, windows = asked
    if os.path.getmtime(file) < windows[0][0]:
        return []
    found = {seconds(stamp.decode() + "Z") for stamp in STAMP.findall(open(file, "rb").read())}
    return [at for at in found if any(began <= at <= ended for began, ended in windows)]

if __name__ == "__main__":
    over = float(sys.argv[sys.argv.index("--over") + 1]) if "--over" in sys.argv else 45
    homes = glob.glob(os.path.expanduser("~/.claude*/projects"))
    files = sorted({os.path.realpath(file) for home in homes for file in glob.glob(home + "/**/*.jsonl", recursive=True)})
    with multiprocessing.get_context("fork").Pool(6) as pool:
        every = sorted({call for made in pool.imap_unordered(calls, files, chunksize=50) for call in made})
    slow = [call for call in every if call[2] not in ("trivial", "other") and call[1] - call[0] >= over]
    slow = sorted(set(slow), key=lambda call: call[0] - call[1])[:25]
    windows = sorted((began - 120, ended + 120) for began, ended, _ in slow)
    runs = os.environ.get("ONEPIPELINE_RUNS_DIR", "runs")
    journals = glob.glob(runs + "/*/events.jsonl") + glob.glob(os.path.expanduser("~/.onevcs/streams/*.ndjson"))
    with multiprocessing.get_context("fork").Pool(6) as pool:
        moments = sorted({at for some in pool.imap_unordered(instants, [(file, windows) for file in files + journals], chunksize=50) for at in some})
    print(f"{len(files)} transcripts, {len(every)} calls, {len(slow)} longest readings of {over:.0f} s or more")
    print("when | command | seconds | trivial calls overlapping | of them over 20 s | other calls begun and ended inside in under 3 s | records inside | longest silence of the host in it, s")
    for began, ended, kind in slow:
        beside = [call for call in every if call[0] < ended and call[1] > began and call != (began, ended, kind)]
        trivial = [call for call in beside if call[2] == "trivial"]
        stalled = sum(call[1] - call[0] > 20 for call in trivial)
        quick = sum(call[0] >= began and call[1] <= ended and call[1] - call[0] < 3 for call in beside)
        inside = [began, *moments[bisect.bisect_right(moments, began):bisect.bisect_left(moments, ended)], ended]
        silence = max(later - earlier for earlier, later in zip(inside, inside[1:]))
        print(f"{datetime.datetime.fromtimestamp(began):%Y-%m-%d %H:%M} | {kind} | {ended - began:.0f} | {len(trivial)} | {stalled} | {quick} | {len(inside) - 2} | {silence:.0f}")
