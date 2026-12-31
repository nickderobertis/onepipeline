#!/usr/bin/env python3
"""Where this host's past time went in the one stack, read from its own records.

    python3 tests/host_history/past.py [--orchestrator DIR] [--split ISO] [--jobs N] [--json FILE]
    python3 tests/host_history/past.py --examples

Reads, and never writes, four sources: Claude transcripts, onepipeline run directories,
onevcs session streams and oneharness history. Prints aggregates alone: a command is
printed by a recipe or verb name this file knows, and anything it does not know is counted
under a neutral name, so no path, run, branch, repository or person can reach the output.
"""
import argparse, bisect, collections, contextlib, datetime, glob, hashlib, io, json, math, multiprocessing, os, re, subprocess, sys, tempfile, time

HOME = os.path.expanduser("~")
ts = lambda s: datetime.datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()

# ---------------------------------------------------------------- what a command is
# Recipes and verbs that ARE a repository's own checks, whoever runs them.
CHECKS = {"check", "gate", "lint", "lint-llm", "lint-llm-diff", "lint-llm-validate", "test", "test-e2e", "typecheck",
          "format", "format-check", "smoke", "judge-bar", "skilltest", "probe-allowlist", "validate-personas", "upgrade",
          "setup-llmlint", "dag-ui-screens"}
# Commands whose wait is a model's answer or a merge path's checks by design: reported apart.
MODEL_OR_CI = {"plan", "finish-plan", "review-plan", "review-plan-records", "spikes", "refresh-design", "follow-ups",
               "follow-ups-answer-batch", "follow-ups-answer-comments", "follow-ups-handle-comments", "groom", "publish-branch", "integrate", "repo-recover",
               "review-comments", "dispatch", "run-plan", "repo-task", "repo-task-auto", "repo-plan", "next-round", "onevcs publish",
               "onevcs publish-branch", "onevcs integrate", "onevcs recover", "oneharness run", "oneharness chat",
               "oneagentgraph run", "onejudge run", "onejudge judge", "onepipeline plan review", "onefollowup run",
               "onevcs pool maintain", "onebudgetspec check", "onepipeline repo-recover", "onejudge", "onefollowup groom",
               "onepipeline flow", "onepipeline flow run", "onebudgetspec"}
# Commands that wait on purpose: for an event, a person or a server's lifetime.
WAITS = {"watch", "monitor", "human-items watch", "dag-ui", "telemetry-server", "onepipeline ask", "ask-manager",
         "orchestrate (attached)", "onevcs change watch", "onepipeline relay", "onevcs events", "onevcs release wait"}
SAME = {"channel-next": "next", "channel-reply": "reply", "channel-surface": "surface", "check-plan": "plan check",
        "recoverable": "recoverable", "work-status": "work-status", "readjust-stack": "readjust", "repos": "repos"}
TOOLS = ("onepipeline", "onevcs", "onetaskgraph", "oneharness", "oneagentgraph", "onejudge", "onemessagebus", "onefollowup", "onebudgetspec")
# Verbs older releases had, beside those the installed tools' own help names.
RETIRED = {"onepipeline": {"recoverable"}, "onevcs": {"retire-branches"}}
VERBS = {}


def learn(orchestrator):
    """tool → verb → its subcommands, from each installed tool's own `--help`."""
    path = f"{orchestrator}/node_modules/.bin:{orchestrator}/.venv/bin:" + os.environ["PATH"]

    def commands(*argv):
        try:
            text = subprocess.run([*argv, "--help"], capture_output=True, text=True, env={**os.environ, "PATH": path}, timeout=20).stdout
        except (OSError, subprocess.TimeoutExpired):
            return set()
        block = re.search(r"^Commands:\n(.*?)(?:\n\n|\Z)", text, re.M | re.S)
        return set(re.findall(r"^  ([a-z][a-z0-9-]*)(?:\s|$)", block[1], re.M)) - {"help"} if block else set()

    return {tool: {verb: commands(tool, verb) for verb in commands(tool) | RETIRED.get(tool, set())} for tool in TOOLS}


WORD = re.compile(r"^[a-z][a-z0-9-]*$")
FILTERS = {"cd", "echo", ".", "source", "export", "set", "true", ":", "cat", "tail", "head", "grep", "egrep", "rg", "sed",
           "jq", "awk", "cut", "wc", "sort", "uniq", "tr", "tee", "column", "printf", "python3", "python", "rm", "mkdir",
           "mv", "cp", "exit", "ls", "[", "[[", "test", "read", "fi", "done", "esac", "date", "pwd", "false", "unset",
           "xargs", "basename", "dirname", "local", "shift", "return", "break", "continue", "trap", "umask", "touch", "stat", "which", "type",
           "command", "diff", "less", "env", "id", "hostname", "file", "du", "df", "ps", "pgrep", "kill", "chmod", "ln", "find", "node"}
HEREDOC = re.compile(r"<<-?\s*(['\"]?)(\w+)\1(.*?)\n[ \t]*\2(?=\n|$|\))", re.S)
SEP = re.compile(r"\n|;;?|&&|\|\||\||&(?![>\d])")
LEAD = re.compile(r"^\s*(?:(?:[({!]|if|then|else|elif|do|while|until|time|nohup|exec|command|nice(?:\s+-n\s*\d+)?|"
                  r"timeout(?:\s+-\S+(?:\s+\d\w*)?)*\s+\S+|uv\s+run(?:\s+--\S+)*|bunx|npx|sudo|env|[A-Za-z_]\w*\+?=\S*)\s+|[({!])")


def strip(text):
    """The command with here-documents emptied, quotes neutralised and substitutions opened."""
    text = HEREDOC.sub(lambda m: m[3].split("\n")[0], text).replace("\\\n", " ")
    text = re.sub(r"'[^']*'", "Q", text)
    # A double-quoted string still runs the substitutions inside it.
    text = re.sub(r'"((?:[^"\\]|\\.)*)"', lambda m: ("Q" + " ; ".join([""] + re.findall(r"\$\(([^()]*)\)", m[1])) + (" ;" if "$(" in m[1] else "")) if "$(" in m[1] else plain(m[1]), text, flags=re.S)
    text = re.sub(r"(^|\s)#[^\n]*", r"\1", text)
    return re.sub(r"\$\(|`|\)", " ; ", text)


def plain(quoted):
    return quoted if re.fullmatch(r"[\w./${}:-]+", quoted) else "Q"


def key_of(words, recipes, in_orchestrator):
    """The canonical name of one simple command, as (class, key)."""
    program = words[0].split("/")[-1]
    args = [w for w in words[1:] if not w.startswith("-")]
    if program in ("bash", "sh") and args and args[0].endswith(".sh"):
        program, args = args[0].split("/")[-1], args[1:]
    if program == "just":
        if not args or not WORD.match(args[0]):
            return "other", "just"
        name, rest = args[0], args[1:]
        if name in CHECKS or name not in recipes or not in_orchestrator:
            return "target", "a repository's own recipe"
        if name == "human-items":
            return stack(" ".join(["human-items"] + [r for r in rest[:1] if r in VERBS["onepipeline"]["human-items"]]))
        if name == "plans":
            return stack(tool_key("onetaskgraph", rest))
        if name == "orchestrate":
            return stack("orchestrate --detach" if any(w.startswith("--detach") for w in words) else "orchestrate (attached)")
        return stack(SAME.get(name, name))
    if program in ("onepipeline", "onepipeline.sh", "onepipeline-cli"):
        verb = args[0] if args else ""
        if verb == "start":
            return stack("orchestrate --detach" if "--detach" in words else "orchestrate (attached)")
        if verb in ("human-items", "plan"):
            return stack(" ".join([verb] + [w for w in args[1:2] if w in VERBS["onepipeline"][verb]]))
        return stack(verb if verb in VERBS["onepipeline"] and (verb in recipes or verb in ("next", "reply", "surface", "readjust")) else tool_key("onepipeline", args))
    if program in ("onevcs", "onevcs.sh"):
        if args[:1] in (["recoverable"], ["status"]):
            return stack({"recoverable": "recoverable", "status": "work-status"}[args[0]])
        return stack(tool_key("onevcs", args))
    if program in TOOLS:
        return stack(tool_key(program, args))
    if program in ("ask-manager.sh", "$ORCHESTRATOR_ASK_MANAGER", "${ORCHESTRATOR_ASK_MANAGER}"):
        return "wait", "ask-manager"
    if program in ("$ORCHESTRATOR_FOLLOW_UP_DRAFT", "follow-up-draft.sh"):
        return stack("follow-up")
    if program == "gh":
        return ("ci", "gh run watch") if "watch" in args or "--watch" in words else ("gh", "gh (through the onevcs shim)")
    if program == "sleep":
        return "wait", "sleep"
    if program in FILTERS or re.match(r"^[A-Za-z_]\w*=", words[0]) or not re.match(r"^[\w$]", program):
        return "trivial", ""
    if program == "git":
        return "git", "git"
    return "target", "other programs"


def tool_key(tool, args):
    verb = args[0] if args and args[0] in VERBS[tool] else None
    if verb is None:
        return tool + (" (other)" if args else " (options)")
    return " ".join([tool, verb] + [w for w in args[1:2] if w in VERBS[tool][verb]])


def stack(key):
    if key in MODEL_OR_CI:
        return "model-or-ci", key
    if key in WAITS:
        return "wait", key
    return "stack", key


def slept(text):
    """The seconds a call spent in its own `sleep`s where its text proves it: each a literal
    that ran whatever came before it, one after another, once. None where it does not."""
    if re.search(r"\b(while|until|for|if|case|function|exit|return|trap|wait)\b|\(\s*\)|\|\||(?<![&>])&(?![&>\d])|\bset\s+-\w*e|\bkill\b", text):
        return None
    total, before = 0.0, ""
    pieces = re.split(r"(\n|;;?|&&|\|)", text)
    for at in range(0, len(pieces), 2):
        words = pieces[at].split()
        if not words:
            continue
        # A blank segment between two separators, as `;` and a newline make, changes nothing.
        after = pieces[at + 1] if at + 1 < len(pieces) else ""
        if "sleep" in (w.split("/")[-1] for w in words):
            m = re.fullmatch(r"(\d+(?:\.\d+)?|\.\d+)([smh]?)", words[1]) if len(words) == 2 and words[0].split("/")[-1] == "sleep" else None
            if not m or before in ("&&", "|") or after == "|":
                return None
            total += float(m[1]) * {"": 1, "s": 1, "m": 60, "h": 3600}[m[2]]
        before = after
    return total


def classify(command, cwd, recipes):
    """(class, [stack keys], [what else decided the class], looped, provable sleep) of one Bash call."""
    text = strip(command)
    there = "ai-orchestrator" in cwd and "/worktree" not in cwd or re.search(r"cd\s+\S*ai-orchestrator(\s|/?;|$)", text) is not None \
        or re.search(r"just\s+(-f|--justfile|-d)\s+\S*ai-orchestrator", text) is not None
    loop = re.search(r"\b(while|until|for)\b", text) is not None
    found = []
    for segment in SEP.split(text):
        while (m := LEAD.match(segment)) and m.end():
            segment = segment[m.end():]
        words = segment.split()
        if words and words[0] not in ("in", "for", "case", "Q", "done", "fi", "function"):
            found.append(key_of(words, recipes, there))
    kinds = {c for c, _ in found}
    keys = [k for c, k in found if c == "stack"]
    beside = kinds & {"target", "gh", "git", "other"}
    # Only literal sleeps can be taken off a call's duration: a watch, a model or a workflow
    # waits for as long as it waits, and no timestamp inside the call says how long that was.
    held = slept(text) if keys and not loop and {k for c, k in found if c in ("wait", "ci", "model-or-ci")} == {"sleep"} else None
    for c in ("wait", "ci", "model-or-ci"):
        if c in kinds:
            if held is not None:
                return ("mixed" if beside else "stack"), keys, ["sleep"], loop, held
            return c, keys, [k for cc, k in found if cc == c], loop, None
    if keys:
        return ("mixed" if beside else "stack"), keys, [], loop, 0.0
    for c in ("target", "gh", "git", "other"):
        if c in kinds:
            return c, [], [k for cc, k in found if cc == c], loop, None
    return "trivial", [], [], loop, None


# ---------------------------------------------------------------- transcripts
def transcript(job):
    path, recipes, verbs = job
    VERBS.update(verbs)
    calls, gaps, hooks = [], [], []
    bad = 0
    open_, background = {}, {}
    last = None
    try:
        handle = open(path, errors="replace")
    except OSError:
        return None
    first = final = None
    with handle:
        for line in handle:
            head = line[:400]
            if '"type":"api-request' in head or '"type":"data-flow' in head or '"type":"atis' in head:
                continue
            if not ('"tool_use' in line or '"tool_result' in line or '"type":"user"' in line or '"type":"assistant"' in line
                    or "<task-notification>" in line or "stop_hook_summary" in line or '"hookEvent":"SessionStart"' in line):
                continue
            try:
                d = json.loads(line)
                at = ts(d["timestamp"])
            except (ValueError, KeyError, TypeError, AttributeError):
                bad += '"timestamp"' in line and not line.endswith("}\n")
                continue
            first = first or at
            final = at
            kind = d.get("type")
            if kind == "queue-operation" and d.get("operation") == "enqueue" or kind == "user" and "<task-notification>" in line:
                m = re.search(r"<tool-use-id>(\w+)</tool-use-id>.{0,400}?<status>(\w+)</status>", str(d.get("content") or (d.get("message") or {}).get("content")), re.S)
                if m and m[1] in background:
                    t, name, info = background.pop(m[1])
                    calls.append((m[1], t, at - t, name, info, True))
            if kind == "system" and d.get("subtype") == "stop_hook_summary":
                for n, h in enumerate(d.get("hookInfos") or []):
                    c = h.get("command", "")
                    what = ("Stop hook: onepipeline stop-guard" if "stop-guard" in c else "Stop hook: ai-orchestrator script" if "unfinished" in c or "unwatched" in c
                            else "Stop hook: oneharness history record" if "oneharness" in c else None)
                    if what:
                        hooks.append((d.get("uuid", "") + str(n), at, h.get("durationMs", 0) / 1000, what))
                continue
            a = d.get("attachment")
            if isinstance(a, dict) and a.get("hookEvent") == "SessionStart" and "durationMs" in a:
                if "ai-orchestrator" in d.get("cwd", "") or "session-setup.sh" in str(a.get("command")):
                    hooks.append((d.get("uuid", ""), at, a["durationMs"] / 1000, "SessionStart hook"))
                continue
            if kind not in ("user", "assistant"):
                continue
            content = (d.get("message") or {}).get("content")
            blocks = content if isinstance(content, list) else []
            answered = any(isinstance(b, dict) and b.get("type") == "tool_result" for b in blocks)
            if last is not None and at >= last[0]:
                span = "model" if kind == "assistant" else None if answered else "idle"
                if span:
                    gaps.append((d.get("uuid", ""), at - last[0], span))
            last = (at, kind)
            for b in blocks:
                if not isinstance(b, dict):
                    continue
                if b.get("type") == "tool_use":
                    i = b.get("input") or {}
                    name = b.get("name")
                    info = classify(i.get("command", ""), d.get("cwd", ""), recipes) if name == "Bash" else None
                    open_[b["id"]] = (at, name, info)
                elif b.get("type") == "tool_result" and b.get("tool_use_id") in open_:
                    t, name, info = open_.pop(b["tool_use_id"])
                    r = d.get("toolUseResult")
                    if isinstance(r, dict) and r.get("backgroundTaskId"):
                        background[b["tool_use_id"]] = (t, name, info)
                    else:
                        calls.append((b["tool_use_id"], t, at - t, name, info, False))
    digest = lambda s: int.from_bytes(hashlib.blake2b(s.encode(), digest_size=8).digest(), "big")
    return dict(calls=calls, gaps=[(digest(u), g, k) for u, g, k in gaps], hooks=hooks, bad=bad, first=first, last=final,
                never=[(u, i) for u, (_, n, i) in background.items() if n == "Bash"], unanswered=len(open_))


# ---------------------------------------------------------------- run journals
QUIET = {"turn-activity", "member-heartbeat", "remote-calls", "oneharness-session", "change-check", "lock-wait", "lock-acquired",
         "turn-message", "note-shown", "note-admitted", "turn-interrupted", "decision-pending", "decision-cleared", "fallback-advanced",
         "planner-surface-queued", "planner-surfaced", "planner-replied", "judge-decided", "quiet-worker", "edit-committed",
         "command-accepted", "check-failed", "release-probed", "skills-linked", "conversation-compacted", "cron-fired", "cron-reset",
         "scratch-retained", "scratch-removed", "branches-retired", "fetch", "note-withdrawn", "node-checks-read", "criterion-checked",
         "worktree-provisioned", "host-wait", "review-comments-read", "store-request-unanswered", "home-status", "release-observed"}
# A node after one of these is owed nothing by the engine until something else happens to it.
OUTSIDE = {"human-attested", "edit-rejected", "node-ready", "change-retitled", "cross-dag-satisfied", "upstream-modified",
           "release-arrived", "release-adopted", "completion-requested", "release-wait", "node-restack-started", "node-readjusted", "node-landed"}
RESTING = {"edit-rejected", "change-retitled", "node-settled", "node-held", "release-wait", "node-landed", "session-closed", "published", "draft-kept-for-review"}
CI = {"gate-run", "checks-settled", "merge-queued", "merge-completed", "change-merged", "merge-armed", "draft-lifted"}


def command_key(argv, recipes):
    words = [w for w in argv if w]
    if not words:
        return "stack", "command node"
    c, k = key_of(words, recipes, True)
    if c == "target" and words[0].endswith(".sh"):
        return "stack", "command node: an ai-orchestrator script"
    return c, k


def journal(job):
    path, recipes, verbs, turns = job
    VERBS.update(verbs)
    out = collections.defaultdict(list)
    excluded = collections.Counter()
    rows, bad = [], 0
    try:
        with open(path, errors="replace") as handle:
            for line in handle:
                if '"kind":"turn-activity"' in line or '"kind":"member-heartbeat"' in line:
                    continue
                try:
                    d = json.loads(line)
                    rows.append((ts(d["ts"]), d["kind"], (d.get("labels") or {}).get("node") or (d.get("payload") or {}).get("node"), d.get("payload") or {}, d.get("labels") or {}))
                except (ValueError, KeyError, TypeError, AttributeError):
                    bad += 1
    except OSError:
        return None
    if not rows:
        return dict(out={}, excluded={}, bad=bad, events=0, first=None, last=None, sessions=0, dispatches=0)
    rows.sort(key=lambda r: r[0])
    add = lambda key, t, d: out[key].append((t, max(0.0, d)))
    # What a harness turn of this run covered is a model's time, whether or not the journal says so.
    merged = []
    for a, b in sorted(turns):
        if merged and a <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], b)
        else:
            merged.append([a, b])

    def gap_of(a, b, label=None):
        """The seconds of (a, b) no harness turn covers and a driver was attached for."""
        model = sum(max(0, min(b, y) - max(a, x)) for x, y in merged)
        away = sum(max(0, min(b, y) - max(a, x)) for x, y in absent)
        if label:
            excluded["model: harness turns between a run's events"] += model
            excluded["policy: no driver attached"] += away
        return max(0, b - a - model - away)

    absent, gone = [], None
    for t, kind, *_ in rows:
        if kind == "driver-exited":
            gone = t
        elif gone is not None:
            if kind == "driver-adopted":
                absent.append((gone, t))
                gone = None
    restacked = set()
    held, last, turn, commands, guards, hook, fresh = {}, {}, {}, {}, {}, {}, set()
    settled_any = started = adopted = None
    first_dispatch = True
    dispatches = sessions = 0
    exited = None
    for t, kind, node, p, labels in rows:
        # Durations a library measured itself.
        if kind == "lock-wait" and isinstance(p.get("elapsed"), (int, float)):
            add("onevcs lock wait", t, p["elapsed"])
        elif kind in ("worktree-provisioned", "worktree-provision-failed"):
            excluded["target: a worktree's own provisioning hook"] += (p.get("duration_ms") or 0) / 1000
        elif kind == "release-probed" and isinstance(p.get("elapsed_ms"), (int, float)):
            add("release probe", t, p["elapsed_ms"] / 1000)
        elif kind == "pool-maintenance" and p.get("started_at"):
            add("pool maintenance pass", t, t - ts(p["started_at"]))
        elif kind == "run-hook-fired":
            hook[p.get("hook")] = t
        elif kind == "run-hook-finished" and p.get("hook") in hook:
            add("run-end hook", t, t - hook.pop(p["hook"]))
        elif kind == "planner-surface-queued":
            pass
        elif kind == "command-exited" and node in commands:
            c, key, at = commands.pop(node)
            took = (p.get("duration_ms") or (t - at) * 1000) / 1000
            if c == "stack":
                add("command node: " + key, t, took)
            else:
                excluded[{"model-or-ci": "model or checks: a command node that waits on a model or a merge path", "wait": "policy: a command node that waits"}.get(c, "target: a command node running a repository's own command")] += took
            add("command node ended→recorded", t, t - at - took)
        if kind == "run-started":
            started = t
        elif kind == "driver-adopted":
            adopted = t
        elif kind == "driver-exited":
            if settled_any and exited is None:
                add("last settlement→driver exited", t, gap_of(settled_any, t))
            exited = t
        elif kind == "session-opened":
            sessions += 1
        if kind == "node-dispatched":
            dispatches += 1
            if started and first_dispatch and not held:
                add("run started→first dispatch", t, t - started)
            first_dispatch = False
        if kind == "node-settled":
            settled_any = t
        if not node:
            continue
        # Model turns, holds and the merge path's checks are taken out of the gaps.
        key = (node, labels.get("member"))
        if kind == "turn-started":
            begun = ts(p["started_at"]) if p.get("started_at") else t
            before = last.get(node)
            if before and before[1] not in RESTING:
                add(f"{before[1]}→turn-started", t, gap_of(before[0], begun, True))
            turn[key] = begun
            last[node] = (t, "turn-started")
            continue
        if kind == "turn-completed":
            begun = turn.pop(key, None)
            if begun:
                excluded["model: turns inside runs"] += t - begun
            last[node] = (t, "turn-completed" + (" (judge)" if p.get("role") == "user" else ""))
            continue
        if kind == "node-held":
            if last.get(node, (0, ""))[1] != "node-held":
                last[node] = (t, "node-held")
            held.setdefault(node, t)
            continue
        if kind == "node-unheld":
            if node in held:
                excluded["policy: a node held on concurrency, a release or a person"] += t - held.pop(node)
            last[node] = (t, "node-unheld")
            continue
        if kind == "gate-run":
            seconds = p.get("seconds") or 0
            before = last.get(node)
            excluded["target: gates and required checks"] += seconds
            if before and before[1] not in RESTING:
                add(f"{before[1]}→gate-run (outside the gate)", t, gap_of(before[0], t, True) - seconds)
            last[node] = (t, "gate-run")
            continue
        if kind == "command-started":
            commands[node] = (*command_key(p.get("command") or [], recipes), t)
        if kind == "node-restack-started":
            restacked.add(node)
        if kind in QUIET:
            continue
        before = last.get(node)
        if kind == "node-dispatched" and node in held:
            excluded["policy: a node held on concurrency, a release or a person"] += t - held.pop(node)
            before = None
        if before and kind not in ("command-exited",):
            gap = t - before[0]
            if kind in CI or before[1] in CI and kind not in ("session-closed", "node-settled", "node-dispatched"):
                excluded["target: gates and required checks"] += gap
            elif before[1] in RESTING:
                pass
            elif any(k[0] == node for k in turn):
                pass
            elif kind in OUTSIDE or before[1] == "node-unheld" and kind == "node-settled":
                excluded["policy: a node waiting for its manager, a person or an upstream"] += gap
            elif (before[1] in ("session-opened", "branch-preserved") and kind not in ("graph-started", "session-closed", "node-settled")
                  and not (kind == "base-merge" and node in restacked)) or before[1] == "change-drafted" and kind not in ("published", "change-described", "session-closed"):
                # A session an earlier run opened is replayed with its own stamps, so what lies between is that run's work.
                excluded["elsewhere: work another run or a review did on a replayed or drafted branch"] += gap
            elif kind == "push":
                excluded["target: pushes, which run the repository's own pre-push hook"] += gap
            elif kind == "session-opened" and before[1] == "session-opened":
                pass
            else:
                add(f"{before[1]}→{kind}", t, gap_of(before[0], t, True))
        last[node] = (t, kind)
        if kind == "member-settled" or kind == "graph-settled":
            for k in [k for k in turn if k[0] == node]:
                excluded["model: turns inside runs"] += t - turn.pop(k)
    where = os.path.dirname(path)
    try:
        with open(os.path.join(where, "writeback-projections.jsonl")) as handle:
            for line in handle:
                d = json.loads(line)
                if d.get("duration_ms") is not None:
                    add("board write-back", ts(d["at"]), d["duration_ms"] / 1000)
    except (OSError, ValueError, KeyError):
        pass
    try:
        with open(os.path.join(where, "store-operations.jsonl")) as handle:
            launch = [json.loads(line)["at_ms"] / 1000 for line in handle if '"phase":"launch"' in line]
        if len(launch) > 1 and started and launch[-1] - launch[0] < 3600:
            launch = [x for x in launch if x <= started + 60]
            add("launch: plan store reads", launch[0], launch[-1] - launch[0])
            add("launch: first store read→run started", started, started - launch[0])
    except (OSError, ValueError, KeyError, IndexError):
        pass
    return dict(out=dict(out), excluded=dict(excluded), bad=bad, events=len(rows), first=rows[0][0], last=rows[-1][0], sessions=sessions, dispatches=dispatches)


# ---------------------------------------------------------------- onevcs streams and oneharness history
def stream(path):
    out = collections.defaultdict(list)
    bad = 0
    try:
        with open(path, errors="replace") as handle:
            for line in handle:
                if '"kind":"lock-wait"' in line or '"kind":"release-probed"' in line or '"kind":"change-standings-read"' in line or '"kind":"review-comments-read"' in line:
                    try:
                        d = json.loads(line)
                        p = d["payload"]
                        if d["kind"] == "lock-wait":
                            out["onevcs lock wait"].append((ts(d["ts"]), p.get("elapsed") or 0))
                        elif d["kind"] == "release-probed":
                            out["release probe"].append((ts(d["ts"]), (p.get("elapsed_ms") or 0) / 1000))
                    except (ValueError, KeyError, TypeError):
                        bad += 1
    except OSError:
        return None
    return dict(out), bad


def harness(path):
    out = []
    try:
        with open(path, errors="replace") as handle:
            for line in handle:
                if line.startswith('{"type":"run",') or '"type":"run"' in line[:60]:
                    try:
                        d = json.loads(line)
                    except ValueError:
                        continue
                    if d.get("duration_ms") is None or not d.get("started_at"):
                        continue
                    model, tool = d.get("model_ms"), d.get("tool_ms")
                    labels = d.get("labels") or {}
                    out.append((d.get("history_id"), ts(d["started_at"]), d["duration_ms"] / 1000, (model or 0) / 1000, (tool or 0) / 1000,
                                model is not None, d.get("harness") if d.get("harness") in ("codex", "claude-code") else "other", labels.get("onepipeline.run_id"), labels.get("role") if labels.get("role") in ("worker", "agent", "judge", "supervisor", "llmlint") else "other",
                                d.get("project", "").startswith("/tmp/review-plan-item"), d.get("session_id")))
    except OSError:
        return None
    return out


SIZES = ((1e6, "under 1 MB"), (1e7, "1 to 10 MB"), (1e8, "10 to 100 MB"), (9e99, "over 100 MB"))
STAMP = re.compile(r'"timestamp":"([0-9T:.-]+Z)"')


def startup(job):
    """For each codex turn of one rollout, the seconds from its start to codex's first record of it."""
    path, turns = job
    try:
        with open(path, errors="replace") as handle:
            size, marks = 0, []
            for line in handle:
                if m := STAMP.search(line[:200]):
                    marks.append((ts(m[1]), size))
                size += len(line)
            marks.sort()
            stamps, sizes = [t for t, _ in marks], [n for _, n in marks]
    except OSError:
        return None
    out = []
    for began, took, role in turns:
        at = bisect.bisect_left(stamps, began)
        if at < len(stamps) and stamps[at] <= began + took + 1:
            out.append((began, stamps[at] - began, took, role, at > 0, sizes[at]))
    return out


# ---------------------------------------------------------------- the report
def q(values, p):
    v = sorted(values)
    return v[min(len(v) - 1, int(len(v) * p))]


def adoptions(orchestrator):
    """When this host adopted each release of the stack: [(instant, "tool version, …")]."""
    log = subprocess.run(["git", "-C", orchestrator, "log", "--format=@%cI", "-p", "--", "package.json", "pyproject.toml"], capture_output=True, text=True).stdout
    out, at = collections.defaultdict(set), None
    for line in log.split("\n"):
        if re.match(r"@\d{4}-", line):
            at = ts(line[1:])
        elif m := re.match(r'\+\s*"(one\w+)-(?:cli|sdk)(?:": "|==)([\d.]+)"', line):
            out[at].add(f"{m[1]} {m[2]}")
    return sorted((t, ", ".join(sorted(v))) for t, v in out.items())


def moved(rows, when, least=10, factor=2.0):
    """For each cost, the adoption its readings part at best, where their median moved by `factor`.

    Best is the split leaving the least spread of log-seconds on its two sides: which release a
    change arrived with is then read off its notes, not claimed from this."""
    found = []
    for key, v in rows.items():
        v = sorted((t, math.log(max(d, 0.02))) for t, d in v)
        if len(v) < least:
            continue
        ones, twos = [0.0], [0.0]
        for _, d in v:
            ones.append(ones[-1] + d)
            twos.append(twos[-1] + d * d)
        spread = lambda a, b: twos[b] - twos[a] - (ones[b] - ones[a]) ** 2 / (b - a)
        whole, best = spread(0, len(v)) or 1.0, None
        for t, name in when:
            at = bisect.bisect_left(v, (t, -99))
            if at >= 5 and len(v) - at >= 5:
                left = spread(0, at) + spread(at, len(v))
                if best is None or left < best[0]:
                    best = (left, at, t, name)
        if best:
            a, b = (math.exp(q([d for _, d in side], .5)) for side in (v[:best[1]], v[best[1]:]))
            if max(a, b) / min(a, b) >= factor and max(a, b) >= 0.5:
                found.append((sum(math.exp(d) for _, d in v), key, best[1], a, len(v) - best[1], b, best[2], best[3], 1 - best[0] / whole))
    print("\n#### Costs whose median at least doubled or halved, and the adoption on this host their readings part at\n")
    print("| cost | n, p50 before | n, p50 after | adopted | spread explained |\n|---|---|---|---|--:|")
    for _, key, n, a, m, b, t, name, share in sorted(found, reverse=True):
        print(f"| {key} | {n}, {a:.1f} s | {m}, {b:.1f} s | {datetime.datetime.fromtimestamp(t, datetime.timezone.utc):%Y-%m-%d}: {name} | {share:.0%} |")


WHEN = []


def table(title, rows, split, extra=None, least=1, top=60, since=None):
    """`rows`: key → [(when, seconds)]; ranked by total time. `since`: `extra`'s part after the split."""
    print(f"\n### {title}\n")
    print("| cost | n | total h | p50 s | p90 s | max s | before: n / p50 / p90 | after: n / p50 / p90 | after h |" + (" compound h |" if extra else ""))
    print("|---|--:|--:|--:|--:|--:|---|---|--:|" + ("--:|" if extra else ""))
    total = lambda k: sum(d for _, d in rows.get(k, [])) + (extra or {}).get(k, 0)
    keys = sorted(set(rows) | set(extra or {}), key=lambda k: -total(k))
    shown = 0
    for k in keys:
        v = rows.get(k, [])
        if len(v) < least or shown >= top:
            continue
        shown += 1
        d = [x for _, x in v]
        a, b = [x for t, x in v if t < split], [x for t, x in v if t >= split]
        cell = lambda x: f"{len(x)} / {q(x, .5):.1f} / {q(x, .9):.1f}" if x else "–"
        print(f"| {k} | {len(v)} | {total(k) / 3600:.2f} | {q(d, .5):.2f} | {q(d, .9):.2f} | {max(d):.1f} | {cell(a)} | {cell(b)} | {(sum(b) + (since or {}).get(k, 0)) / 3600:.2f} |"
              + (f" {(extra or {}).get(k, 0) / 3600:.2f} |" if extra else ""))
    if not title.startswith("Of those"):
        moved(rows, WHEN)
    rest = keys[shown:] if shown >= top else [k for k in keys if len(rows.get(k, [])) < least]
    if rest:
        print(f"\n{len(rest)} rarer rows hold {sum(map(total, rest)) / 3600:.2f} h together.")
    return {k: dict(n=len(rows.get(k, [])), total_h=total(k) / 3600, since_h=(sum(d for t, d in rows.get(k, []) if t >= split) + (since or {}).get(k, 0)) / 3600) for k in keys}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--orchestrator", default=HOME + "/ai-orchestrator")
    ap.add_argument("--split", default="2026-12-13T21:39:22Z", help="what `before` and `after` divide at")
    ap.add_argument("--until", default=None, help="ignore what began at or after this instant")
    ap.add_argument("--jobs", type=int, default=8)
    ap.add_argument("--json", default=None)
    ap.add_argument("--only", default="transcripts,runs,streams,harness")
    ap.add_argument("--examples", action="store_true", help="hold the accounting of compound commands to synthetic calls, and read nothing of this host")
    o = ap.parse_args()
    if o.examples:
        sys.exit(1 if examples() else 0)
    began, split = time.time(), ts(o.split)
    until = ts(o.until) if o.until else time.time()
    parts = o.only.split(",")
    log = subprocess.run(["git", "-C", o.orchestrator, "log", "--format=", "-p", "--", "justfile"], capture_output=True, text=True).stdout
    recipes = set(re.findall(r"^[+-]([a-z][a-z0-9-]*)(?: [^:=\n]*)?:(?: |$)", log, re.M)) | {"lint-llm-diff", "refresh-plan", "review-plan-records", "lint-llm-validate"}
    VERBS.update(learn(o.orchestrator))
    WHEN.extend(adoptions(o.orchestrator))
    day = lambda t: datetime.datetime.fromtimestamp(t, datetime.timezone.utc).strftime("%Y-%m-%d")
    result = {}
    print(f"split at {o.split}; load {os.getloadavg()[0]:.1f}")
    with multiprocessing.Pool(o.jobs) as pool:
        turns, reviews = collections.defaultdict(list), []
        if "harness" in parts:
            files = glob.glob(HOME + "/.local/state/oneharness/history/*/*.jsonl")
            files.sort(key=lambda f: -os.path.getsize(f))
            seen, unreadable = {}, 0
            for r in pool.imap_unordered(harness, files, chunksize=16):
                if r is None:
                    unreadable += 1
                    continue
                for x in r:
                    if x[1] < until:
                        seen.setdefault(x[0], x)
            for x in seen.values():
                if x[7]:
                    turns[x[7]].append((x[1], x[1] + x[2]))
                if x[9]:
                    reviews.append((x[1], x[1] + x[2]))
            out = collections.defaultdict(list)
            for _, t, took, model, tool, split_known, name, in_run, role, *_ in seen.values():
                if split_known:
                    out[f"harness turn, neither model nor tool ({name}, {role})"].append((t, max(0, took - model - tool)))
            result["harness"] = table("oneharness: a turn's time that is neither model nor tool", out, split)
            rollouts = {f[-42:-6]: f for f in glob.glob(HOME + "/.codex*/sessions/**/*.jsonl", recursive=True)}
            by = collections.defaultdict(list)
            for x in seen.values():
                if x[6] == "codex" and x[10] in rollouts:
                    by[rollouts[x[10]]].append((x[1], x[2], x[8]))
            begun, matched = collections.defaultdict(list), 0
            for r in pool.imap_unordered(startup, by.items(), chunksize=8):
                for t, wait, _, role, resumed, held in r or []:
                    matched += 1
                    begun[f"codex start→its first record ({role}, {('a thread of ' + next(n for top, n in SIZES if held < top)) if resumed else 'a new thread'})"].append((t, wait))
            result["startup"] = table("oneharness: how long codex takes to begin a turn", begun, split, least=10)
            print(f"\n{matched} codex turns matched to codex's own record of them, of {sum(x[6] == 'codex' for x in seen.values())}.")
            print(f"\nTaken out: model {sum(x[3] for x in seen.values()) / 3600:.0f} h, tools {sum(x[4] for x in seen.values()) / 3600:.0f} h, "
                  f"and {sum(x[2] for x in seen.values() if not x[5]) / 3600:.0f} h of {sum(not x[5] for x in seen.values())} turns whose record does not split them.")
            print(f"\noneharness history: {len(files)} files read, {unreadable} unreadable; {len(seen)} turns.")
        if "transcripts" in parts:
            files = [f for r in sorted({os.path.realpath(p) for p in glob.glob(HOME + "/.claude*/projects")}) for f in glob.glob(r + "/**/*.jsonl", recursive=True)]
            files.sort(key=lambda f: -os.path.getsize(f))
            seen, spans, hooked, never = {}, {}, {}, {}
            unreadable = bad = unanswered = 0
            first, last = 9e99, 0
            for r in pool.imap_unordered(transcript, [(f, recipes, VERBS) for f in files], chunksize=4):
                if r is None:
                    unreadable += 1
                    continue
                bad += r["bad"]
                unanswered += r["unanswered"]
                first, last = min(first, r["first"] or 9e99), max(last, r["last"] or 0)
                for c in r["calls"]:
                    if c[1] < until:
                        seen.setdefault(c[0], c)
                for u, g, k in r["gaps"]:
                    spans.setdefault(u, (g, k))
                for u, t, d, k in r["hooks"]:
                    if t < until:
                        hooked.setdefault(u, (t, d, k))
                never.update(r["never"])
            transcripts(seen, spans, hooked, sorted(reviews), {u: i for u, i in never.items() if u not in seen}, split, result)
            bash = sum(c[3] == "Bash" for c in seen.values())
            print(f"\nTranscripts: {len(files)} files read, {unreadable} unreadable, {bad} unparsed lines; {day(first)} to {day(last)}; "
                  f"{len(seen)} distinct tool calls, {bash} of them shell commands; {unanswered} calls never answered in their file.")
        if "runs" in parts:
            files = sorted(glob.glob(o.orchestrator + "/runs/*/events.jsonl") + glob.glob(o.orchestrator + "/runs-followup/*/events.jsonl"), key=lambda f: -os.path.getsize(f))
            out, excluded = collections.defaultdict(list), collections.Counter()
            unreadable = bad = events = sessions = dispatches = empty = 0
            first, last = 9e99, 0
            for r in pool.imap_unordered(journal, [(f, recipes, VERBS, turns.get(os.path.basename(os.path.dirname(f)), [])) for f in files], chunksize=2):
                if r is None:
                    unreadable += 1
                    continue
                empty += r["first"] is None
                bad += r["bad"]; events += r["events"]; sessions += r["sessions"]; dispatches += r["dispatches"]
                first, last = min(first, r["first"] or 9e99), max(last, r["last"] or 0)
                for k, v in r["out"].items():
                    out[k] += [x for x in v if x[0] < until]
                excluded.update(r["excluded"])
            result["runs"] = table("Inside runs: the gap between one event and the next, and the durations the engine recorded", out, split, least=5)
            print("\nTaken out of the runs' time:\n")
            for k, v in excluded.most_common():
                print(f"- {k}: {v / 3600:.1f} h")
            print(f"\nRuns: {len(files)} journals read, {unreadable} unreadable, {empty} empty, {bad} unparsed lines; {day(first)} to {day(last)}; "
                  f"{events} events beside turn activity and heartbeats, {dispatches} dispatches, {sessions} onevcs sessions opened.")
        if "streams" in parts:
            files = glob.glob(HOME + "/.onevcs/streams/*")
            out, bad, unreadable = collections.defaultdict(list), 0, 0
            for r in pool.imap_unordered(stream, files, chunksize=32):
                if r is None:
                    unreadable += 1
                    continue
                bad += r[1]
                for k, v in r[0].items():
                    out[k] += [x for x in v if x[0] < until]
            result["streams"] = table("Every onevcs session, inside a run or not", out, split)
            print(f"\nonevcs streams: {len(files)} read, {unreadable} unreadable, {bad} unparsed lines.")
    if o.json:
        json.dump(result, open(o.json, "w"), indent=1)
    print(f"\nread in {time.time() - began:.0f} s", file=sys.stderr)


def unsettled(calls, typical, split):
    """Report the calls whose stack commands ran beside a wait no timestamp parts them from."""
    kinds = {"wait": "watching, asking or a sleep the text does not bound", "ci": "watching a workflow", "model-or-ci": "a model or a merge path"}
    usual = lambda keys, d: min(d, sum(typical.get(k, 1) for k in keys))
    print("\n### Unresolved: stack commands in one call with a wait, neither ranked above nor excluded below\n")
    print("The stack's part of these hours is unknown, from none to all. `usual h` is what the commands named take when run alone, "
          "never more than the call: an indication, and too low for a loop, whose rounds are not counted.\n")
    print("| waited on | calls | loops | stack commands named | h | since h | usual h |\n|---|--:|--:|--:|--:|--:|--:|")
    row = lambda name, v: print(f"| {name} | {len(v)} | {sum(x[4] for x in v)} | {sum(len(x[1]) for x in v)} | {sum(x[3] for x in v) / 3600:.2f} | "
                                f"{sum(x[3] for x in v if x[2] >= split) / 3600:.2f} | {sum(usual(x[1], x[3]) for x in v) / 3600:.2f} |")
    for c, name in kinds.items():
        row(name, [x for x in calls if x[0] == c])
    row("all", calls)
    by = collections.defaultdict(lambda: [0, 0, 0.0, 0.0])
    for _, keys, _, d, _ in calls:
        want = sum(typical.get(k, 1) for k in keys)
        for k in set(keys):
            n = keys.count(k)
            b = by[k]
            b[0] += 1; b[1] += n; b[2] += d; b[3] += usual(keys, d) * n * typical.get(k, 1) / want if want else 0
    print("\nBy command. A call naming two counts its hours under both, so this column does not add up.\n")
    print("| command | calls | times named | h of those calls | usual h |\n|---|--:|--:|--:|--:|")
    ranked = sorted(by.items(), key=lambda i: -i[1][3])
    for k, (n, times, d, u) in ranked[:25]:
        print(f"| {k} | {n} | {times} | {d / 3600:.2f} | {u / 3600:.2f} |")
    if ranked[25:]:
        print(f"\n{len(ranked) - 25} rarer commands, named {sum(b[1] for _, b in ranked[25:])} times.")
    return dict(calls=len(calls), hours=sum(x[3] for x in calls) / 3600, usual_h=sum(usual(x[1], x[3]) for x in calls) / 3600,
                commands={k: dict(calls=n, named=times, call_h=d / 3600, usual_h=u / 3600) for k, (n, times, d, u) in ranked})


EXAMPLES = [
    # command, seconds, what the accounting must hold: (hours' column, seconds of each)
    ("just runs", 10, dict(sole={"runs": 10})),
    ("onepipeline runs; sleep 5", 15, dict(compound={"runs": 10}, wait=5)),
    ("just runs; sleep 5", 15, dict(compound={"runs": 10}, wait=5)),
    ("sleep 1m && just runs", 70, dict(compound={"runs": 10}, wait=60)),
    ("just runs; git fetch; sleep 5", 45, dict(compound={"runs": 10}, wait=5)),
    ("just runs && sleep 5", 15, dict(unresolved={"runs": 15})),
    ("just runs & sleep 5", 15, dict(unresolved={"runs": 15})),
    ("just runs; sleep 20", 12, dict(unresolved={"runs": 12})),
    ("while true; do just runs; sleep 5; done", 60, dict(unresolved={"runs": 60})),
    ("just runs; just watch RUN", 100, dict(unresolved={"runs": 100})),
    ("just runs; onevcs publish X", 200, dict(unresolved={"runs": 200})),
    ("just runs; gh run watch 1", 300, dict(unresolved={"runs": 300})),
    ("just watch RUN", 50, dict(wait=50)),
    ("sleep 5", 5, dict(wait=5)),
    ("onevcs publish X", 80, dict(model=80)),
]


def examples():
    """Write each example as a transcript, read it as the analysis does, and hold what it counted."""
    VERBS.update(onepipeline={"runs": set(), "watch": set()}, onevcs={"publish": set()}, **{t: {} for t in TOOLS if t not in ("onepipeline", "onevcs")})
    stamp = lambda s: datetime.datetime.fromtimestamp(1.79e9 + s, datetime.timezone.utc).isoformat()
    wrong = 0
    for command, seconds, want in EXAMPLES:
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "t.jsonl")
            lines = []
            # Beside each, one plain `just runs` of 10 s, so the command has a usual time.
            for n, (text, took) in enumerate((("just runs", 10), (command, seconds))):
                for role, at, block in (("assistant", 0, dict(type="tool_use", id=f"c{n}", name="Bash", input=dict(command=text))),
                                        ("user", took, dict(type="tool_result", tool_use_id=f"c{n}", content=""))):
                    lines.append(json.dumps(dict(type=role, uuid=f"{n}{role}", timestamp=stamp(n * 1000 + at), cwd="/home/x/ai-orchestrator", message=dict(content=[block]))))
            with open(path, "w") as handle:
                handle.write("\n".join(lines) + "\n")
            calls = {c[0]: c for c in transcript((path, {"runs", "watch"}, dict(VERBS)))["calls"]}
        result = {}
        with contextlib.redirect_stdout(io.StringIO()):
            transcripts(calls, {}, {}, [], {}, 0, result)
        got = dict(total=result["commands"]["runs"]["total_h"] * 3600 - 10, unresolved=result["unresolved"]["commands"].get("runs", {}).get("call_h", 0) * 3600,
                   wait=result["excluded"].get("wait: watching, sleeping or asking", 0), model=result["excluded"].get("model or checks: a stack command that waits on a model or a merge path", 0))
        due = dict(total=want.get("sole", want.get("compound", {})).get("runs", 0), unresolved=want.get("unresolved", {}).get("runs", 0), wait=want.get("wait", 0), model=want.get("model", 0))
        right = all(abs(got[k] - due[k]) < 0.01 for k in due)
        wrong += not right
        print(f"{'ok   ' if right else 'WRONG'} {command!r}, {seconds} s: stack {got['total']:.0f}, unresolved {got['unresolved']:.0f}, waiting {got['wait']:.0f}, model or checks {got['model']:.0f}"
              + ("" if right else f"; due {due}"))
    return wrong


def transcripts(seen, spans, hooked, reviews, never, split, result):
    sole, others = collections.defaultdict(list), collections.defaultdict(lambda: [0, 0.0])
    fore, back = collections.defaultdict(list), collections.defaultdict(list)
    compound, loops, unresolved, parted = [], [], [], [0, 0.0, 0.0]
    reviewed = collections.Counter()

    def less_review(key, t, d):
        """A call's seconds outside every plan-edit review a model ran while it waited."""
        if key not in ("reply", "plan check", "orchestrate --detach", "copy-plan"):
            return d
        inside, edge = 0, t
        for a, b in reviews[bisect.bisect_left(reviews, (t - 900, 0)):]:
            if a >= t + d:
                break
            inside += max(0, min(b, t + d) - max(a, edge)); edge = max(edge, b)
        reviewed[key] += min(d, inside)
        return max(0, d - inside)

    for _, t, d, name, info, bg in seen.values():
        if name != "Bash":
            group = "wait: Monitor" if name == "Monitor" else "agents: a subagent's own run" if name in ("Agent", "Task") else "person: a question to the user" if name == "AskUserQuestion" else "other tools (read, edit, search)"
            others[group][0] += 1; others[group][1] += d
            continue
        c, keys, rest, loop, held = info
        if held and held > d:
            # It ended before its own sleeps would have: stopped early, so nothing says where.
            c, held = "wait", None
        if held:
            others["wait: watching, sleeping or asking"][1] += held
            parted[0] += 1; parted[1] += held; parted[2] += d - held
            compound.append((keys, d - held, c, t))
        elif c in ("wait", "ci", "model-or-ci") and keys:
            unresolved.append((c, keys, t, d, loop))
        elif c == "stack" and len(keys) == 1 and not loop:
            d = less_review(keys[0], t, d)
            sole[keys[0]].append((t, d)); (back if bg else fore)[keys[0]].append((t, d))
        elif c in ("stack", "mixed"):
            (loops if loop else compound).append((keys, d, c, t))
        else:
            label = {"wait": "wait: watching, sleeping or asking", "ci": "ci: watching a workflow", "model-or-ci": "model or checks: a stack command that waits on a model or a merge path",
                     "target": "target: a repository's own commands", "gh": "gh", "git": "git", "other": "target: a repository's own commands", "trivial": "shell: filters and file commands"}[c]
            others[label][0] += 1; others[label][1] += d
    typical = {k: q([d for _, d in v], .5) for k, v in sole.items()}
    extra, since = collections.Counter(), collections.Counter()
    unsplit = 0.0
    for keys, d, c, t in compound + loops:
        want = sum(typical.get(k, 1) for k in keys)
        share = d if c == "stack" else min(d, want)
        unsplit += d - share
        for k in keys:
            part = share * typical.get(k, 1) / want if want else 0
            extra[k] += part
            since[k] += part if t >= split else 0
    result["commands"] = table("Commands run from a transcript", sole, split, extra=extra, least=3, since=since)
    print(f"\nAll commands: {sum(v['total_h'] for v in result['commands'].values()):.2f} h, {sum(v['since_h'] for v in result['commands'].values()):.2f} h of it after the split.")
    print(f"\n`compound h` is the share of {len(compound)} calls naming several commands and {len(loops)} loops, each split by the commands' own medians; "
          f"n and the percentiles are of calls running that command alone. {unsplit / 3600:.1f} h of those calls was the other programs beside them.")
    print(f"\n{parted[0]} of those calls also slept: {parted[1] / 3600:.2f} h of literal `sleep`s was taken off them as waiting, and {parted[2] / 3600:.2f} h kept.")
    result["unresolved"] = unsettled(unresolved, typical, split)
    result["background"] = table("Of those, run in the background", back, split, least=3, top=15)
    print("\nHow many calls each kind of wait or program took, and its time, taken out of the table above:\n")
    for k, (n, d) in sorted(others.items(), key=lambda i: -i[1][1]):
        print(f"- {k}: {n} calls, {d / 3600:.1f} h")
    result["excluded"] = {k: d for k, (_, d) in others.items()}
    for kind, what in (("model", "model thinking or answering"), ("idle", "waiting for a person or the next prompt")):
        print(f"- {what}: {sum(g for g, k in spans.values() if k == kind) / 3600:.1f} h")
    for k, v in reviewed.items():
        print(f"- model or checks: a plan-edit review inside `{k}`: {v / 3600:.1f} h")
    lost = collections.Counter("stack" if i[1] else i[0] for i in never.values() if i)
    print(f"- background commands whose end no transcript records, so not timed: {sum(lost.values())} ({lost['stack']} of them naming a stack command)")
    rows = collections.defaultdict(list)
    for t, d, k in hooked.values():
        rows[k].append((t, d))
    result["hooks"] = table("Hooks the stack runs in a session", rows, split)


if __name__ == "__main__":
    main()
