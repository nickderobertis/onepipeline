"""One GitHub for a measured command: every answer the same delay late, every request logged
with when it arrived and when it was answered, so requests side by side are told from serial.

    front.py DIR SCHEMA          publishes DIR/endpoint; logs to DIR/requests, one line a request

It answers what a plan check asks of a repository itself — `GET /repos/O/N`, its branch rules and
classic protection, and one GraphQL document asking all of that of many repositories — and hands
the rest to the two loopbacks the journeys use, which answer at once: `/board/N/graphql` to
`tests/e2e/github_world.py`, anything else to `tests/e2e/github_loopback.py`.
"""
import concurrent.futures, http.client, json, os, pathlib, re, shutil, subprocess, sys, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

root, schema = pathlib.Path(sys.argv[1]), sys.argv[2]
tests = pathlib.Path(__file__).resolve().parent.parent
delay = float(os.environ.get("GITHUB_LOOPBACK_DELAY_SECONDS", "0"))
# One question about many repositories takes the host longer than a question about one.
question = float(os.environ.get("HOST_HISTORY_QUESTION_MS", delay * 1000)) / 1000
visibility = float(os.environ.get("HOST_HISTORY_VISIBILITY_MS", delay * 1000)) / 1000
refused = os.environ.get("HOST_HISTORY_BOARD_REFUSES") == "1"
lock = threading.Lock()
last = 0.0
RULES = [{"type": "required_status_checks", "parameters": {
    "strict_required_status_checks_policy": False, "required_status_checks": [{"context": "test"}]}}]


CHILDREN = {}
# A child ends with the thread that started it, so one thread that never ends starts them all.
STARTER = concurrent.futures.ThreadPoolExecutor(1)


def child(name, *args):
    at = root / name
    if name in CHILDREN:
        CHILDREN[name].kill()
        CHILDREN[name].wait()
        shutil.rmtree(at)
    at.mkdir()
    CHILDREN[name] = subprocess.Popen([sys.executable, str(tests / "e2e" / name), str(at), *args], stderr=subprocess.DEVNULL,
                     env={k: v for k, v in os.environ.items() if not k.startswith("GITHUB_LOOPBACK")},
                     preexec_fn=lambda: __import__("ctypes").CDLL(None).prctl(1, 15))
    while not (at / "endpoint").exists():
        time.sleep(0.01)
    return urllib.parse.urlparse((at / "endpoint").read_text())


seed = {"owner": "synthetic", "repositories": {**{"synthetic/r%d" % n: "public" for n in range(20)}, "synthetic/plans": "public"},
        "boards": {"1": {"public": True, "priority": True}},
        "issues": [{"id": "home", "repository": "synthetic/plans", "title": "Human work", "board": 1, "status": "Todo", "parent": None,
                    "body": "## Plan\n- Work for people.\n\n<!-- onetaskgraph.metadata\n{}\n-->"}]}
(root / "seed.json").write_text(json.dumps(seed))
world = STARTER.submit(child, "github_world.py", str(root / "seed.json"), schema).result()
other = STARTER.submit(child, "github_loopback.py").result()


def repositories(query, variables):
    """The batched question: `rN: repository(owner:.., name:..)`, each answered whole."""
    data = {}
    for alias, owner, name in re.findall(r'(r\d+)\s*:\s*repository\(owner:\s*"([^"]+)",\s*name:\s*"([^"]+)"\)', query):
        data[alias] = {"nameWithOwner": owner + "/" + name, "visibility": "PUBLIC", "defaultBranchRef": {
            "rules": {"nodes": [{"type": "REQUIRED_STATUS_CHECKS", "parameters": {"requiredStatusChecks": [{"context": "test"}]}}]},
            "branchProtectionRule": None}}
    return {"data": data}


class Front(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, body):
        global last
        if self.path == "/quiet":
            # Answers once nothing has been asked for a second.
            while time.time() - last < 1:
                time.sleep(0.05)
            self.path = "/set-up"
        else:
            last = time.time() + delay
        began = time.time()
        # A pass that only counts asks for no delay.
        time.sleep(0 if (root / "counting").exists() or (root / "setting-up").exists() else question if body and b"branchProtectionRule" in body else visibility if body and b"r0: repository(" in body else delay)
        path = self.path
        if path in ("/setting-up", "/set-up", "/fresh-board"):
            global world
            if path == "/fresh-board":
                world = STARTER.submit(child, "github_world.py", str(root / "seed.json"), schema).result()
            else:
                (root / "setting-up").touch() if path == "/setting-up" else (root / "setting-up").unlink(missing_ok=True)
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if named := re.fullmatch(r"/repos/([\w.-]+)/([\w.-]+)", path):
            out = 200, {"full_name": named[1] + "/" + named[2], "name": named[2], "private": False, "visibility": "public", "default_branch": "main"}
        elif re.fullmatch(r"/repos/[\w.-]+/[\w.-]+/rules/branches/main", path):
            out = 200, RULES
        elif "/protection/" in path:
            out = 404, {"message": "Branch not protected", "status": "404"}
        elif path == "/graphql" and body and b"r0: repository(" in body:
            asked = json.loads(body)
            out = 200, repositories(asked["query"], asked.get("variables"))
        elif path.startswith("/board/") and b"viewer{login}" in body:
            out = 200, {"data": {"viewer": {"login": "synthetic"}, "actualCost": {"cost": 1}, "rateLimit": {"cost": 1, "remaining": 4999, "resetAt": "2026-12-31T23:59:59Z", "limit": 5000}}}
        elif path.startswith("/board/") and b"addComment(input:$input)" in body:
            given = json.loads(body)["variables"]["input"]
            out = 200, {"data": {"addComment": {"subject": {"id": given["subjectId"]}, "commentEdge": {"node": {
                "id": "IC_1", "author": {"__typename": "User", "login": "synthetic"}, "createdAt": "2026-12-31T00:00:00Z", "updatedAt": "2026-12-31T00:00:00Z",
                "body": given["body"], "url": "https://github.com/synthetic/plans/issues/3#issuecomment-1"}}}}}
        elif refused and path.startswith("/board/"):
            out = 502, {"errors": [{"message": "the board is not answering for now"}]}
        else:
            at = world if path.startswith("/board/") else other
            relay = http.client.HTTPConnection(at.hostname, at.port, timeout=60)
            relay.request(self.command, path, body, {"Content-Type": "application/json"})
            got = relay.getresponse()
            out = got.status, got.read()
            if got.status == 400:
                with open(root / "unserved", "ab") as unserved:
                    unserved.write(out[1][:300] + b" " + body[:1500] + b"\n")
        raw = out[1] if isinstance(out[1], bytes) else json.dumps(out[1]).encode()
        with lock, open(root / "requests", "a") as log:
            query = json.loads(body).get("query", "") if body else ""
            top = re.sub(r"\$\w+:[^,)]*[,)]?|\([^()]*\)", " ", query[query.find("{"):][:400])
            what = ("mutation:" if "mutation" in query[:40] else "read:") + ",".join(re.findall(r"(?:\w+\s*:\s*)?(\w+)", top)[:2])
            log.write("%s %s %.4f %.4f %s\n" % (self.command, path, began, time.time(), what))
        self.send_response(out[0])
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        self.answer(None)

    def do_POST(self):
        self.answer(self.rfile.read(int(self.headers.get("Content-Length", "0"))))


server = ThreadingHTTPServer(("127.0.0.1", 0), Front)
server.daemon_threads = True
(root / "endpoint.partial").write_text("http://127.0.0.1:%d" % server.server_port)
os.replace(root / "endpoint.partial", root / "endpoint")
server.serve_forever()
