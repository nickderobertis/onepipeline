#!/usr/bin/env python3
"""Where a host's past time went, from its own Claude transcripts and onepipeline run journals.

    past.py --names FILE [--transcripts DIR]... [--runs DIR]... [--since ISO] [--until ISO]
            [--jobs N] [--json]

It reads every `*.jsonl` under each --transcripts directory and every `*/events.jsonl` under each
--runs root, writes nothing, and prints aggregates alone: counts and durations under the names
FILE gives and the fixed words here, so nothing a record holds can reach the output. FILE is JSON:

    {"commands": {"runs": ["just runs", "onepipeline runs"]},
     "waits":    {"watch": ["just watch"]},
     "models":   {"review": ["just review-plan"]},
     "checks":   {"gate": ["just gate"]},
     "sleeps":   ["sleep"], "ignored": ["cd", "tail"], "wrappers": {"timeout": 1, "nohup": 0}}

Each name lists the words a command line begins with, options left out and a program by its file
name; the longest that fits wins. `commands` are what is ranked. `waits` wait on purpose, `models`
for a model or a merge path, `checks` are a repository's own. `sleeps` take their first argument
in seconds, `ignored` are the programs beside a command that cost nothing worth naming, and
`wrappers` start the command after them, having taken that many words of their own.

A shell call that ran one command is that command's time. One that ran a command beside something
else is **unresolved**, because no timestamp inside a call says which part was which; only a
literal sleep, which its text proves ran for as long as it says, is taken off it.

Exit status: 0 for a report, 2 for a call or a names file it refuses.
"""
import argparse
import collections
import datetime
import hashlib
import json
import multiprocessing
import pathlib
import re
import sys

KINDS = {"commands": "command", "waits": "wait", "models": "model", "checks": "check"}
UNITS = {"": 1, "s": 1, "m": 60, "h": 3600}


def instant(text):
    return datetime.datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


class Names:
    """What the caller's file says each command line is."""

    def __init__(self, given):
        known = {*KINDS, "sleeps", "ignored", "wrappers"}
        if not isinstance(given, dict) or set(given) - known:
            raise ValueError("it holds " + ", ".join(sorted(known)) + " and nothing else")
        self.sleeps = self.words(given.get("sleeps", []))
        self.ignored = self.words(given.get("ignored", []))
        self.wrappers = given.get("wrappers", {})
        if not isinstance(self.wrappers, dict) or not all(
            isinstance(own, int) and own >= 0 for own in self.wrappers.values()
        ):
            raise ValueError("wrappers give how many words each takes of its own")
        self.lines = {}
        for group, kind in KINDS.items():
            names = given.get(group, {})
            if not isinstance(names, dict):
                raise ValueError(f"{group} give each name the command lines it stands for")
            for name, lines in names.items():
                for line in self.words(lines):
                    if self.lines.setdefault(tuple(line.split()), (kind, name)) != (kind, name):
                        raise ValueError(f"{line!r} is given two names")

    @staticmethod
    def words(given):
        if not isinstance(given, list) or not all(isinstance(w, str) and w.split() for w in given):
            raise ValueError("a command line is words, in a list")
        return given

    def of(self, words):
        """(kind, name) of one simple command's words."""
        words = [words[0].rsplit("/", 1)[-1], *(w for w in words[1:] if not w.startswith("-"))]
        for length in range(len(words), 0, -1):
            if tuple(words[:length]) in self.lines:
                return self.lines[tuple(words[:length])]
        if words[0] in self.sleeps:
            return "sleep", None
        return ("ignored" if words[0] in self.ignored else "other"), None


HEREDOC = re.compile(r"<<-?\s*(['\"]?)(\w+)\1(.*?)\n[ \t]*\2(?=\n|$|\))", re.S)
SUBSTITUTION = re.compile(r"\$\(([^()]*)\)")
SEPARATOR = re.compile(r"(\n|;;?|&&|\|\||\||&(?![>\d]))")
KEYWORDS = {"if", "then", "else", "elif", "do", "while", "until", "time", "!", "{", "(", "exec"}
CLOSING = {"fi", "done", "esac", "}", ")"}
CONTROL = re.compile(r"\b(while|until|for|if|case|function|exit|return|trap|wait|kill)\b|\(\s*\)|\|\|"
                     r"|(?<![&>])&(?![&>\d])|\bset\s+-\w*e")


def simple(text):
    """A script's text with its here-documents emptied, its quotes neutral, its comments gone and
    its substitutions, which run too, beside the rest."""
    def quoted(match):
        inside = match[1]
        ran = SUBSTITUTION.findall(inside)
        if ran:
            return "Q ; " + " ; ".join(ran) + " ;"
        return inside if re.fullmatch(r"[\w./${}:-]+", inside) else "Q"

    text = HEREDOC.sub(lambda m: m[3].split("\n")[0], text).replace("\\\n", " ")
    text = re.sub(r"'[^']*'", "Q", text)
    text = re.sub(r'"((?:[^"\\]|\\.)*)"', quoted, text, flags=re.S)
    text = re.sub(r"(^|\s)#[^\n]*", r"\1", text)
    return re.sub(r"\$\(|`", " ; ", text)


def programs(text, names):
    """(kind, name) of each simple command of a script, and the words of each."""
    found = []
    for segment in SEPARATOR.split(text)[::2]:
        words = segment.replace("(", " ( ").replace(")", " ) ").split()
        while words:
            if words[0] in KEYWORDS or re.match(r"[A-Za-z_]\w*\+?=", words[0]):
                words = words[1:]
            elif words[0].rsplit("/", 1)[-1] in names.wrappers:
                own = names.wrappers[words[0].rsplit("/", 1)[-1]]
                words = words[1:]
                while words and (own or words[0].startswith("-")):
                    own -= not words[0].startswith("-")
                    words = words[1:]
            else:
                break
        words = [word for word in words if word not in ("(", ")")]
        if words and words[0] not in CLOSING | {"for", "case", "function", "in", "Q"}:
            found.append((*names.of(words), words))
    return found


def slept(text, names):
    """The seconds of a script's sleeps where its text proves each ran to its end, one after
    another, whatever came before it; None where it does not."""
    if CONTROL.search(text):
        return None
    pieces, total = SEPARATOR.split(text) + [""], 0.0
    for at in range(0, len(pieces) - 1, 2):
        words = pieces[at].split()
        if not any(word.rsplit("/", 1)[-1] in names.sleeps for word in words):
            continue
        length = re.fullmatch(r"(\d+(?:\.\d+)?)([smh]?)", words[1]) if len(words) == 2 else None
        if not length or pieces[at - 1 if at else -1] in ("&&", "|") or pieces[at + 1] == "|":
            return None
        total += float(length[1]) * UNITS[length[2]]
    return total


def shell(text, took, names):
    """What one shell call's seconds were: [(bucket, name, seconds)]."""
    text = simple(text)
    ran = [(kind, name) for kind, name, _ in programs(text, names) if kind != "ignored"]
    beside = {one for one in ran if one[0] != "sleep"}
    repeated = re.search(r"\b(while|until|for)\b", text) is not None
    if not ran:
        return [("ignored", None, took)]
    if not beside:
        return [("wait", None, took)]
    if len(beside) == 1 and not repeated and (len(ran) == 1 or beside == set(ran)):
        return [(*beside.pop(), took)]
    held = None if repeated else slept(text, names)
    if held and held <= took and len(beside) == 1:
        return [("wait", None, held), (*beside.pop(), took - held)]
    commands = sorted({name for kind, name in beside if kind == "command"})
    if commands:
        return [("unresolved", tuple(commands), took)]
    kinds = {kind for kind, _ in beside}
    return [(next(kind for kind in ("model", "wait", "check", "other") if kind in kinds), None, took)]


# llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] Claude Code publishes no schema for its
# transcripts, so there is nothing to hold these names to. A shape this no longer knows leaves its calls
# counted as having no recorded end, or the report empty, and never as time under another name.
NOTICE = re.compile(r"<tool-use-id>([\w-]+)</tool-use-id>.{0,2000}?<status>\w+</status>", re.S)
# Claude Code's own tools whose time is not the host's.
TOOLS = {"Agent": "agent", "Task": "agent", "AskUserQuestion": "person", "Monitor": "wait"}


def transcript(job):
    """One transcript's calls and gaps, each under what identifies it, for a resumed session's
    transcript repeats the one it resumed."""
    path, names = job
    out, bad, asked, background, last = {}, 0, {}, {}, None
    try:
        lines = open(path, errors="replace")
    except OSError:
        return None
    with lines:
        for line in lines:
            try:
                record = json.loads(line)
                kind, message = record.get("type"), record.get("message") or {}
                at = instant(record["timestamp"])
                content = message.get("content") or record.get("content")
            except KeyError:
                continue  # a record of something that happened at no instant
            except (ValueError, AttributeError, TypeError):
                bad += 1
                continue
            for ended in NOTICE.findall(content if isinstance(content, str) else ""):
                if ended in background:
                    out[ended] = (*background.pop(ended), at)
            if kind not in ("user", "assistant"):
                continue
            blocks = [b for b in content if isinstance(b, dict)] if isinstance(content, list) else []
            answers = [b for b in blocks if b.get("type") == "tool_result"]
            for block in blocks:
                if block.get("type") == "text" and kind == "user":
                    for ended in NOTICE.findall(block.get("text", "")):
                        if ended in background:
                            out[ended] = (*background.pop(ended), at)
            if last and at >= last and not answers:
                gap = "model" if kind == "assistant" else "person"
                out[str(record.get("uuid"))] = (gap, None, last, at)
            last = at
            for block in blocks:
                if block.get("type") == "tool_use":
                    script = (block.get("input") or {}).get("command")
                    tool = block.get("name")
                    what = ("shell", script) if tool == "Bash" and isinstance(script, str) else (
                        TOOLS.get(tool, "tool"), None)
                    asked[block.get("id")] = (*what, at)
            for block in answers:
                call = asked.pop(block.get("tool_use_id"), None)
                result = record.get("toolUseResult")
                if call and isinstance(result, dict) and result.get("backgroundTaskId"):
                    background[block["tool_use_id"]] = call
                elif call:
                    out[block["tool_use_id"]] = (*call, at)
    found = {}
    for key, (kind, script, began, ended) in out.items():
        took = ended - began
        parts = shell(script, took, names) if kind == "shell" else [(kind, None, took)]
        found[hashlib.blake2b(key.encode(), digest_size=8).digest()] = (began, parts)
    return found, bad, len(asked) + len(background)


# llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
# What passes between two records of one node with the engine, or a library under it, at work.
STEPS = {
    ("node-ready", "node-dispatched"): "a ready node to its dispatch",
    ("node-dispatched", "session-opened"): "a dispatch to its session",
    ("graph-settled", "graph-started"): "one graph's end to the next one's start",
    ("push", "change-opened"): "a push to its change request",
    ("change-drafted", "change-described"): "a draft to its description",
    ("session-closed", "node-settled"): "a closed session to its node's settlement",
}
STARTS = {start for start, _ in STEPS}
# What a library measured itself, in the payload field and unit it says so. The journey holds each
# kind here and above to its producer's own, and the engine's payloads to its published schemas.
# llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] onevcs publishes no schema for its
# payloads and writes these fields inline, so nothing can hold them here. A field that is gone leaves
# its row out of the report.
MEASURED = {
    "lock-wait": ("elapsed", 1, "waiting for a lock"),
    "release-probed": ("elapsed_ms", 1000, "asking whether a release is out"),
    "worktree-provisioned": ("duration_ms", 1000, "a worktree's own provisioning"),
}
GATE_SECONDS = "seconds"
# llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]


def journal(job):
    """One run's durations: {number: (began, [(bucket, name, seconds)])}."""
    path, names = job
    out, bad, steps, turns, held, commands = [], 0, {}, {}, {}, {}
    settled = None
    try:
        lines = open(path, errors="replace")
    except OSError:
        return None
    with lines:
        for line in lines:
            if '"kind":"turn-activity"' in line or '"kind":"member-heartbeat"' in line:
                continue
            try:
                record = json.loads(line)
                at, kind = instant(record["ts"]), record["kind"]
                labels, payload = record.get("labels") or {}, record.get("payload") or {}
                node, turn = labels.get("node"), (labels.get("node"), labels.get("member"))
                if kind in MEASURED and payload.get(MEASURED[kind][0]) is not None:
                    field, unit, label = MEASURED[kind]
                    took = payload[field] / unit
                    out.append((at - took, "engine", label, took))
                elif kind == "pool-maintenance" and payload.get("started_at"):
                    began = instant(payload["started_at"])
                    out.append((began, "engine", "a maintenance sweep", at - began))
                elif kind == "gate-run" and payload.get(GATE_SECONDS) is not None:
                    took = payload[GATE_SECONDS]
                    out.append((at - took, "check", None, took))
                elif kind == "turn-started":
                    steps.pop(node, None)  # the time since was a model's, and no step's
                    turns[turn] = instant(payload["started_at"]) if payload.get("started_at") else at
                elif kind in ("turn-completed", "member-settled") and turn in turns:
                    began = turns.pop(turn)
                    out.append((began, "model", None, at - began))
                elif kind == "command-started":
                    argv = [word for word in payload.get("command") or [] if word] or ["?"]
                    commands[node] = (*names.of(argv), at)
                elif kind == "command-exited" and node in commands:
                    what, name, began = commands.pop(node)
                    took = (payload.get("duration_ms") or (at - began) * 1000) / 1000
                    out.append((began, "other" if what in ("ignored", "sleep") else what, name, took))
                elif kind == "node-held":
                    held.setdefault(node, at)
                    steps.pop(node, None)
                elif kind == "driver-exited" and settled:
                    out.append((settled, "engine", "the last settlement to the driver's end", at - settled))
                    settled = None
                if kind in ("node-unheld", "node-dispatched") and node in held:
                    began = held.pop(node)
                    out.append((began, "held", None, at - began))
                if kind == "node-settled":
                    settled = at
                before = steps.get(node)
                if before and (before[0], kind) in STEPS:
                    out.append((before[1], "engine", STEPS[before[0], kind], at - before[1]))
                    del steps[node]
                if kind in STARTS:
                    steps[node] = (kind, at)
            except (ValueError, KeyError, TypeError, AttributeError):
                bad += 1
    return {n: (began, [(what, name, took)]) for n, (began, what, name, took) in enumerate(out)}, bad, 0


TITLES = {
    "command": "Commands, each alone in its call",
    "engine": "Inside runs: the engine and the libraries under it",
}
WAITED = {
    "model": "a model, or what waits for one",
    "wait": "watching, asking or sleeping",
    "person": "a person, or the next prompt",
    "agent": "a subagent's own run",
    "held": "a node held on concurrency, a release or a person",
    "check": "a repository's own checks",
    "other": "other programs",
    "tool": "tools other than the shell",
    "ignored": "the shell's own small programs",
}


class Report:
    """Seconds by bucket and name."""

    def __init__(self):
        self.seen = collections.defaultdict(list)
        self.read = collections.Counter()

    def add(self, answers, since, until):
        known = set()
        for answer in answers:
            self.read["files"] += 1
            if answer is None:
                self.read["unreadable files"] += 1
                continue
            found, bad, unended = answer
            self.read["unreadable records"] += bad
            self.read["calls with no recorded end"] += unended
            for key, (began, parts) in found.items():
                if isinstance(key, bytes) and key in known or not since <= began < until:
                    continue
                known.add(key)
                for what, name, took in parts:
                    self.seen[what, name].append(took)

    @staticmethod
    def figures(values):
        values = sorted(values)
        at = lambda share: round(values[min(len(values) - 1, int(len(values) * share))], 3)
        return {"count": len(values), "seconds": round(sum(values), 3), "p50": at(0.5), "p90": at(0.9), "most": at(1)}

    def document(self):
        out = {"read": dict(self.read), "waited": {}, "unresolved": {"count": 0, "seconds": 0.0, "named": {}}}
        out |= {what: {} for what in TITLES}
        merged = collections.defaultdict(list)
        for (what, name), values in self.seen.items():
            if what in TITLES:
                out[what][name] = self.figures(values)
            elif what == "unresolved":
                whole = out["unresolved"]
                whole["count"] += len(values)
                whole["seconds"] = round(whole["seconds"] + sum(values), 3)
                for one in name:
                    named = whole["named"].setdefault(one, {"count": 0, "seconds": 0.0})
                    named["count"] += len(values)
                    named["seconds"] = round(named["seconds"] + sum(values), 3)
            else:
                merged[what] += values
        out["waited"] = {what: self.figures(values) for what, values in merged.items()}
        return out


def table(title, rows, columns):
    print(f"\n{title}\n")
    print(f"{'':56}" + "".join(f"{column:>12}" for column in columns))
    for name, row in sorted(rows.items(), key=lambda item: -item[1]["seconds"]):
        print(f"{name[:55]:56}" + "".join(f"{row[c]:>12}" for c in columns))


def show(source, document):
    print(f"# {source}: " + ", ".join(f"{n} {what}" for what, n in document["read"].items()))
    columns = ["count", "seconds", "p50", "p90", "most"]
    for what, title in TITLES.items():
        if document[what]:
            table(title, document[what], columns)
    waited = {WAITED[what]: row for what, row in document["waited"].items()}
    table("What else the time was", waited, columns)
    unresolved = document["unresolved"]
    if unresolved["count"]:
        table(f"Unresolved: {unresolved['count']} calls of {unresolved['seconds']} s ran a command beside something else.\n"
              "A call naming two counts under both.", unresolved["named"], ["count", "seconds"])
    print()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--names", required=True, type=pathlib.Path)
    parser.add_argument("--transcripts", action="append", default=[], type=pathlib.Path)
    parser.add_argument("--runs", action="append", default=[], type=pathlib.Path)
    parser.add_argument("--since", type=instant, default=float("-inf"))
    parser.add_argument("--until", type=instant, default=float("inf"))
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--json", action="store_true")
    asked = parser.parse_args()
    try:
        names = Names(json.loads(asked.names.read_text()))
    except (OSError, ValueError) as error:
        parser.error(f"--names: {error}")
    for root in asked.transcripts + asked.runs:
        if not root.is_dir():
            parser.error("a directory to read is not there")
    if not asked.transcripts + asked.runs:
        parser.error("give --transcripts or --runs something to read")
    sources = {
        "transcripts": (transcript, [f for root in asked.transcripts for f in root.rglob("*.jsonl")]),
        "runs": (journal, [f for root in asked.runs for f in root.glob("*/events.jsonl")]),
    }
    document = {}
    with multiprocessing.Pool(asked.jobs) as pool:
        for source, (read, files) in sources.items():
            if files:
                report = Report()
                jobs = [(file, names) for file in sorted({file.resolve() for file in files})]
                report.add(pool.imap_unordered(read, jobs, chunksize=4), asked.since, asked.until)
                document[source] = report.document()
    if asked.json:
        print(json.dumps(document, indent=1))
        return
    for source, found in document.items():
        show(source, found)


if __name__ == "__main__":
    sys.exit(main())
