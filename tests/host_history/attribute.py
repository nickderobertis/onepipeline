#!/usr/bin/env python3
"""Name the call paths `attribute.c` recorded: attribute.py PROGRAM DIRECTORY [--depth N] [--top N] [--under BYTES]

Prints, for the reads and for the heap at its largest, each call path's share: the innermost
`depth` functions of the stack's own crates, outermost first. A program must keep its symbols.
"""
import bisect, collections, glob, os, re, subprocess, sys

args = sys.argv[1:]
def option(name, otherwise):
    return int(args[args.index(name) + 1]) if name in args else otherwise
program, directory = args[:2]
depth, top = option("--depth", 5), option("--top", 12)
OURS = re.compile(r"^<?(&?mut )?(onepipeline|onevcs|oneagentgraph|onetaskgraph|onemessagebus|oneharness|onejudge)")
NOISE = re.compile(r"spans::|\{\{closure\}\}$|side_by_side|hostphases|main$|rendercost::|lib::run|run_verb")

symbols = []
for line in subprocess.run(["nm", "-C", "-n", "--defined-only", program], capture_output=True, text=True).stdout.splitlines():
    at, kind, name = line.split(" ", 2)
    if kind in "tTwW":
        symbols.append((int(at, 16), re.sub(r"::h[0-9a-f]{16}$", "", name)))
starts = [at for at, _ in symbols]
def name(offset):
    where = bisect.bisect_right(starts, offset - 1) - 1
    return symbols[where][1] if 0 <= where and offset < starts[-1] + 65536 else "?"
def short(symbol):
    symbol = re.sub(r"\[[0-9a-f]{16}\]", "", symbol)
    symbol = re.sub(r"^<(.+?) as .+?>::", r"\1::", symbol).replace("::{{closure}}", "").replace("::{closure#0}", "")
    symbol = re.sub(r"^<(.+?)>::", r"\1::", symbol)
    symbol = re.sub(r"<.*>", "", symbol)
    return "::".join(symbol.split("::")[-2:]) if symbol.count("::") > 1 else symbol
def path(frames):
    named = [name(int(frame, 16)) for frame in frames if len(frame) < 9]
    ours = []
    for symbol in named:
        if OURS.match(symbol) and not NOISE.search(re.sub(r"::h[0-9a-f]+$", "", symbol)):
            brief = short(symbol)
            if not ours or ours[-1] != brief:
                ours.append(brief)
    return " > ".join(reversed(ours[:depth])) or "(no function of the stack's: " + " > ".join(short(n) for n in named[2:5]) + ")"

shares = {kind: collections.Counter() for kind in "RHC"}
calls, peak = collections.Counter(), 0
for file in glob.glob(directory + "/*"):
    if not file.rsplit("/", 1)[1].isdigit():
        continue
    for line in open(file):
        kind, *rest = line.split()
        if kind == "P":
            peak = max(peak, int(rest[0]))
            continue
        where = path(rest[2:])
        shares[kind][where] += int(rest[0])
        calls[where] += int(rest[1]) if kind == "R" else 0
# What a child read is the reading of the call path that started it. A child of a child wrote its
# own file too, and its parent's count holds it, so only those the program itself started count.
since = os.path.getmtime(directory + "/reset") if os.path.exists(directory + "/reset") else 0
for file in glob.glob(directory + "/*.children"):
    for line in open(file):
        _, pid, _, *frames = line.split()
        ended = f"{directory}/{pid}.child"
        if os.path.exists(ended) and os.path.getmtime(ended) >= since:
            where = path(frames) + "  [its child processes]"
            shares["R"][where] += int(open(ended).read().split()[1])
            calls[where] += 1
for kind, title, unit in (("R", "read", "MB"), ("H", "heap at its largest", "MB"), ("C", "processor time", "s")):
    whole = sum(shares[kind].values())
    print(f"{title}: {whole / 1e6:.1f} {unit}")
    if not whole:
        continue
    for where, size in shares[kind].most_common(top):
        print(f"  {100 * size / whole:5.1f}%  {size / 1e6:9.2f} {unit}  {calls[where] if kind == 'R' else '':>7}  {where}")
