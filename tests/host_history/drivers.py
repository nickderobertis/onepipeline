#!/usr/bin/env python3
"""What this host's running drivers read and hold, from `/proc` alone: `just host-drivers [SECONDS]`.

A process's own `io` file also holds every child it has waited for, so an agent's reading is
counted against its driver there. Each task's file does not, so the driver's threads are added up
beside it. Which files are open is sampled as it reads. Nothing is signalled or attached to, and
no run is named.
"""
import collections, os, re, sys, time

def text(path):
    try:
        return open(path).read()
    except OSError:
        return ""

def drivers():
    for pid in filter(str.isdigit, os.listdir("/proc")):
        words = text(f"/proc/{pid}/cmdline").split("\0")
        if os.path.basename(words[0]) == "onepipeline" and words[1:2] == ["drive-run"]:
            yield pid

def threads(pid):
    found = {}
    for task in os.listdir(f"/proc/{pid}/task"):
        count = re.search(r"rchar: (\d+)", text(f"/proc/{pid}/task/{task}/io"))
        if count:
            name = re.sub(r"-(spike|t\d|[A-Z]).*", "", text(f"/proc/{pid}/task/{task}/comm").strip())
            found[task] = (int(count[1]), name if task != pid else "main loop")
    return found

def kind(path):
    if "/human-items/" in path:
        return "human items: " + path.rsplit("/", 1)[1] if re.search(r"/(index|events|checks|projected)\.\w+$", path) else "human items"
    for part, name in (("/.onevcs/streams/", "onevcs streams"), ("/.onevcs/", "onevcs"), ("/.git/", "git"), ("/events.jsonl", "run journal"), ("/driver.log", "driver log")):
        if part in path:
            return name
    return "other"

def memory(pid):
    held, what, arenas = collections.Counter(), "other", 0
    for line in text(f"/proc/{pid}/smaps").splitlines():
        words = line.split()
        if re.match(r"[0-9a-f]+-[0-9a-f]+$", words[0]):
            arena = len(words) < 6 and int(words[0].split("-")[0], 16) % (64 << 20) == 0
            arenas += arena
            what = "malloc arenas" if arena else "first heap" if words[5:] == ["[heap]"] else "program and files" if len(words) > 5 else "other"
        elif words[0] in ("Rss:", "Swap:"):
            held[what] += int(words[1]) / 1000
    return arenas, held

def main():
    length = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    watched = {pid: threads(pid) for pid in drivers()}
    before = {pid: dict(found) for pid, found in watched.items()}
    read = {pid: collections.Counter() for pid in watched}
    opened = {pid: collections.Counter() for pid in watched}
    bursts = {pid: collections.Counter() for pid in watched}
    ends = time.monotonic() + length
    while time.monotonic() < ends:
        for pid in watched:
            try:
                now = threads(pid)
                paths = [os.readlink(f"/proc/{pid}/fd/{fd}") for fd in os.listdir(f"/proc/{pid}/fd") if os.path.lexists(f"/proc/{pid}/fd/{fd}")]
            except OSError:
                continue
            for task, (count, name) in now.items():
                more = count - before[pid].get(task, (count, name))[0]
                read[pid][name] += more
                if more > 500_000:
                    bursts[pid][round(more / 1e6, 1)] += 1
            before[pid] = now
            opened[pid].update(kind(path) for path in paths if path.startswith("/") and not path.startswith("/dev"))
        time.sleep(0.01)
    for nth, pid in enumerate(watched):
        whole = int(re.search(r"rchar: (\d+)", text(f"/proc/{pid}/io") or "rchar: 0")[1])
        own = sum(count for count, _ in before[pid].values())
        arenas, held = memory(pid)
        up = float(text("/proc/uptime").split()[0]) - int(text(f"/proc/{pid}/stat").rsplit(") ", 1)[1].split()[19]) / os.sysconf("SC_CLK_TCK")
        peak = re.search(r"VmHWM:\s+(\d+)", text(f"/proc/{pid}/status"))
        print(f"driver {nth}: up {up / 3600:.1f} h, {len(before[pid])} threads, peak {int(peak[1]) / 1000:.0f} MB")
        print(f"  read since it started: {whole / 1e9:.1f} GB with the children it waited for and its ended threads, {own / 1e9:.1f} GB by its running threads")
        print(f"  in {length:.0f} s: {sum(read[pid].values()) / 1e6:.1f} MB, by {[(name, round(size / 1e6, 1)) for name, size in read[pid].most_common(4) if size > 50_000]}, in steps over 0.5 MB of {bursts[pid].most_common(4)}")
        print(f"  files open as it was sampled: {opened[pid].most_common(6)}")
        print(f"  held, resident and swapped, MB: {[(name, round(size)) for name, size in held.most_common()]}, {arenas} arenas")

main()
