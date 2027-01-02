"""One GitHub for a measured command: every answer as late as GitHub's is, every request logged.

    front.py DIR SEED SCHEMA       publishes DIR/endpoint; logs to DIR/requests.jsonl

It answers what `onevcs` asks of repositories — `GET /repos/O/N` and the one GraphQL question
about several — from `facts.json` in DIR, read at each request so a journey changes what GitHub
says by replacing it, and hands a board's requests to `tests/e2e/github_world.py`:

    {"visibility": {"O/N": "public" | "private" | "silent"}, "required": {"O/N": ["check"]},
     "board": "answers" | "refuses" | "refuses-create" | "refuses-fields" | "loses-create",
     "holds": null | "asked" | "creating", "read_ms": 570, "question_ms": 710}

A repository it does not name is public and requires `test`. "silent" is a GitHub that fails to
answer about that one. `question_ms` is how late an answer about several repositories is, and
`read_ms` any other. A board refuses with a 502: every request, a task's create alone, or the
write of a filed task's fields alone; one that "loses-create" files the task and answers a 502 all
the same. `asked` appears in DIR as a request to the board arrives, ahead of its delay, and
`creating` as a create does; the one `holds` names is answered only once `holds` names it no more.
Each line of the log is `{"arrived", "ended", "path", "asks"}`, in seconds since the epoch.
"""
import http.client, json, os, pathlib, re, subprocess, sys, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

root, seed, schema = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
world = pathlib.Path(__file__).resolve().parent.parent / "e2e" / "github_world.py"
logging = threading.Lock()
ASKED = re.compile(r' ([vr]\d+): repository\(owner: "([\w.-]+)", name: "([\w.-]+)"\) \{ (visibility|\.\.\.Required) \}')


def facts():
    return json.loads((root / "facts.json").read_text())


def board():
    """`github_world.py`, which ends with this process."""
    at = root / "board"
    at.mkdir()
    ends = lambda: __import__("ctypes").CDLL(None).prctl(1, 15)
    subprocess.Popen([sys.executable, str(world), str(at), seed, schema], stderr=subprocess.DEVNULL, preexec_fn=ends)
    while not (at / "endpoint").exists():
        time.sleep(0.01)
    return urllib.parse.urlparse((at / "endpoint").read_text())


def together(query, said):
    """The one question about several repositories, each answered under its own alias."""
    data, errors = {}, []
    for alias, owner, name, selection in ASKED.findall(query):
        slug = f"{owner}/{name}"
        if selection == "visibility":
            held = said["visibility"].get(slug, "public")
            data[alias] = None if held == "silent" else {"visibility": held.upper()}
            if held == "silent":
                errors.append({"path": [alias], "message": "Something went wrong while executing your query."})
            continue
        rules = [{"type": "REQUIRED_STATUS_CHECKS", "parameters": {"requiredStatusChecks": [{"context": check} for check in said["required"].get(slug, ["test"])]}}]
        data[alias] = {"viewerCanAdminister": True, "defaultBranchRef": {"name": "main", "branchProtectionRule": None,
                       "rules": {"pageInfo": {"hasNextPage": False}, "nodes": rules}}}
    return {"data": data, **({"errors": errors} if errors else {})}


def rest(path, said):
    """The reads a release before the one question makes of each repository."""
    if named := re.fullmatch(r"/repos/([\w.-]+/[\w.-]+)", path):
        held = said["visibility"].get(named[1], "public")
        if held == "silent":
            return 502, {"message": "Server Error"}
        return 200, {"full_name": named[1], "private": held != "public", "visibility": held, "default_branch": "main"}
    if named := re.fullmatch(r"/repos/([\w.-]+/[\w.-]+)/rules/branches/main", path):
        checks = [{"context": check} for check in said["required"].get(named[1], ["test"])]
        return 200, [{"type": "required_status_checks", "parameters": {"required_status_checks": checks}}]
    if "/protection/" in path:
        return 404, {"message": "Branch not protected"}
    return 404, {"message": "not served here: " + path}


def relayed(method, path, body):
    connection = http.client.HTTPConnection(boards.hostname, boards.port, timeout=60)
    connection.request(method, path, body, {"Content-Type": "application/json"})
    answer = connection.getresponse()
    return answer.status, answer.read()


class Front(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, body):
        arrived, said = time.time(), facts()
        query = json.loads(body).get("query", "") if body else ""
        asked = [selection for *_, selection in ASKED.findall(query)] if self.path == "/graphql" else []
        boarded, creates = self.path.startswith("/board/"), "createIssue(" in query
        refused = said["board"] == "refuses" or (said["board"] == "refuses-create" and creates) \
            or (said["board"] == "refuses-fields" and "updateProjectV2ItemFieldValue(" in query)
        for name, met in (("asked", boarded), ("creating", creates)):
            if met:
                (root / name).touch()
                while facts().get("holds") == name:
                    time.sleep(0.01)
        time.sleep(said["question_ms" if len(asked) > 1 else "read_ms"] / 1000)
        if asked:
            status, out = 200, together(query, said)
        elif boarded and refused:
            status, out = 502, {"message": "the board is not answering"}
        elif boarded:
            status, out = relayed(self.command, self.path, body)
            if creates and said["board"] == "loses-create":
                status, out = 502, {"message": "the board's answer was lost"}
        elif self.path == "/state":
            status, out = relayed(self.command, self.path, body)
        else:
            status, out = rest(self.path, said)
        raw = out if isinstance(out, bytes) else json.dumps(out).encode()
        if self.path != "/state":
            what = f"{asked.count('visibility')} visibility, {asked.count('...Required')} required" if asked else query.strip()[:60]
            with logging, open(root / "requests.jsonl", "a") as log:
                log.write(json.dumps({"arrived": arrived, "ended": time.time(), "path": self.path, "asks": what}) + "\n")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        self.answer(None)

    def do_POST(self):
        self.answer(self.rfile.read(int(self.headers.get("Content-Length", "0"))))


boards = board()
server = ThreadingHTTPServer(("127.0.0.1", 0), Front)
server.daemon_threads = True
staged = root / "endpoint.partial"
staged.write_text("http://127.0.0.1:%d" % server.server_port)
os.replace(staged, root / "endpoint")
server.serve_forever()
