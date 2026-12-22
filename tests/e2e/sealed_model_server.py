"""A scripted model server for the sealed relay journeys: the only thing that
stands in for a paid model, behind the real Claude Code and Codex CLIs.

It speaks just enough of Anthropic's Messages API (`POST /v1/messages`,
streaming and not) and OpenAI's Responses API (`POST /v1/responses`, streamed)
for one scripted turn: each request is answered with the next command of the
script as a shell tool call, counted by the tool results the request already
carries, and once the script is spent with a closing message. Every request is
appended to `<dir>/requests.jsonl`.

Run as `python3 sealed_model_server.py <dir>`: it reads `<dir>/script.json`
(`{"commands": [...], "final": "..."}`), binds 127.0.0.1 on a free port,
writes the port to `<dir>/port`, and for Codex — which reaches OpenAI over TLS
alone — also serves an HTTPS proxy on a second port, written to
`<dir>/proxy-port`, that terminates `CONNECT` with a certificate for any host
signed by `<dir>/ca.pem` (made here with openssl) and answers inside it.

A script naming `roles` instead answers each request as one party of a
conversation, over as many turns as it is asked: `{"roles": [...]}`, each role
`{"name": "...", "api": "anthropic" | "openai", "marker": "...", "command":
"...", "finals": [...]}`. A request is the first role's whose `api` it was sent
to and whose `marker`, where it names one, the request's body holds. A request
opening a turn — its last assistant item words rather than a tool call — is
answered with the role's command, and a request carrying that command's result
with the role's next final, the finals taken in order across the whole run and
cycled; a role naming no `command` answers every request with its next final.
Each answer is appended to `<dir>/answers.jsonl`: the role, how many tool
results the conversation already held, and what was answered.

A script naming `target: true` also serves a plain HTTP server on 127.0.0.2,
which no configuration names, writing its port to `<dir>/target-port`: every
request it receives is appended to `<dir>/target.jsonl` and answered `reached`.
"""

import http.server
import json
import os
import socket
import socketserver
import ssl
import subprocess
import sys
import threading

DIR = sys.argv[1]
SCRIPT = json.load(open(os.path.join(DIR, "script.json")))
LOG = os.path.join(DIR, "requests.jsonl")
LOCK = threading.Lock()


def validate_roles(roles):
    """Refuse a `roles` script by what is wrong with it, before any request is answered."""
    if not isinstance(roles, list) or not roles:
        sys.exit("script.json: `roles` must be a non-empty list")
    for index, role in enumerate(roles):
        where = "script.json: roles[%d]" % index
        if not isinstance(role, dict):
            sys.exit("%s must be an object" % where)
        if not isinstance(role.get("name"), str) or not role["name"]:
            sys.exit("%s: `name` must be a non-empty string" % where)
        if role.get("api") not in ("anthropic", "openai"):
            sys.exit("%s: `api` must be \"anthropic\" or \"openai\"" % where)
        for key in ("marker", "command"):
            if key in role and not isinstance(role[key], str):
                sys.exit("%s: `%s` must be a string" % (where, key))
        finals = role.get("finals")
        if not isinstance(finals, list) or not finals or not all(isinstance(final, str) for final in finals):
            sys.exit("%s: `finals` must be a non-empty list of strings" % where)


if "roles" in SCRIPT:
    validate_roles(SCRIPT["roles"])


def log(entry):
    with LOCK, open(LOG, "a") as out:
        out.write(json.dumps(entry) + "\n")


def anthropic_results(body):
    return sum(
        1
        for message in body.get("messages", [])
        if isinstance(message.get("content"), list)
        for block in message["content"]
        if block.get("type") == "tool_result"
    )


def openai_results(body):
    items = body.get("input", [])
    if not isinstance(items, list):
        return 0
    return sum(1 for item in items if isinstance(item, dict) and item.get("type") == "function_call_output")


def step(done):
    commands = SCRIPT.get("commands", [])
    if done < len(commands):
        return ("tool", commands[done])
    return ("text", SCRIPT.get("final", "Done."))


FINALS = {}


def role_step(api, body, done, mid_turn):
    """The answer the role `body` belongs to gives a request holding `done` tool
    results: its command where the request opens a turn, its next final where it
    carries the command's result."""
    text = json.dumps(body)
    role = next(
        (role for role in SCRIPT["roles"] if role["api"] == api and role.get("marker", "") in text),
        None,
    )
    if role is None:
        raise LookupError("no role of script.json answers this %s request" % api)
    if not mid_turn and role.get("command"):
        answer = ("tool", role["command"])
    else:
        with LOCK:
            taken = FINALS.get(role["name"], 0)
            FINALS[role["name"]] = taken + 1
        finals = role["finals"]
        answer = ("text", finals[taken % len(finals)])
    with LOCK, open(os.path.join(DIR, "answers.jsonl"), "a") as out:
        out.write(json.dumps({"role": role["name"], "results": done, "answer": answer[0], "value": answer[1]}) + "\n")
    return answer


def anthropic_mid_turn(body):
    """Whether the conversation's last assistant message called a tool: the request
    carries that call's result, whatever the CLI added after it."""
    for message in reversed(body.get("messages", [])):
        if isinstance(message, dict) and message.get("role") == "assistant":
            content = message.get("content")
            return isinstance(content, list) and any(
                isinstance(block, dict) and block.get("type") == "tool_use" for block in content
            )
    return False


def openai_mid_turn(body):
    """The same, for a Responses API input: its last call or assistant message."""
    items = body.get("input", [])
    if not isinstance(items, list):
        return False
    for item in reversed(items):
        if not isinstance(item, dict):
            continue
        if item.get("type") == "function_call":
            return True
        if item.get("type") == "message" and item.get("role") == "assistant":
            return False
    return False


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def send(self, status, body, content_type="application/json"):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(status)
        self.send_header("content-type", content_type)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        log({"method": "GET", "path": self.path})
        self.send(200, json.dumps({"data": [], "object": "list"}))

    def do_HEAD(self):
        self.send(200, b"")

    def do_POST(self):
        length = int(self.headers.get("content-length", "0"))
        raw = self.rfile.read(length) if length else b""
        try:
            body = json.loads(raw or b"{}")
        except ValueError:
            body = {}
        path = self.path.split("?")[0]
        log({"method": "POST", "path": path, "body": body})
        if path.endswith("/v1/messages/count_tokens"):
            return self.send(200, json.dumps({"input_tokens": 1}))
        try:
            if path.endswith("/v1/messages"):
                return self.anthropic(body)
            if path.endswith("/responses"):
                return self.openai(body)
        except LookupError as refused:
            log({"refused": str(refused)})
            return self.send(500, json.dumps({"error": {"type": "api_error", "message": str(refused)}}))
        self.send(200, json.dumps({}))

    def anthropic(self, body):
        # A request carrying no tools is the CLI's own side call — a title, a
        # summary — answered with words and counted against nothing.
        if not body.get("tools"):
            kind, value = ("text", "ok")
        elif "roles" in SCRIPT:
            kind, value = role_step("anthropic", body, anthropic_results(body), anthropic_mid_turn(body))
        else:
            kind, value = step(anthropic_results(body))
        model = body.get("model", "claude-scripted")
        usage = {"input_tokens": 1, "output_tokens": 1}
        if kind == "tool":
            block = {"type": "tool_use", "id": "toolu_%d" % anthropic_results(body), "name": "Bash", "input": {"command": value, "description": "run it"}}
            stop = "tool_use"
        else:
            block = {"type": "text", "text": value}
            stop = "end_turn"
        if not body.get("stream"):
            return self.send(200, json.dumps({"id": "msg_1", "type": "message", "role": "assistant", "model": model, "content": [block], "stop_reason": stop, "stop_sequence": None, "usage": usage}))
        events = [("message_start", {"type": "message_start", "message": {"id": "msg_1", "type": "message", "role": "assistant", "model": model, "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}})]
        if kind == "tool":
            events.append(("content_block_start", {"type": "content_block_start", "index": 0, "content_block": dict(block, input={})}))
            events.append(("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}}))
        else:
            events.append(("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}))
            events.append(("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": value}}))
        events.append(("content_block_stop", {"type": "content_block_stop", "index": 0}))
        events.append(("message_delta", {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 1}}))
        events.append(("message_stop", {"type": "message_stop"}))
        self.stream("".join("event: %s\ndata: %s\n\n" % (name, json.dumps(data)) for name, data in events))

    def openai(self, body):
        done = openai_results(body)
        if "roles" in SCRIPT:
            kind, value = role_step("openai", body, done, openai_mid_turn(body))
        else:
            kind, value = step(done)
        response = {"id": "resp_%d" % done, "object": "response", "status": "completed", "model": body.get("model", "gpt-scripted"), "output": []}
        if kind == "tool":
            item = {"type": "function_call", "id": "fc_%d" % done, "call_id": "call_%d" % done, "name": "exec_command", "arguments": json.dumps({"cmd": value, "login": False, "yield_time_ms": 30000}), "status": "completed"}
        else:
            item = {"type": "message", "id": "msg_%d" % done, "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": value, "annotations": []}]}
        usage = {"input_tokens": 1, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 2}
        events = [
            {"type": "response.created", "response": dict(response, status="in_progress")},
            {"type": "response.output_item.added", "output_index": 0, "item": item},
            {"type": "response.output_item.done", "output_index": 0, "item": item},
            {"type": "response.completed", "response": dict(response, output=[item], usage=usage)},
        ]
        self.stream("".join("event: %s\ndata: %s\n\n" % (event["type"], json.dumps(event)) for event in events))

    def stream(self, text):
        data = text.encode()
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("cache-control", "no-cache")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        self.wfile.flush()


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


def certificate_for(host):
    """A leaf certificate for `host`, signed by this server's own authority."""
    key = os.path.join(DIR, "leaf.key")
    cert = os.path.join(DIR, "leaf-%s.pem" % host)
    if not os.path.exists(cert):
        csr = os.path.join(DIR, "leaf-%s.csr" % host)
        ext = os.path.join(DIR, "leaf-%s.ext" % host)
        with open(ext, "w") as out:
            out.write("subjectAltName=DNS:%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n" % host)
        subprocess.run(["openssl", "req", "-new", "-key", key, "-subj", "/CN=%s" % host, "-out", csr], check=True, capture_output=True)
        subprocess.run(["openssl", "x509", "-req", "-in", csr, "-CA", os.path.join(DIR, "ca.pem"), "-CAkey", os.path.join(DIR, "ca.key"), "-CAcreateserial", "-days", "2", "-extfile", ext, "-out", cert], check=True, capture_output=True)
    return cert, key


def make_authority():
    ca_key, ca = os.path.join(DIR, "ca.key"), os.path.join(DIR, "ca.pem")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", ca_key, "-out", ca, "-subj", "/CN=sealed journeys", "-days", "2", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign"], check=True, capture_output=True)
    subprocess.run(["openssl", "genrsa", "-out", os.path.join(DIR, "leaf.key"), "2048"], check=True, capture_output=True)


class Proxy(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True
    allow_reuse_address = True


class ProxyHandler(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline().decode("latin-1")
        while self.rfile.readline() not in (b"\r\n", b"\n", b""):
            pass
        parts = line.split()
        if len(parts) < 2 or parts[0] != "CONNECT":
            return
        host = parts[1].split(":")[0]
        log({"method": "CONNECT", "host": host})
        self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
        self.wfile.flush()
        cert, key = certificate_for(host)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        context.set_alpn_protocols(["http/1.1"])
        tls = context.wrap_socket(self.connection, server_side=True)
        Handler(tls, self.client_address, HTTP_SERVER)


class TargetHandler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_GET(self):
        with LOCK, open(os.path.join(DIR, "target.jsonl"), "a") as out:
            out.write(json.dumps({"path": self.path}) + "\n")
        data = b"reached\n"
        self.send_response(200)
        self.send_header("content-type", "text/plain")
        self.send_header("content-length", str(len(data)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(data)


def publish_port(name, port):
    with open(os.path.join(DIR, name + ".partial"), "w") as out:
        out.write(str(port))
    os.replace(os.path.join(DIR, name + ".partial"), os.path.join(DIR, name))


if SCRIPT.get("target"):
    TARGET = Server(("127.0.0.2", 0), TargetHandler)
    threading.Thread(target=TARGET.serve_forever, daemon=True).start()
    publish_port("target-port", TARGET.server_address[1])

make_authority()
HTTP_SERVER = Server(("127.0.0.1", 0), Handler)
PROXY = Proxy(("127.0.0.1", 0), ProxyHandler)
threading.Thread(target=PROXY.serve_forever, daemon=True).start()
with open(os.path.join(DIR, "proxy-port.partial"), "w") as out:
    out.write(str(PROXY.server_address[1]))
os.replace(os.path.join(DIR, "proxy-port.partial"), os.path.join(DIR, "proxy-port"))
with open(os.path.join(DIR, "port.partial"), "w") as out:
    out.write(str(HTTP_SERVER.server_address[1]))
os.replace(os.path.join(DIR, "port.partial"), os.path.join(DIR, "port"))
HTTP_SERVER.serve_forever()
