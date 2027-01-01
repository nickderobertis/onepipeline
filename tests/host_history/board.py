"""What one read of a plan's board copy costs GitHub, by what it asks for: the read today's
launch sends, and smaller ones. Reads only; prints counts, bytes and durations, never content.

    scripts/plan-store.sh python3 .../board.py PROJECT_NODE_ID [--each N] [--only "NAME;NAME"] [--fresh]   (from ai-orchestrator, which holds the token)

`--fresh` connects again for every read, as a command does, and says how long connecting took.
`moves` prints what the board's own history says moves an item's times, off the same project.
"""
import gzip, http.client, json, os, pathlib, re, statistics, sys, time

G = max(pathlib.Path(os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo"), "registry/src").glob("*/onetaskgraph-github-projects-*"))
project = sys.argv[1]
option = lambda name, otherwise: sys.argv[sys.argv.index(name) + 1] if name in sys.argv else otherwise
EVENTS = "[BLOCKED_BY_ADDED_EVENT,BLOCKED_BY_REMOVED_EVENT,BLOCKING_ADDED_EVENT,BLOCKING_REMOVED_EVENT,PARENT_ISSUE_ADDED_EVENT,PARENT_ISSUE_REMOVED_EVENT]"
VALUES = "fieldValues(first:20){nodes{... on ProjectV2ItemFieldSingleSelectValue{name field{... on ProjectV2SingleSelectField{id name options{id name}}}} ... on ProjectV2ItemFieldTextValue{text field{... on ProjectV2Field{id name}}}}pageInfo{hasNextPage}}"
STATUS = 'status:fieldValueByName(name:"Status"){... on ProjectV2ItemFieldSingleSelectValue{name}}'
FULL = "__typename id number title %s url createdAt updatedAt state stateReason(enableDuplicate:true) repository{nameWithOwner} parent{id} subIssuesSummary{total} commentCount:comments{totalCount} relationshipEvents:timelineItems(itemTypes:" + EVENTS + "){totalCount} labels(first:20){nodes{id name color}pageInfo{hasNextPage}} projectItems(first:5){nodes{id updatedAt project{id number} " + VALUES + "}pageInfo{hasNextPage endCursor}}"
EDIT = "lastEditedAt userContentEdits(last:1){totalCount nodes{id}}"
SMALL = "id title updatedAt %s state stateReason(enableDuplicate:true) projectItems(first:5){nodes{updatedAt project{number} " + STATUS + "}} blockedBy(first:20){nodes{id}pageInfo{hasNextPage}}"
COMMENTS = "comments(first:100){nodes{id author{login} body updatedAt}pageInfo{hasNextPage}}"


def members(own, each):
    return "query($id:ID!){viewer{login} node(id:$id){... on Issue{%s subIssues(first:50){pageInfo{hasNextPage} nodes{%s}}}}}" % (own, each)


RELATED = "blockedBy(first:20){nodes{id title body parent{id} subIssuesSummary{total}}pageInfo{hasNextPage endCursor}}"
IDS = "blockedBy(first:20){nodes{id}pageInfo{hasNextPage}}"
BARE = "id title body url updatedAt state stateReason(enableDuplicate:true) repository{nameWithOwner} parent{id}"
BOARD = "projectItems(first:5){nodes{project{number} " + STATUS + "}}"
KINDS = {
    "today's read": members(FULL % "body" + " " + RELATED, FULL % "body" + " " + RELATED),
    "today's, no far end's body": members(FULL % "body" + " " + IDS, FULL % "body" + " " + IDS),
    "today's, no body at all": members(FULL % "" + " " + IDS, FULL % "" + " " + IDS),
    "small, with bodies": members(SMALL % "body", SMALL % "body"),
    "small, versions alone": members(SMALL % "", SMALL % ""),
    "small, last edit too": members(SMALL % EDIT, SMALL % EDIT),
    "small, last edit, comments": members(SMALL % EDIT, SMALL % EDIT + " " + COMMENTS),
    "bodies, edges, comments": members(BARE + " " + IDS, BARE + " " + IDS + " " + COMMENTS),
    "bodies, edges": members(BARE + " " + IDS, BARE + " " + IDS),
    "bodies, edges, board status": members(BARE + " " + IDS + " " + BOARD, BARE + " " + IDS + " " + BOARD),
    "bodies, edges, status, comments": members(BARE + " " + IDS + " " + BOARD, BARE + " " + IDS + " " + BOARD + " " + COMMENTS),
    "ids and times alone": members("id updatedAt", "id updatedAt"),
    "bodies alone": members("id body", "id body"),
}
# The shapes the prototype sends, read out of the patch that holds them.
patch = (pathlib.Path(__file__).resolve().parent / "onetaskgraph.patch").read_text()
shape = lambda name: (re.search(r'const %s: &str = r#"(.*?)"#;' % name, patch, re.S) or re.search(r'const %s: &str = "(.*?)";' % name, patch))[1]
small, whole = shape("SMALL"), " ".join(shape(n) for n in ("PLAIN", "BOARD")) + " body " + shape("EDGES")
KINDS["the prototype's light read"] = "query($id:ID!,$documents:[ID!]!){node(id:$id){... on Issue{%s subIssues:subIssues(first:100){i:pageInfo{hasNextPage endCursor} nodes{%s}}}} d:nodes(ids:$documents){... on Issue{id %s}}}" % (small, small, shape("SMALL_COMMENTS"))
KINDS["the prototype's whole read"] = members(whole, whole + " " + shape("COMMENTS"))
KINDS["the login alone"] = "query{viewer{login}}"
connection = http.client.HTTPSConnection("api.github.com", timeout=60)
points = 0


connecting = []


def ask(query, **variables):
    """One answer, how long it took on an open connection, its bytes on the wire and unpacked, and how long until the first of them."""
    global points
    if "$documents" not in query:
        variables.pop("documents", None)
    if "$id" not in query:
        variables = {}
    began = time.monotonic()
    if "--fresh" in sys.argv:
        connection.close()
        connection.connect()
        connecting.append(time.monotonic() - began)
    connection.request("POST", "/graphql", json.dumps({"query": query, "variables": variables}), {
        "Authorization": "Bearer " + os.environ["GH_PROJECTS_TOKEN"], "User-Agent": "host-history", "Content-Type": "application/json", "Accept-Encoding": "gzip"})
    answer = connection.getresponse()
    thought = time.monotonic() - began
    raw = answer.read()
    took = time.monotonic() - began
    points += 1
    text = gzip.decompress(raw) if answer.headers.get("Content-Encoding") == "gzip" else raw
    said = json.loads(text)
    if said.get("errors"):
        sys.exit("refused: " + json.dumps(said["errors"])[:400])
    return said["data"], took, len(raw), len(text), thought


ask("query{viewer{login}}")
if "moves" in sys.argv:
    q = "id createdAt updatedAt lastEditedAt userContentEdits(first:100){totalCount nodes{editedAt}} comments(first:100){nodes{createdAt updatedAt}} projectItems(first:5){nodes{updatedAt project{number}}} timelineItems(first:100){nodes{__typename ... on BlockedByAddedEvent{createdAt} ... on BlockedByRemovedEvent{createdAt} ... on BlockingAddedEvent{createdAt} ... on BlockingRemovedEvent{createdAt} ... on ParentIssueAddedEvent{createdAt} ... on RenamedTitleEvent{createdAt} ... on ProjectV2ItemStatusChangedEvent{createdAt} ... on SubIssueAddedEvent{createdAt} ... on AddedToProjectV2Event{createdAt} ... on LabeledEvent{createdAt} ... on ClosedEvent{createdAt}}}"
    data, *_ = ask(members(q, q), id=project)
    node = data["node"]
    issues = [node] + node["subIssues"]["nodes"]
    after, seen, behind = {}, {}, {}
    for issue in issues:
        boards = max((i["updatedAt"] for i in issue["projectItems"]["nodes"]), default="")
        events = [(e["__typename"], e["createdAt"]) for e in issue["timelineItems"]["nodes"] if "createdAt" in e]
        events += [("body edit", e["editedAt"]) for e in issue["userContentEdits"]["nodes"]] + [("comment", c["updatedAt"]) for c in issue["comments"]["nodes"]]
        for kind, at in events:
            seen[kind] = seen.get(kind, 0) + 1
            late = after.setdefault(kind, [0, 0])
            late[0] += at > issue["updatedAt"]
            late[1] += at > boards
            if at > boards and boards:
                seconds = lambda text: time.mktime(time.strptime(text, "%Y-%m-%dT%H:%M:%SZ"))
                behind.setdefault(kind, []).append(seconds(at) - seconds(boards))
    print(f"{len(issues)} items; edits recorded per item {sorted(i['userContentEdits']['totalCount'] for i in issues)}")
    for kind in sorted(seen):
        print(f"  {kind:32} {seen[kind]:4} seen, {after[kind][0]:3} later than the issue's own updatedAt, {after[kind][1]:3} later than its board item's" + (f", by {min(behind[kind]):.0f} to {max(behind[kind]):.0f} s" if kind in behind else ""))
else:
    listed, *_ = ask("query($id:ID!){node(id:$id){... on Issue{subIssues(first:100){nodes{id title}}}}}", id=project)
    documents = [n["id"] for n in listed["node"]["subIssues"]["nodes"] if n["title"].startswith("DESIGN: ")]
    names = option("--only", ";".join(KINDS)).split(";") if "--only" in sys.argv else list(KINDS)
    took = {name: [] for name in names}
    # In turn rather than one after the other, so a slow minute at GitHub falls on every kind.
    for _ in range(int(option("--each", "10"))):
        for name in names:
            took[name].append(ask(KINDS[name], id=project, documents=documents))
    print(f"load {os.getloadavg()[0]:.1f}, {option('--each', '10')} of each, in turn, {'connecting for each' if '--fresh' in sys.argv else 'on one open connection'}")
    for name in names:
        data, _, wire, size, _ = took[name][0]
        first = sorted(t[4] for t in took[name])
        times = sorted(t[1] for t in took[name])
        print(f"{name:30} {len(((data.get('node') or {}).get('subIssues') or {}).get('nodes', [])):3} members  median {statistics.median(times):.3f}  slowest {times[-1]:.3f}  fastest {times[0]:.3f} s; until its first byte {statistics.median(first):.3f}, {first[-1]:.3f}; {size / 1e3:7.0f} kB, {wire / 1e3:5.0f} on the wire")
if connecting:
    print(f"connecting: median {statistics.median(connecting):.3f}  slowest {max(connecting):.3f} s of {len(connecting)}")
print(f"requests made: {points}")
