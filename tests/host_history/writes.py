"""The one-update approval timed on the real board, and what moves an item's version there.

    scripts/plan-store.sh python3 .../writes.py OWNER/REPOSITORY PROJECT_NUMBER [forms]      (from ai-orchestrator, which holds the token)

REAL WRITES, each allowed once by the manager for spike-board-launch: two throwaway issues it
creates, and nothing else. `forms` is the second round: three forms of the update's answer, in turn. It deletes both whatever happens, reads back that they are gone, and
stops at the first rate-limit refusal or under 1,000 points. Prints counts and durations.
"""
import http.client, json, os, pathlib, re, statistics, sys, time

(owner, name), number = sys.argv[1].split("/"), int(sys.argv[2])
here = pathlib.Path(__file__).resolve().parent
# The prototype's own selection, read out of the patch that holds it, so what is timed is what it sends.
patch = (here / "onetaskgraph.patch").read_text()
ITEM = " ".join(re.search(r'const %s: &str = r#"(.*?)"#;' % half, patch, re.S)[1] for half in ("PLAIN", "BOARD"))
COMMENTS = re.search(r'const COMMENTS: &str = "(.*?)";', patch)[1]
connection = http.client.HTTPSConnection("api.github.com", timeout=60)
left = made = 0


def ask(query, **variables):
    global left, made
    began = time.monotonic()
    connection.request("POST", "/graphql", json.dumps({"query": query, "variables": variables}), {"Authorization": "Bearer " + os.environ["GH_PROJECTS_TOKEN"], "User-Agent": "host-history", "Content-Type": "application/json"})
    answer = connection.getresponse()
    said = json.loads(answer.read())
    took = time.monotonic() - began
    left, made = int(answer.headers.get("x-ratelimit-remaining", left)), made + 1
    if said.get("errors") or answer.status != 200:
        raise RuntimeError(f"{answer.status}: {json.dumps(said)[:300]}")
    return said["data"], took


def write(query, **variables):
    if left < 1000:
        raise RuntimeError(f"stopped: {left} points left")
    time.sleep(2)
    return ask(query, **variables)


def show(what, times):
    print(f"{what:52} n {len(times):2}  median {statistics.median(times):.3f}  slowest {max(times):.3f}  fastest {min(times):.3f} s", flush=True)


LOOK = "updatedAt lastEditedAt edits:userContentEdits{totalCount} comments{totalCount} projectItems(first:3){nodes{id updatedAt}}"


def look(issue):
    node = ask("query($id:ID!){node(id:$id){... on Issue{%s}}}" % LOOK, id=issue)[0]["node"]
    return {"issue": node["updatedAt"], "body": node["lastEditedAt"], "edits": node["edits"]["totalCount"], "board item": max((i["updatedAt"] for i in node["projectItems"]["nodes"]), default=None)}


ADD = "mutation($input:AddCommentInput!){addComment(input:$input){subject{%s} commentEdge{node{id author{__typename login} createdAt updatedAt body url viewerDidAuthor}}}}"
FORMS = {"the comment alone": "id", "the document's text and comments": "... on Issue{id title body repository{nameWithOwner} %s}" % COMMENTS, "everything the store keeps of it": "... on Issue{%s body %s}" % (ITEM, COMMENTS)}
DELETE = "mutation($i:DeleteIssueCommentInput!){deleteIssueComment(input:$i){clientMutationId}}"


def forms(one):
    took = {name: [] for name in FORMS}
    for at in range(10):
        for name, selected in FORMS.items():
            data, seconds = write(ADD % selected, input={"subjectId": one, "body": f"Synthetic approval {at}. " * 30})
            took[name].append(seconds)
            write(DELETE, i={"id": data["addComment"]["commentEdge"]["node"]["id"]})
    for name, times in took.items():
        show(name, times)
        print(f"{'':10}over one second: {sum(t > 1 for t in times)} of {len(times)}; each: " + " ".join(f"{t:.2f}" for t in times))


about, _ = ask("query($o:String!,$n:String!,$p:Int!){repository(owner:$o,name:$n){id labels(first:1){nodes{id}}} repositoryOwner(login:$o){... on ProjectV2Owner{projectV2(number:$p){id field(name:\"Status\"){... on ProjectV2SingleSelectField{id options{id name}}}}}}}", o=owner, n=name, p=number)
board = about["repositoryOwner"]["projectV2"]
issues = []
BODY = "Synthetic text of a throwaway timing test. " * 1050
try:
    for at in range(1 if "forms" in sys.argv else 2):
        data, _ = write("mutation($i:CreateIssueInput!){createIssue(input:$i){issue{id number}}}", i={"repositoryId": about["repository"]["id"], "title": f"Throwaway timing test {at + 1}, safe to delete", "body": BODY if at == 0 else "Synthetic.", **({"projectV2Ids": [board["id"]]} if at == 0 else {})})
        issues.append(data["createIssue"]["issue"])
    if "forms" in sys.argv:
        forms(issues[0]["id"])
        raise SystemExit
    one, two = issues
    # The board files a new issue a moment after it exists.
    for _ in range(10):
        time.sleep(1)
        filed = ask("query($id:ID!){node(id:$id){... on Issue{projectItems(first:1){nodes{id}}}}}", id=one["id"])[0]["node"]["projectItems"]["nodes"]
        if filed:
            break
    item = filed[0]["id"]
    whole = "mutation($input:AddCommentInput!){addComment(input:$input){subject{... on Issue{%s body %s}} commentEdge{node{id author{__typename login} createdAt updatedAt body url viewerDidAuthor}}}}" % (ITEM, COMMENTS)
    added, deleted, shown = [], [], 0
    for at in range(10):
        data, took = write(whole, input={"subjectId": one["id"], "body": f"Synthetic approval {at}. " * 30})
        added.append(took)
        new, subject = data["addComment"]["commentEdge"]["node"], data["addComment"]["subject"]
        shown += subject["body"] == BODY and any(c["id"] == new["id"] and c["viewerDidAuthor"] for c in subject["comments"]["nodes"])
        if at < 9:
            deleted.append(write("mutation($i:DeleteIssueCommentInput!){deleteIssueComment(input:$i){clientMutationId}}", i={"id": new["id"]})[1])
    show("add a comment, answered with the document", added)
    print(f"  the answer held the document's body and the new comment in {shown} of 10")
    edited = [write("mutation($i:UpdateIssueCommentInput!){updateIssueComment(input:$i){issueComment{id body issue{%s body %s}}}}" % (ITEM, COMMENTS), i={"id": new["id"], "body": f"Synthetic again {at}. " * 30})[1] for at in range(10)]
    show("edit a comment, answered with the document", edited)
    labels = about["repository"]["labels"]["nodes"]
    done = next(o["id"] for o in board["field"]["options"] if o["name"].lower() == "done")
    steps = [
        ("the title edited", "mutation($i:UpdateIssueInput!){updateIssue(input:$i){issue{id}}}", {"id": one["id"], "title": "Throwaway timing test 1 again, safe to delete"}),
        ("the body edited", "mutation($i:UpdateIssueInput!){updateIssue(input:$i){issue{id}}}", {"id": one["id"], "body": BODY + "x"}),
        ("the body put back as it was", "mutation($i:UpdateIssueInput!){updateIssue(input:$i){issue{id}}}", {"id": one["id"], "body": BODY}),
        ("the board status set", "mutation($i:UpdateProjectV2ItemFieldValueInput!){updateProjectV2ItemFieldValue(input:$i){projectV2Item{id}}}", {"projectId": board["id"], "itemId": item, "fieldId": board["field"]["id"], "value": {"singleSelectOptionId": done}}),
        ("a dependency added", "mutation($i:AddBlockedByInput!){addBlockedBy(input:$i){issue{id}}}", {"issueId": one["id"], "blockingIssueId": two["id"]}),
        ("a dependency removed", "mutation($i:RemoveBlockedByInput!){removeBlockedBy(input:$i){issue{id}}}", {"issueId": one["id"], "blockingIssueId": two["id"]}),
        ("a comment edited", "mutation($i:UpdateIssueCommentInput!){updateIssueComment(input:$i){issueComment{id}}}", {"id": new["id"], "body": "Synthetic."}),
        ("a comment deleted", "mutation($i:DeleteIssueCommentInput!){deleteIssueComment(input:$i){clientMutationId}}", {"id": new["id"]}),
    ]
    if labels:
        steps.append(("a label added", "mutation($i:AddLabelsToLabelableInput!){addLabelsToLabelable(input:$i){clientMutationId}}", {"labelableId": one["id"], "labelIds": [labels[0]["id"]]}))
    steps.append(("closed", "mutation($i:CloseIssueInput!){closeIssue(input:$i){issue{id}}}", {"issueId": one["id"]}))
    before = look(one["id"])
    print(f"what moved{'':22}" + "".join(f"{key:>12}" for key in before))
    for what, query, given in steps:
        write(query, i=given)
        after = look(one["id"])
        print(f"  {what:30}" + "".join(f"{'moved' if after[key] != before[key] else '-':>12}" for key in before), flush=True)
        before = after
except Exception as why:
    print("STOPPED:", why)
finally:
    for issue in reversed(issues):
        try:
            time.sleep(2)
            ask("mutation($i:DeleteIssueInput!){deleteIssue(input:$i){clientMutationId}}", i={"issueId": issue["id"]})
        except Exception as why:
            print(f"#{issue['number']} was NOT deleted: {why}")
            ask("mutation($i:CloseIssueInput!){closeIssue(input:$i){issue{id}}}", i={"issueId": issue["id"], "stateReason": "NOT_PLANNED"})
    for issue in issues:
        connection.request("GET", f"/repos/{owner}/{name}/issues/{issue['number']}", None, {"Authorization": "Bearer " + os.environ["GH_PROJECTS_TOKEN"], "User-Agent": "host-history"})
        answer = connection.getresponse()
        answer.read()
        made += 1
        print(f"#{issue['number']} reads back as {answer.status} {answer.reason}")
    print(f"load {os.getloadavg()[0]:.1f}; requests made: {made}; points left: {left}")
