"""The plans board of a measured launch or approval: `tests/e2e/github_world.py`'s model, which
checks every document against GitHub's schema, with what a board copy has besides — comments,
edit times and dependencies — and each answer held as long as GitHub took for that kind.

    plan_board.py DIR SCHEMA DELAYS.json        publishes DIR/endpoint; logs DIR/requests, a JSON line each

What moves an item's times is what `writes.py` saw the real board do on 2026-12-31: a body moves
`lastEditedAt`, `updatedAt` and its board item's time; a title the last two; a status its board
item's alone; a dependency and an edited comment none of them.
POST /change {"what": ..., ...} makes one change as a person would; /delays true|false holds answers
or not; /arm {"change": ...} makes it on the next update, before or after it lands; /arm
{"refuse": N} refuses the next N requests; /arm {"hold": true} writes and never answers.
"""
import copy, glob, json, os, pathlib, re, sys, threading, time

here = pathlib.Path(__file__).resolve().parent
source = (here.parent / "e2e/github_world.py").read_text()
answering = source[source.index("\ndef answer_graphql("):source.index("\nclass Handler(")]
source = source[:source.index("\nworld = World(json.loads(")] + answering
exec(compile(source, "github_world.py", "exec"))

# What the pinned fixture leaves out and the documents here select; each ran on the real board.
MORE = Schema("""
type Issue { lastEditedAt: DateTime }
type IssueComment { viewerDidAuthor: Boolean! }
type Query { nodes(ids: [ID!]!): [Node]! rateLimit(dryRun: Boolean): RateLimit viewer: User! }
type RateLimit { cost: Int! }
type User { login: String! }
type Repository { issues(first: Int, after: String, orderBy: IssueOrder): IssueConnection! }
input IssueOrder { field: IssueOrderField! direction: OrderDirection! }
enum IssueOrderField { CREATED_AT UPDATED_AT COMMENTS }
""")
STATUS_OPTIONS.append("In review")
LOGIN = "synthetic"
OLD = "2026-12-01T00:00:00Z"
now = lambda: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())


class CommentNode(Node):
    typename = "IssueComment"

    def __init__(self, world, held):
        self.world, self.held = world, held

    def field(self, name, arguments):
        if name == "author":
            return Plain({"login": self.held["author"]}, "User")
        if name == "viewerDidAuthor":
            return self.held["author"] == LOGIN
        if name == "issue":
            return Issue(self.world, self.held["issue"])
        if name == "url":
            return "https://github.com/synthetic/plans/issues/1#issuecomment-" + self.held["id"][3:]
        return self.held[name]


Issue.f_lastEditedAt = lambda self, _: self.held.get("edited")
Issue.f_updatedAt = lambda self, _: self.held.get("updated", self.held["createdAt"])
Issue.f_createdAt = lambda self, _: self.held["createdAt"]
Issue.f_comments = lambda self, arguments: connection([CommentNode(self.world, c) for c in self.held.setdefault("comments", [])], arguments)
Issue.f_timelineItems = lambda self, arguments: connection([Plain({}, "BlockedByAddedEvent")] * self.held.get("events", 0), arguments)
Item.f_updatedAt = lambda self, _: self.held.get("updated", OLD)
# One issue sits on one board here, so its item is looked up rather than searched for.
Issue.f_projectItems = lambda self, arguments: connection([Item(self.world, self.held["item"])] if self.held.get("item") in self.world.items else [], arguments)


def touch(world, node, body=False, item=True, issue=True):
    held, at = world.issues[node], now()
    if body:
        held["edited"] = at
    if issue:
        held["updated"] = at
    if item and held.get("item") in world.items:
        world.items[held["item"]]["updated"] = at


_add_item, _update, _write, _blocked = World.add_item, Mutation.f_updateIssue, Mutation.write, Mutation.f_addBlockedBy


def add_item(self, number, content):
    item = _add_item(self, number, content)
    self.issues[content]["item"] = item
    self.items[item]["updated"] = self.issues[content]["createdAt"]
    return item


def update_issue(self, arguments):
    given, held = arguments["input"], self.world.issues.get(arguments["input"]["id"], {})
    body = "body" in given and given["body"] != held.get("body")
    answer = _update(self, arguments)
    touch(self.world, given["id"], body=body)
    return answer


def write(self, supplied, clear):
    answer = _write(self, supplied, clear)
    self.world.items[supplied["itemId"]]["updated"] = now()
    return answer


def blocked(self, arguments):
    for node in ("issueId", "blockingIssueId"):
        held = self.world.issues[arguments["input"][node]]
        held["events"] = held.get("events", 0) + 1
    return _blocked(self, arguments)


def add_comment(self, arguments):
    given = arguments["input"]
    made = {"id": self.world.mint("IC"), "issue": given["subjectId"], "author": LOGIN, "body": given["body"], "createdAt": now(), "updatedAt": now()}
    self.world.issues[given["subjectId"]].setdefault("comments", []).append(made)
    touch(self.world, given["subjectId"])
    return Plain({"subject": Issue(self.world, given["subjectId"]), "commentEdge": Plain({"node": CommentNode(self.world, made)})})


def comment_named(world, node):
    return next((c for held in world.issues.values() for c in held.get("comments", []) if c["id"] == node), None)


def update_comment(self, arguments):
    held = comment_named(self.world, arguments["input"]["id"])
    held.update(body=arguments["input"]["body"], updatedAt=now())
    return Plain({"issueComment": CommentNode(self.world, held)})


def delete_comment(self, arguments):
    held = comment_named(self.world, arguments["input"]["id"])
    if held is None:
        raise Unsupported("no such comment")
    self.world.issues[held["issue"]]["comments"].remove(held)
    touch(self.world, held["issue"])
    return Plain({"clientMutationId": None})


World.add_item, Mutation.f_updateIssue, Mutation.write, Mutation.f_addBlockedBy = add_item, update_issue, write, blocked
Mutation.f_addComment, Mutation.f_updateIssueComment, Mutation.f_deleteIssueComment = add_comment, update_comment, delete_comment
_node = Query.f_node
Query.f_node = lambda self, arguments: CommentNode(self.world, held) if (held := comment_named(self.world, arguments["id"])) else _node(self, arguments)
Query.f_nodes = lambda self, arguments: [self.f_node({"id": node}) for node in arguments["ids"]]
Query.f_viewer = lambda self, _: Plain({"login": LOGIN}, "User")
Repository.f_issues = lambda self, arguments: connection([Issue(self.world, n) for n, h in reversed(list(self.world.issues.items())) if h["repository"] == self.slug][:100], arguments)

root = pathlib.Path(sys.argv[1])
delays = json.loads(pathlib.Path(sys.argv[3]).read_text())
seed = {"owner": "synthetic", "repositories": {**{"synthetic/r%d" % n: "public" for n in range(8)}, "synthetic/plans": "public"}, "boards": {"1": {"public": True, "priority": True}},
        "issues": [{"id": "F_%d" % n, "repository": "synthetic/plans", "title": "Another task %d" % n, "body": "Filler. " * 20, "board": 1, "status": "Todo", "parent": None} for n in range(2000)]}
world, schema = World(seed), Schema(pathlib.Path(sys.argv[2]).read_text())
for typename, fields in MORE.fields.items():
    for name, defined in fields.items():
        schema.fields.setdefault(typename, {}).setdefault(name, defined)
for name, fields in MORE.inputs.items():
    schema.inputs.setdefault(name, fields)
for name, members in MORE.enums.items():
    schema.enums.setdefault(name, members)
schema.members.setdefault("Actor", set()).add("User")
schema.members.setdefault("Node", set()).update({"Issue", "IssueComment", "ProjectV2Item"})
requests, refusals, lock = [], [], threading.Lock()
armed, holding = {}, {"delays": False}


def kind_of(query):
    """Which measured request this is; the delays file and the report name them the same."""
    has = lambda *parts: all(part in query for part in parts)
    if "mutation" in query[:10]:
        if has("addComment(", "subject{... on Issue{id title createdAt"):
            return "one update answered with the version"
        if has("addComment("):
            return "one update answered with the document" if "viewerDidAuthor" in query and "subject{... on Issue" in query else "add a comment"
        return "edit a comment" if has("updateIssueComment(") else "delete a comment" if has("deleteIssueComment(") else "another write"
    if has("alone:node("):
        return "one document alone"
    if has("moved:nodes("):
        return "the bodies that moved"
    if has("m:subIssues(first:100"):
        return "one light read"
    if has("lastEditedAt", "subIssues(first:100"):
        return "one read, with every body"
    if has("project:parent{"):
        return "one document, its project and all its tasks"
    if has("subIssues(first:$memberFirst"):
        return "a project's tasks"
    if has("viewer{login}") and "d0:node(" not in query:
        return "who the token is"
    if has("d0:node("):
        return "comments of documents together"
    if has("IssueComment{id body issue{id}}"):
        return "which issue a comment is on"
    if has("comments(first:$first"):
        return "a document's comments"
    return "one issue" if has("node(id:$id){__typename ...BoardIssue") else "another read"


def program(port):
    """`asker`, looked for again where the process was still starting threads."""
    for _ in range(4):
        if (found := asker(port)) != "?":
            return found
        time.sleep(0.01)
    return "?"


def asker(port):
    """The program on the other end: the process holding that local port, and what started it."""
    wanted = "0100007F:%04X" % port
    for line in open("/proc/net/tcp"):
        words = line.split()
        if words[1] == wanted:
            inode = "socket:[%s]" % words[9]
            break
    else:
        return "?"
    mine = os.getuid()
    for entry in sorted(glob.glob("/proc/[0-9]*"), key=lambda p: -int(p[6:])):
        try:
            if os.stat(entry).st_uid == mine and any(os.readlink(fd) == inode for fd in glob.glob(entry + "/fd/*")):
                words = open(entry + "/cmdline").read().split("\0")
                parent = open(entry + "/stat").read().rsplit(") ", 1)[1].split()[1]
                by = open("/proc/%s/cmdline" % parent).read().split("\0")
                script = next((os.path.basename(w) for w in by if w.endswith(".sh")), os.path.basename(by[0]))
                verb = " ".join(w for w in words[1:5] if w and not w.startswith("-") and ":" not in w and "/" not in w)
                return "%s %s (started by %s)" % (os.path.basename(words[0]), verb, script)
        except OSError:
            pass
    return "?"


def change(given):
    """One change as a person, or another host, would make it."""
    what, node = given["what"], given.get("id")
    held = world.issues.get(node, {})
    if what == "body":
        if given["from"] not in held["body"]:
            raise Unsupported("the body holds no " + given["from"])
        held["body"] = held["body"].replace(given["from"], given["to"], 1)
        if not given.get("same"):
            touch(world, node, body=True)
    elif what == "title":
        held["title"] += " changed"
        touch(world, node)
    elif what == "recent":
        touch(world, node, body=True)
    elif what == "status":
        world.items[held["item"]]["values"]["STATUS_1"] = given["to"]
        touch(world, node, issue=False)
    elif what == "depend":
        held["blockedBy"].append(given["on"])
    elif what == "undepend":
        held["blockedBy"].pop()
    elif what == "add":
        twin = world.issues[given["like"]]
        made = world.create_issue(twin["repository"], "feat: an added task", twin["body"].replace(given["from"], given["to"]), twin["parent"])
        world.items[world.add_item(1, made)]["values"]["STATUS_1"] = "Todo"
    elif what == "remove":
        world.issues[held["parent"]]["subIssues"].remove(node)
        held["parent"] = None
    elif what == "withdraw":
        held["comments"] = []
        touch(world, node)
    elif what == "age":
        # Everything here last changed a month ago, as a plan reviewed some time before its launch.
        for one in world.issues.values():
            for key in ("createdAt", "updated", "edited"):
                if one.get(key):
                    one[key] = OLD
        for item in world.items.values():
            item["updated"] = OLD
    else:
        raise Unsupported("no change " + what)


SAVED = {}


class Board_(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    connected = False

    def log_message(self, *_):
        pass

    def waits(self, kind):
        """Milliseconds until this answer, by its kind and whether its connection is new."""
        first, self.connected = not self.connected, True
        return delays[kind][0 if first else 1]

    def reply(self, answer, status=200):
        raw = answer if isinstance(answer, bytes) else json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
        return len(raw)

    def do_GET(self):
        began = time.time()
        if self.path == "/issues":
            return self.reply({n: {"bytes": len(h["body"].encode()), **{k: h.get(k) for k in ("title", "parent", "blockedBy", "state", "comments")}} for n, h in world.issues.items() if not n.startswith("F_")})
        if self.path == "/log":
            return self.reply({"requests": [json.loads(line) for line in open(root / "requests")] if (root / "requests").exists() else []})
        who = program(self.client_address[1])
        time.sleep(max(0, self.waits("a repository (REST)") / 1000 - (time.time() - began)) if holding["delays"] else 0)
        slug = re.match(r"/repos/([^/]+/[^/]+)", self.path)
        known = slug and slug[1] in world.repositories
        size = self.reply({"visibility": "public", "private": False, "full_name": slug[1]} if known else {"message": "Not Found"}, 200 if known else 404)
        self.log("a repository (REST)", who, began, size, 200)

    def log(self, kind, who, began, size, status):
        with lock, open(root / "requests", "a") as log:
            log.write(json.dumps({"kind": kind, "by": who, "began": began, "ended": time.time(), "bytes": size, "status": status}) + "\n")

    def do_POST(self):
        global world
        began = time.time()
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        given = json.loads(raw or b"null")
        if self.path == "/delays":
            holding["delays"] = given
            return self.reply({})
        if self.path == "/forget":
            (root / "requests").unlink(missing_ok=True)
            return self.reply({})
        if self.path in ("/save", "/restore"):
            with lock:
                if self.path == "/save":
                    SAVED[given] = copy.deepcopy(world)
                else:
                    world = copy.deepcopy(SAVED[given])
                    armed.clear()
            return self.reply({})
        if self.path == "/change":
            with lock:
                change(given)
            return self.reply({})
        if self.path == "/arm":
            armed.update(given)
            return self.reply({})
        query = given["query"]
        kind, who = kind_of(query), program(self.client_address[1])
        mutation = "mutation" in query[:10]
        if armed.get("refuse"):
            armed["refuse"] -= 1
            time.sleep(self.waits(kind) / 1000 if holding["delays"] else 0)
            size = self.reply({"message": "the board is not answering for now"}, 502)
            return self.log(kind, who, began, size, 502)
        try:
            with lock:
                if mutation and armed.get("before"):
                    change(armed.pop("before"))
                globals()["world"] = world
                answer, status = answer_graphql(self.path, given), 200
                if mutation and armed.get("after"):
                    change(armed.pop("after"))
        except (Unsupported, KeyError, TypeError, ValueError) as error:
            answer, status = {"errors": [{"message": "loopback: %r" % error}]}, 400
            with open(root / "unserved", "a") as unserved:
                unserved.write("%r\n%s\n" % (error, query[:1500]))
        raw = json.dumps(answer).encode()
        if mutation and armed.pop("hold", False):
            self.log(kind + ", never answered", who, began, 0, 0)
            (root / "held").touch()
            # Long enough for whoever asked to be killed; then the connection ends unanswered.
            time.sleep(2)
            self.close_connection = True
            return
        # The answer's own making is part of the delay, never on top of it.
        if holding["delays"]:
            time.sleep(max(0, self.waits(kind) / 1000 - (time.time() - began)))
        self.log(kind, who, began, len(raw), status)
        self.reply(raw, status)


server = ThreadingHTTPServer(("127.0.0.1", 0), Board_)
server.daemon_threads = True
(root / "endpoint.partial").write_text("http://127.0.0.1:%d" % server.server_port)
os.replace(root / "endpoint.partial", root / "endpoint")
server.serve_forever()
