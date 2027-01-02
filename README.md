# onepipeline

![the stderr of onepipeline start --attach driving a six-node plan until it pauses on a human approval, then of onepipeline watch --until settled following the run on once that approval is attested: node-ready, node-dispatched and node-settled lines arriving as each node runs, each decision-pending line clearing once its approval is attested, and a closing line reading watch tracked-release settled](screenshots/images/demo.gif) <!-- llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the hero renders the same
run the hash-gated stills come from, and a GIF is not byte-reproducible, so it is
deliberately the one image with no hash gate. `screenshots/AGENTS.md` holds that ruling
and what to re-render on. -->

Execute a task DAG over [`oneagentgraph`](https://github.com/nickderobertis/oneagentgraph)
and [`onevcs`](https://github.com/nickderobertis/onevcs), merging their event
streams into one.

`onepipeline` is the composition layer. It executes a plan — a dependency graph
mixing direct agent nodes, repository lifecycle nodes, and explicit human actions
— continuously, dispatching each node the moment its dependencies
settle, through a pluggable **executor seam**, and keeps a live channel open to
the planner supervising the run. The plan itself lives in
[`onetaskgraph`](https://github.com/nickderobertis/onetaskgraph): a run is
launched by naming a project of whichever backend you already track work in, so
a plan is something you can open, edit and share without this harness in the
loop. The
agents come from `oneagentgraph`; the clones, worktrees, publications, and
change requests come from `onevcs`. Nothing here verifies a change: that is the
repository's own merge path — the host's required checks where a change
publishes remotely, and the repository's `pre-push` hook at the publishing push
where it publishes locally. Dependency direction is one-way: neither sibling
depends on this crate.

The public types, traits, config schemas, and CLI surface are the approved
contract in [`docs/contract.md`](docs/contract.md), compiled — and implemented
behind it. `onevcs` is **linked and called**: sessions, publication, and a
session's event stream are library calls, so what a publication did is a typed
value rather than a line of prose to parse. `oneagentgraph` is still run as a
CLI, so a build of it that refuses will make the dispatches this crate starts
refuse too; the composition layer itself is complete.

## Install

```bash
pip install onepipeline-cli      # prebuilt binary, no Rust toolchain
npm install -g onepipeline-cli   # the same binary, via npm (Node.js 22.15+ or 23.11+)
cargo install onepipeline        # from crates.io, compiled locally
```

To install a revision that has not been released yet — which today is every
revision, since the crate depends on its siblings by git and a git dependency
cannot be published — build it from the repository:

```bash
cargo install --git https://github.com/nickderobertis/onepipeline onepipeline --locked
```

The package name is not optional: `cargo install --git` searches the whole
repository, and this one also carries the `onepipeline-testfakes` test harness,
so an unqualified command fails with `multiple packages with binaries found`.

Prebuilt archives for Linux (x86-64, arm64), macOS (Apple silicon), and Windows
(x86-64) are attached to every release, with `sha256` checksums; PyPI and npm
carry the same platforms. arm64 Linux builds are supported again, built natively
on an arm64 runner. Intel macOS builds are discontinued: on an Intel Mac, build
from source with the command above.

## How the npm launcher is published

`npm install -g onepipeline-cli` installs a launcher that carries no binary. The
binary lives in a per-platform package the launcher pins to an exact version and
npm installs as an *optional* dependency — and **an install silently skips an
optional dependency it cannot resolve**, leaving an `onepipeline` on `PATH` with
nothing to run.

**`npm publish` exiting 0 means the registry accepted the upload, not that it
serves the version.** The gap was measured at 75 seconds on one release, around
eight minutes on another, and past ten minutes on two of v0.80.0's packages. So
the order a release publishes in is not the order the registry becomes able to
answer in, and offering the launcher on the strength of five exit codes is what
put a broken install in front of users for a window after each release.

`scripts/publish-npm.sh` therefore asks the registry rather than the exit code:
it does not return until the version it just published is served, and it refuses
to publish any package before the exact versions that package's own manifest
pins are served, waiting at most `PUBLISH_NPM_AWAIT_BUDGET` seconds (fifteen
minutes by default) in all. A job that gives up has still published, and its
re-run keeps what npm took rather than publishing it again. Each platform's
build job then installs its own platform package from npm and starts it on that
OS, and `publish` installs and starts the launcher, so a release that would ship
that window is red rather than green.

## Release outcome

Every release attaches **`release-outcome.json`** to its GitHub Release. It
answers one question in three states, so a consumer can tell a publication that
was verified from one that was not without opening a job log:

- `nothing-shipped` — no publish step ran, so no artifact can have reached a
  registry. A publish that *failed* does not say this: it may have published
  part of what it was given, so it reads as `shipped-unverified`.
- `shipped-unverified` — artifacts are public, and installing one of them was
  not proven to work.
- `shipped-verified` — every artifact taking part in the release published *and*
  installed and ran on every platform it declares a package for.

Ask for it by URL. No credential, and `latest` needs no version:

```bash
curl -fsSL https://github.com/nickderobertis/onepipeline/releases/latest/download/release-outcome.json
curl -fsSL https://github.com/nickderobertis/onepipeline/releases/download/v1.2.3/release-outcome.json
```

```json
{
  "schema_version": 1,
  "version": "1.2.3",
  "outcome": "shipped-unverified",
  "run_url": "https://github.com/nickderobertis/onepipeline/actions/runs/1",
  "targets": [
    { "id": "crate:onepipeline", "outcome": "shipped-verified", "published": "success", "verified": "success" },
    { "id": "pypi:onepipeline-cli", "outcome": "shipped-verified", "published": "success", "verified": "success" },
    { "id": "npm:onepipeline-cli", "outcome": "shipped-unverified", "published": "success", "verified": "failure" }
  ]
}
```

Each `id` is the registry-qualified identifier
[`release-targets.toml`](release-targets.toml) declares and
`scripts/release-probe.sh` answers for, so the two are asked in the same
vocabulary — the probe says *which version* a registry serves, and this says
*whether anything proved it works*. `schema_version` changes only alongside the
golden records under `npm/test/golden/`.

The middle state is the one that matters, and it is why verification is not a
workflow of its own: a workflow whose green meant only that the publishing steps
exited without error would have been green for every release whose npm launcher
could not start.

## Where a plan lives

A plan is one **onetaskgraph project**, and a node is one task in it. A run is
launched by naming that project's qualified id:

```bash
onepipeline start plans:tracked-release
```

Which backend that store is — a folder of Markdown, Linear, GitHub Projects — is
onetaskgraph's own configuration, discovered from the directory you launch in:

```yaml
# onetaskgraph.yaml
sources:
  plans:
    plugin: local-md
    config: { root: ./plans }
```

A qualified id reads its tasks from the source it names, whatever the store's
`default_sources` (or `ONETASKGRAPH_DEFAULT_SOURCES`) are, and each member project
the home names joins from its own source.

`examples/plan-store/` is a complete store of that shape, holding the two example
plans this repository ships. Nothing here special-cases a remote source, so a
`local-md` project runs directly — author locally, run it, and copy it up only
when it should become durable.

A plan kept in one Linear issue launches like any other. Configure the `linear`
source with `plans: issue` and name that issue's id: its sub-issues are the plan's
tasks, except that one whose metadata records `onetaskgraph.title_template` is one of
its documents and never a node. A sub-issue's title never decides which it is: one
titled `DESIGN: …` without that key is a task. Every settlement, published change and
the plan's own status is written back to those issues:

```bash
onepipeline start <source>:<plan-issue-id>
```

The mapping is [`docs/contract.md`](docs/contract.md)'s, and it is one rule per
field: the plan-level settings (`schema_version`, `goal`, `name`, `concurrency`)
are reserved `onepipeline.<field>` metadata keys on the **project**; a node's id
is `onepipeline.id` on its task; its prose is the task's `content`, its title the
task's `title`, and its repository the first of the task's `repositories`; its
dependencies are real onetaskgraph dependency edges; and every other node field
is `onepipeline.<field>` carrying the same JSON value a plan document carried
under that name. One task of the example store:

```markdown
---
title: "feat: implement approved release"
project: "tracked-release"
repositories:
  - "github.com/nickderobertis/some-service"
depends_on:
  - "tracked-release/design-approval"
metadata:
  "onepipeline.id": "service"
  "onepipeline.persona": "engineer"
  "onepipeline.max_turns": 24
---
## What
Implement the approved API and rollout behaviour.
```

A relaunch continues the project from what its store holds. A node whose task
changed is redone, and so is every `done` node depending on it. A redone node can
ask which of its dependencies changed since it last settled `done`: its dispatch
runs `onepipeline status "$ONEPIPELINE_RUN_ID" --json` and reads its own entry
(the one whose `id` is `$ONEPIPELINE_NODE_ID`). `changed_dependencies` names each
dependency settled again since, by this run or an earlier one, and names every
dependency if the node never settled `done`. `provenance` says whether each node
settled in this run or was continued from the store, and which run settled it.
Relative paths a plan names, like a node's or a step's `agent_graph`, are resolved
against the launch directory but stored back exactly as authored, so a launch
changes no task's content. [`docs/contract.md`](docs/contract.md)'s **A node reads
which of its dependencies changed** states the contract.

onepipeline **links the onetaskgraph store** — `onetaskgraph-core`, with its
`github-projects` and `linear` plugins — so nothing has to be installed beside it:
every plan read and every settlement it projects goes through that library in
process, and the store release is the one this build's `Cargo.lock` resolves,
named in each release's notes. The store is configured exactly as the
`onetaskgraph` CLI configures it: its `onetaskgraph.yaml`, discovered from the
directory a launch runs in, and the `ONETASKGRAPH_*` settings, `secrets.env` and
source credentials of the engine's own environment. A store that cannot be read
refuses the launch before anything is dispatched, rather than becoming a run that
fails on its first node. `ONETASKGRAPH_BIN` names nothing any more, and is ignored.

A plan is checkable before it is launched, and the check is the engine's own
loader — every refusal `start` makes before it dispatches anything, and no other
rule — so a consumer never has to re-implement it:

```bash
onepipeline plan check plans:tracked-release --check ./checks/review-bar --json
```

Each repeatable `--check <PATH>` names an executable, resolved against the
directory the verb ran in. It is handed the **loaded** plan as one JSON document
on its stdin — every default resolved, each node carrying its task's own metadata
map verbatim — with `ONEPIPELINE_PLAN_CHECK_SCHEMA=1` in its environment, and
answers on stdout with `{"refusals": [...]}` and exit 0, `node` and `field`
present on each and null where it is about neither. Engine refusals come first
and carry `"source": "engine"`; each check's follow in the order its flags were
given, under the path as it was given, and `--json` prints them as one object
carrying `project`, `accepted`, `refusals` and `unrunnable`, always all four.
Exit `0` is the loader and every check accepting, `1` is at least one refusal
from either source, and `2` is a project that could not be read or a check that
could not be run — which is reported separately from a refusal and never read as
an accept. Only a plan the store cannot load short-circuits: there is no loaded
plan to hand a check, so each is reported as not run, and every other refusal is
gathered beside the checks' own in the one answer. A registered check's refusal
may carry `human_item`, the item a refused `start` raises once per dedup key;
`plan check` raises nothing. The quotes of a plan's `onepipeline.user_words`
claims are checked for shape alone, so a plan planned on one host launches on
another, unless `--verify-user-words` holds each to the session it names.

`--template-root` names the host's template root and `--require-rendered` turns
on the rendered-only check, each read by its flag and then its environment
variable; `plan check` reads no launch config.

The run's own record does not move: the journal, the ledger, and the graph a run
is executing are still this crate's, projected from that journal under the run's
ownership lock. Node status, settlement metadata, and accepted live graph edits
are projected back onto the onetaskgraph project in the background. A failed
write is reported and retried — unless the store refused it, which is reported
once and attempted again when the run's graph next changes; it never changes
execution or an edit ruling.

A run claims its project on the store (`onepipeline.driver`), and a launch finding
another run's claim is refused unless told `--take-over`. A project changes driver only
when somebody says so, so a running driver reads that claim only where it must: on an
adoption's first pass, and once immediately before each publication it starts. It never
reads it on a timer or before a dispatch, and a read that fails, times out, is rate
limited or finds no claim ends nothing. Before a publication starts, the driver names it
on the project (`onepipeline.publishing`), and only then reads the claim. A read naming
another run withholds the publication and stops the driver. A read that was not answered
holds that one publication until a later read is — never sooner than a rate-limited read's
own wait allows — while dispatches go on starting. Once the publication has finished, the
name is cleared — ten seconds later where it was the last, so the next draft of a restack
replaces it in one write. So a takeover waits rather than every driver: `start --take-over` writes
its claim, and starts nothing until the driver it displaced has stopped and acknowledged
that on the claim, which that driver does once it has read the takeover at a publication,
its closeout or its stop. Where it does not, the takeover starts once *that driver's*
cancel grace (`ONEPIPELINE_CANCEL_GRACE_SECONDS`, which its claim states) and ten seconds
have passed and the project names none of its publications under way. A publication held
for any length of time holds the takeover with it. A driver that has not read the takeover
yet may still start a dispatch, which then publishes nothing. While it waits, the takeover
reads the claim every tenth of its **claim interval** —
`ONEPIPELINE_CLAIM_INTERVAL_SECONDS`, 300 by default — at least one and at most thirty
seconds apart; that is all the setting governs. A claim stating no lease — one an older
build wrote — is taken over only on an acknowledgement. A run of this host that nothing
drives is taken over at once. A task whose change request the takeover finds open is
dispatched again on its branch, to land that same change request, where its policy merges by
itself; where a person must act, it settles `change-review-draft`.

A task's shape is a template its host owns. A host registers names in
`<root>/templates.yaml` under `--template-root DIR`; `plan-task` is always
registered. A name resolves at the first of `--template FILE`, the repository's
`.onepipeline/templates/<name>.md.j2`, the host's `<root>/<name>.md.j2`, and, for
`plan-task` only, the built-in. `template list`, `resolve` and `check` show
and validate what resolves. None of them writes anything; the rendering is
`onetaskgraph`'s:

```bash
onepipeline template resolve plan-task --json \
  | onetaskgraph task create plans --project board --title "feat: build it" \
      --template-loader - --answers answers.yaml
```

## What it does

The verbs, in one screen:

![the onepipeline command list: start, plan, adopt, channel, next, reply, surface, attest, stop, shutdown, runs, status, host, monitor, watch, unwatched, stop-guard, ask, publish-branch, repo-recover, results, goals, transcript, agents and telemetry, each with a one-line description](screenshots/images/help.svg)

`start` **drives the run itself**: a node — and each step within a lifecycle
node — dispatches the moment its dependencies settle, and settlement triggers
integration and publication immediately. No agent is required. The only pauses
are decision points: a ready `kind: human` node, or any surface declared
blocking, holds back the subtree that depends on it while every other branch
carries on, and clearing it with `attest` or `reply` resumes that subtree inside
the running loop.

`--dag-graph REF` attaches an agent graph as an **observer** — the shipped one is
a `monitor` member that watches the stream and raises what does not line up, plus
a cron `check-in` member that surfaces a status when nobody has reported one for
a while. It never drives the engine. Reading a surface with `next` journals
`planner-surfaced`, and every observer graph follows the run's own journal, so a
clock restarts on a reading exactly when its graph declares `reset_on` matching
that record — the shipped `check-in` does. The engine signals no member and
restarts no clock itself. Attached, `start` returns
when the run settles; exit `3` means nothing is driving the run, and
`onepipeline adopt RUN` attaches a fresh driver to the intact ledger, and takes
the same `--attach`/`--detach` pair `start` does: detached, it prints the launch
record and returns once the driver it retained has the run, so recovering one run
does not hold the session supervising the others.

A lifecycle node states the `title` its change request opens under, and may state
its `body` too. `--pr-author-graph REF` names an agent graph that drafts that body
instead, from the branch's own diff, once the branch is verified and before the
change request is published; naming none is the default, and a drafting dispatch that
does not get there costs the change request its body and nothing else. A worker may
open its session's change request itself, as a draft, while it works — `onevcs
publish $ONEVCS_SESSION --draft`, the token every dispatch in a session carries —
and the closeout then **finishes** that change request rather than opening another:
the drafter is shown it and told how to read the worker's transcript
(`onepipeline transcript RUN NODE`, which every dispatch's `ONEPIPELINE_RUN_ID` and
`ONEPIPELINE_RUNS_DIR` serve), the drafted description is written onto it under the
plan's `title`, and the same publication hands it to `onevcs`'s draft lifecycle:
every change request published with no draft reason is a draft while its required
checks run, and once they are green it is lifted and lands under the resolved
policy — or, on a `change-open` identity whose approvals are required, it is kept as
a draft for its user's review, and the node settles `done` with outcome
`change-review-draft`, unlanded, lifted on the host or with `onevcs change ready`.
The node settles on the publication's own word, and its detail says the worker
opened the change request as a draft and what the publication answered for it —
never that the closeout marked it ready, because the closeout lifts nothing itself.
A node declared `draft: true` leaves its change request as a draft for a person
instead — opened as one, or held as one, and never lifted by green checks — and
settles `done` with outcome `change-draft`; its dependents proceed. A `fast` node still
awaiting a release it adopted early is held rather than landed: as a draft change request
it settles `complete-but-draft` under `change-draft`, and on an identity whose publication
opens no change request (`local-direct`) its finished branch is held unlanded on its origin
and it settles `complete-but-held` with outcome `held-for-release`. Either way its
dependents wait, and the release arriving re-dispatches it on that branch and lands it.
`consumes` is accepted on every publication policy under either adoption. A node declared
`publish: "preserve"` keeps its work rather than landing it: no drafter runs and
nothing is published, its branch is put on the identity's origin with `onevcs
preserve`, its session closes, and it settles `done` with outcome `preserved`, naming
the branch, the commit it stands at and whether the push went anywhere (`pushed`,
`already-on-origin` or `no-remote`).

A node that settles `done` with its change unlanded and an outcome a person reads before it
can land has **stopped for review**, and its task on the plan's board says so. `change-open`
— lifted for someone to merge — reads `in-review`. A draft waiting on its author —
`change-draft`, `change-review-draft` and `change-review-draft-unchecked` — reads what the
launch config's `writeback.review_stop.author_draft` names, `in-review` (the default, and what
a config naming no setting reads as) or `in-progress`; `writeback.sources.<SOURCE>.review_stop.author_draft`
names it for a plan homed in that source and wins over the first, either way. Any other value
refuses the config as it loads, naming the key; the block is a key of launch-config
`schema_version: 16`, and `adopt` replays what its launch recorded. A board reads `in-review`
only where it has a review column — the store's `maps_status` answers for the home's source,
asked before the settlement's one write. A folder of Markdown has one; a GitHub Projects board
or a Linear team has one where its `status_mapping` names `in-review`. A board without one reads
`done` there, as before, in that same one write and never a refused one. `complete-but-draft`
and `complete-but-held` read `in progress`, and `merged`, `queued`, `no-changes`, `preserved`
and every landed node read `done`. Once the run records the node's landing as `landed` — a
`node-landed` record, or a `settle` naming a landing — its task reads `done`; nothing polls the
host for the merge. The node itself is `done` throughout: its dependents proceed and the run's
hooks fire as they did. A launch keeps an `in-review` task as a node, and a relaunch continues
it from its settlement.

A preserve node may depend on any number of preserve nodes; a landing node (`publish`
omitted or `"land"`, including `draft: true`) depending on one is refused with
`depends_on_preserved` at load and every live edit. A node that lands nothing (a direct
node, a `kind: human` or `kind: command` node, or an `expects_no_diff` node) may depend on
one as an ordering edge: it is dispatched after the preserve node settles, and the edge
gives it no session base and the preserve node no stacking ancestry. Among its
same-repository in-run preserve dependencies, none leaves placement unchanged, one is its
base dependency, and several select the candidate whose stacking chain contains every
other candidate. A
stacking parent is the node's own base dependency: every link is a same-repository
preserve dependency whose kept branch supplies the session base. Ordering-only paths
through another repository, landing work or a non-lifecycle node never count as ancestry.
Independent candidates are refused as a fan-in naming the node and candidates: a session
starts from one kept branch and merging kept branches is not supported. A same-repository
preserve dependency beside the node's own `base_branch` is refused as two answers to where
its session starts. At dispatch, `SessionRequest.base` is the base dependency's settled
kept `branch`, including a retry replacement's branch and when the dependent continues its
own branch through retry or resume; the dependent's new branch still uses the branch
template. A base dependency recorded `done` without a branch fails the dependent as
`infrastructure-failure`, naming the dependency, before any dispatch, without falling back
to the default base. Cross-repository preserve dependencies order only: the dependent
starts from its own repository's base and refers to the other repository's work. Cross-DAG
references are unchanged. Failed or skipped dependencies skip their dependents; retry
re-points them to the replacement, whose kept branch supplies their base.

Unequal repository spellings on a preserve edge must both resolve to readable identities or the edge is refused at load and live edit, naming both spellings; equal spellings still denote the same repository when identity lookup is unreadable. If dispatch-time identity resolution changes the accepted base decision, the dependent fails as `infrastructure-failure` before dispatch.

It costs no visibility either: a drafting dispatch that was configured, attempted, and produced
no body is recorded against the node under one of three endings — `dispatch-failed`
for one that could not be run or ran without succeeding, `schema-refused` for one
whose every answer the schema rejected, and `no-body` for one that answered inside
the schema and put nothing in it, which are three different fixes — and the node's
own settlement says the same thing, so `results` shows it. Naming no graph and
writing the `body` yourself spend no dispatch and are not reported.

A publication that fails does not always finish the node. `onevcs` says which
failure it was, and five of them settle under a word of their own — `checks-failed`
for a required check the host reports concluded red, `checks-unsettled` for a bound
that elapsed with the change still outstanding, `push-rejected` for a push the merge
path refused, `sync-conflict` for a base that moved under the publication, and
`pushed-unverified` for a push that reached the remote with the merge path unreadable
behind it. The first four leave the rejected tree on the branch the session handed
back, so the node is **dispatched again on that branch**, with no step
recorded as completed and
with the failure's reason and the id of every artifact its publication recorded
delivered as that dispatch's own context — the worker meets the diagnosis, on the
tree that has to change. `pushed-unverified` is answered differently, because
nothing about its tree was rejected: the work is already on the origin, so the
**merge path is read again** — bounded by `ONEPIPELINE_MERGE_PATH_READS`, three by
default — rather than the agent re-dispatched for a fresh clone and a fresh gate to
re-push what the remote already carries. A verdict that arrives during those reads
settles the node; reads that never get one settle it `failed` saying where the work
is, what commit it is at, and what stopped the read. A push the merge path refused
because **the host** is missing a tool or a credential a hook needs — said by the
hook itself, on the one line beginning with `onevcs`'s host-prerequisite marker — is
not re-dispatched at all, because no edit to the tree installs anything on the host:
it settles `failed` under `infrastructure-failure`, the word the dispatch layer
already uses for a host that could not launch a dispatch, carrying the preserved
branch, the commit it stands at, and the hook's own remediation. A `cancel`, `drop` or
`retry` of the node **interrupts the publication** wherever it is waiting — on the host's
checks, on a merge, or on the merge queue — rather than leaving it to the watch's bound:
the node settles `cancelled` with its branch on the remote, any change request open, and
its session released, and a `retry`'s replacement is dispatched only once that has
happened, so it continues the same branch in a session nothing else holds. Everything else settles
`publication-failed` as it always
did and is not retried: the repository's own gate, a request refused at a trust
boundary, and a seam with no implementation behind it all answer the same way
however many times they are asked. The loop is bounded by
`ONEPIPELINE_PUBLICATION_ATTEMPTS`, three by default, and a node that spends it
settles `failed` under the last failure's word, saying how many attempts were made
and what each one ended with.

A branch whose base has moved to **conflict** with it is handed back to the worker
to merge, never to a person. `onevcs` opens a session continuing such a branch with
the merge left in progress, and that session — a node's first step, a pinned
continuation, or the re-dispatch after a `sync-conflict` — is dispatched like any
other: the task carries the conflict under `## Planner context` (the base and the
branch, the commit each stands at, the unmerged paths, and the base's commits that
touched them) and one criterion under `### Merge resolution` at the end of its
`## Acceptance criteria`, so its judge reviews the merge commit that concludes it. A
worker that does not conclude the merge publishes into `onevcs`'s refusal, which is
`sync-conflict` and is dispatched again, spending the same
`ONEPIPELINE_PUBLICATION_ATTEMPTS` budget and nothing else. Once it is spent the node
settles `failed`/`sync-conflict`, and one blocking `session-conflict` finding asks the
supervisor to decide — a `retry`, with an amended task where the worker needs
direction.

A lifecycle node whose branch is **level with its base** — every commit on it one
the base already carries, and nothing left in the worktree to commit — has no
change-request body drafted and nothing published, and settles on whether this
dispatch wrote a commit rather than on the ahead-count alone. A node that declared
`expects_no_diff` settles `done` as `no-changes`, the success that word is
documented for; a branch the base already carries — a worker that landed its
commit on the base itself — settles the same way under either declaration; and a
worker that was asked for a change and committed nothing settles `failed` as
`empty-branch`, naming the branch and what it was compared against, so a manager
decides: a retry carrying `expects_no_diff: true` accepts it as the declared
success, and an amended task sends it back to produce a diff. Settled `done` as
`no-changes`, as it used to be, a plan that omitted the declaration was invisible
in every view. A branch that *is* ahead and whose tree the base already carries
still reaches `onevcs`'s own `NothingToPublish` at publication and settles
`no-changes` as it always did.

![a finished six-node run's per-node outcomes: one line per node naming its status and outcome word, with the change request's URL, its landing, and the settlement's detail where the node has them](screenshots/images/results.svg)

> Every picture on this page is a capture of the real CLI reading a real run offline — the shipped example plan above, driven end to end, and for the timing view a finished run this repository checks in — [with no model, no network and no credential](screenshots/AGENTS.md). The stills are gated on their content hash by [screencomp](https://github.com/nickderobertis/screencomp), so a change to what a verb prints refreshes them deliberately or fails; the animation above is regenerated from the same run on demand.

A dispatch that ends for a reason that is **not the agent's verdict on its task**
settles `dispatch-died` rather than `task-failed`: a rate limit twenty seconds after
the final report, a harness that lost its credential, a run root deleted underneath
a live turn. The word is chosen by classifying the failure's own detail and never by
inspecting the branch, so a dispatch that died holding finished work and one that
produced nothing at all reach the same word. The settlement carries `cause` — the
producer's own classification, `rate_limit`, `quota`, `auth`, `spawn-error` — and
`head`, the commit the node's branch was left at, and `results` and `status` say in
one sentence that the branch may carry finished work and name that commit. It is not
`infrastructure-failure`, which is the dispatch layer refusing **before any work
began** and is retried for exactly that reason.

Where the producer's own liveness rule was `provider-failure` the word narrows to
`provider-failed`, carrying the same `cause`, `branch` and `head`: a node whose
provider went is a node with nothing wrong with its work, and `task-failed` sent
the reader looking for what the work got wrong. That classification is reconciled
against the record of the turn it names before anything acts on it — a turn that
opened, closed, and was billed says the dispatch produced what the death says it
did not, and where the two disagree the record wins and the node is not settled as
a provider death. Not in the approved contract yet: open divergence 49.

A provider death the producer **could not classify** — the provider rule on a
cause of `unclassified` — is where an identity chain stops: a candidate that
refuses to run is stepped past, and the producer says so, but one that ran and
produced no usable result stops the chain there and the identities behind it are
never tried. That is raised on the planner channel as a non-blocking finding
naming the candidate the chain stopped at, the candidates it stepped past with
each one's reason, and what the death said — for a node's dispatch and for the
run's observer graph alike, whether the run was launched attached or detached.
It fails nothing: a node settles on the death exactly as above, and the observer
is restarted as it always is.

Scratch is removed when every node is done (`SETTLED`). Other endings and pauses
keep it for inspection or retry; `status` and `results` list its recorded disk
usage. Remove an ended run’s scratch with `onepipeline scratch discard <run-id>`.
The journal, reports and launch record stay.

Every node dispatch carries `ONEPIPELINE_NODE_SCRATCH_DIR` in its own
environment: an absolute path to a directory that exists and is writable before
the dispatch's first turn, unique to that dispatch — a retry, a requeue and a
resumed pin of the same node each get their own — and never removed while that
dispatch runs. Nothing beyond that is promised, and the spelling of the path least
of all: no consumer may derive one path from another. Not in the approved contract
yet either: open divergence 48, whose scratch lifetime divergence 127 revises.

The planner supervises over the channel:

```bash
onepipeline next run-1                                   # read the next surface
onepipeline reply run-1 <<<'{"version":3,"commands":[    # edit the live graph
  {"op":"retry","id":"failed","node":{"id":"retry","task":"..."}}]}'
onepipeline attest run-1 design-approval                 # complete a human action
```

<!-- llmlint: ignore[cli_output_contract] the two outcomes `0` covers are told apart on
stdout, by the receipt's `state`; the status answers acceptance, and this verb reserves a
non-zero one for a rejection to correct. -->
Every edit is applied or rejected with a reason: `reply` exits `0` when the
reconciler applied it, `0` when it is accepted and still queued — durable,
waiting for something to drive the run, and never an instruction to send again,
which the reply says in words on stderr — and `2` when it was refused. A
non-zero status from this verb is a rejection to correct.

An `add` node or a `retry` replacement may state `"assets_from":
"plans:authoring-board/task"`, a qualified onetaskgraph task id. Before accepting
that edit, the compiler asks the store to read the task's held images; an unreadable
task refuses the edit with its id and the store's reason, before anything is journalled.
When the write-back creates the lineage, it reads those images through the store's
public API and writes them alongside the shadow task through local-md's write API,
so the creating copy carries each image under its reference name. A stored root
supplies its own held images through its task record without a field. A reference
neither source holds still refuses `asset-not-held`. Omit `assets_from` for the
existing behavior; it is absent by default. It is an edit-only field:
`onepipeline.assets_from` on a task loaded from a plan is refused as not a node
field, and `requeue` cannot amend it.

A verdict answers one question: `reply --correlation C` names it, and one naming
none binds first to the question whose `ask-manager-token:` its `message` echoes.
The whole binding order is the channel section of
[`docs/contract.md`](docs/contract.md), and what `channel serve` answers when
nobody rules in time is entry 77 of
[`docs/contract-divergences.md`](docs/contract-divergences.md).

Two of those ops reach a node that is already running, and they are deliberately
not the same lever:

```bash
onepipeline reply run-1 <<<'{"version":3,"commands":[    # tell the live dispatch
  {"op":"note","id":"build","addressee":"worker",
   "text":"the fixture moved to tests/data"}]}'
onepipeline reply run-1 <<<'{"version":3,"commands":[    # move the bar
  {"op":"amend","id":"build","text":"The comment lines are out of scope: leave them."}]}'
```

A `note` is delivered into the node's **live conversation**, to whichever party of
it is speaking, and the other party receives it with that party's response — so a
correction reaches the worker and its judge alike rather than one of them. Whose
task it updates is named rather than inferred, it may bind a criterion the judge of
that conversation then decides against, and a note that would reach nobody is
refused rather than accepted quietly. A note no running turn took is carried to the
node's next dispatch, rendered there under `## Planner context`, saying of itself
that it reports observed state and adds no acceptance criteria, and consumed when
that dispatch takes it — so beyond the one conversation it reached, a note does not
change what the node is judged against.

**Its field set, each field's default, the four combinations of its two delivery
axes, and the dispositions it answers with are declared on
`onepipeline::channel::Command::Note`**, and nowhere else in this repository — one
declaration a consumer reads rather than a second copy here that could drift from
it.

An `amend` **does** change that: its text becomes part of the node's effective
task, rendered into the task's own `## Acceptance criteria` under `### Amendment`
— one acceptance section, above the task's operational notes, its clauses stated
as criteria that take precedence over the whole task and over any original
criterion they contradict, never a section of its own beside the criteria it
overrides — so the worker and the judge reviewing it read the same ruling — on
the dispatch that follows it and on every later one, until another `amend`
replaces it. A turn already in flight is not reached: its task was composed before
the ruling existed, and so was the one its judge reads. A node's current amendment
is readable from `status` and from `results` before anything replaces it. That is
the lever for a correction that has to reach the live turn *and* still bind a
re-dispatch, which a `note` deliberately does not do: reaching a running turn and
being carried to the next dispatch are mutually exclusive.

Every ruling records **whose words it is**. A reply envelope (version 4) may carry
`"provenance": "manager"` — the default, what an envelope that says nothing is — or
`"user"`, the user's words relayed by the manager; `reply --as manager|user` says the
same without editing the envelope, and an envelope stating one while `--as` names the
other is refused with nothing queued (`verbs::reply_as` is the library form). It is not
the envelope's `author`, which names who sent it and decides its grants.

```bash
onepipeline reply run-1 --as user <<<'{"version":4,"commands":[  # the user's own words
  {"op":"amend","id":"build","text":"Keep the public API unchanged."}]}'
```

Every ruling a dispatch reads — a note delivered into its live turn (worker and
supervisor alike), a note carried under `## Planner context`, the notes a
continuation renders under `## Manager notes`, an amendment under `### Amendment`,
and the answer `onepipeline ask` prints — opens with one attribution line naming its
party. A user's ruling binds. A manager's is a strong default the dispatch may
decline with its reason, and names the **ruling reference** that does it:

```bash
onepipeline decline-ruling "$ONEPIPELINE_RUN_ID" --ruling c4.0 --reason 'The user asked for the opposite.'
```

`--reason TEXT` is the reason as one argument, for a caller that can pass nothing
else. Without it the reason is read from a `FILE` argument, or from stdin; naming
both `--reason` and a file is refused.

A decline raises one non-blocking `declined-ruling` surface for the manager, whose
`declined_ruling` field is a typed record — `node`, `ruling`, `provenance` (always
`manager`), `kind` (`note`, `amendment` or `answer`), `reply` (the id `reply` answered
the carrying envelope with), `text` and `reason` — which a reader takes every fact
from, never from the surface's message. A user's ruling, an unknown reference and an
empty reason are refused with nothing appended. The engine does nothing more with it:
the manager decides, and may take it to the user.

There is **one** manager-note op. The `context` op this crate used to carry was the
same delivery with fewer fields, and shipping both is what let a manager's approval
reach a worker and never its judge; an envelope still naming `context` is refused
by that name. Both `note` and `amend` are the planner's; an observing monitor may
issue neither, because moving a bar — or binding one against the conversation
running now — is a decomposition decision rather than an observation.

A launch may also name a **node validator** — a command of the host's own, which
every op that introduces or changes a node's task (`add`, `retry`, a `requeue`
whose amendment touches `task`, and `amend`) is offered the resulting node to, as
JSON on its stdin. Exit `0` accepts the edit; exit `1` refuses it with the
command's own stderr as the reason; any other exit, a command that cannot be run,
or one a signal ended gives no verdict, and refuses the edit naming the validator. It is named by `--node-validator COMMAND`, by
`ONEPIPELINE_NODE_VALIDATOR`, or by a launch config's `node_validator`, in that
order of precedence; naming none is the default and runs no validator at all.

A launch may also name an **envelope reviewer** — a second command of the host's
own, offered the whole reply envelope once, after every command in it has passed
this crate's own validation and the node validator above and before any of its
edits is committed. One JSON document crosses its stdin: the run's goal, every
node the envelope introduces or changes with the op that produced each, and the
plan they are being edited into, as the envelope leaves it. That is the review no
per-node check can make — two added nodes that duplicate each other, a contract
seam between two nodes of one edit, the dependency edges the edit introduces, or
whether the edited graph still delivers the goal. Exit `0` accepts it; exit `1`
**refuses the whole envelope**, so no command of it half-applies, with the
command's own stderr as the reason and every op and node the envelope carried
named beside it. The refusal also names the node the reviewer **objected to**,
which is not the same set: the reviewer declares it on a line of its stderr
reading `objection: cover` — one line per node, repeatable — and a reviewer that
declares none is reported as having declared none rather than as objecting to
everything. A reviewer that cannot be started refuses the envelope rather than
letting it through **reviewed by nothing**. An accepted envelope is offered
**once per envelope** — unlike the node validator's two offers, because this hook
exists for a review a host plausibly answers with an agent, and because the
submission check is the only place a refusal is still whole. It is named by
`--envelope-reviewer COMMAND`, by `ONEPIPELINE_ENVELOPE_REVIEWER`, or by a launch
config's `envelope_reviewer`, in that order of precedence; naming none is the
default and runs no reviewer at all.

A reviewer may also be given a **bar** — a command whose output fingerprints what
the reviewer judges against — so that an envelope it already passed under an
unmoved bar is not offered to it again. Entry 77 of
[`docs/contract-divergences.md`](docs/contract-divergences.md) says how the bar is
named and what is kept.

A launch may also keep its channel under an **`onemessagebus` configuration**
(`--bus-config PATH`). What that configuration may set, and what the launch
refuses, is the channel section of [`docs/contract.md`](docs/contract.md).

A launch may also set the **write-back item budget** — how long the settlement
write-back allows its store per item it writes. A targeted update of one existing
item is allowed the sixty-second floor every other store call is bounded by plus
that budget; the `project copy` that creates added items is allowed the floor plus
that budget multiplied by the number of items it creates, so the backstop that
cancels an unreachable store's write scales with what it writes instead of being
outgrown by it; a write that outlasts its deadline is reported with the seconds it
was allowed, the floor, the item count and the per-item budget. It is named by
`--writeback-item-budget SECONDS`, by `ONEPIPELINE_WRITEBACK_ITEM_BUDGET`, or by a
launch config's `writeback_item_budget`, in that order of precedence, as a
positive whole number of seconds — zero is refused at whichever spelling carried
it — and naming none takes twelve seconds per item.
`adopt RUN --writeback-item-budget SECONDS` replaces the recorded budget for
this driver and every later one. Adoption without the flag keeps the recorded
value and ignores the environment.

A launch may name **run-end hooks**: `--success-hook COMMAND`, run once when the
run ends with every node `done`, and `--failure-hook COMMAND`, run once when it
ends any other way — a failed or skipped node, an unfinished graph with nothing
left to decide, or a clean `onepipeline stop`. A launch config names the same
things as `success_hook` and `failure_hook`, and the flag wins; a blank value names
none. A run **paused** on a decision has not ended and fires neither — the driver
records `run-hook-withheld` and says so on stderr, and the driver that adopts the
run once the decision is answered fires the hook the run then reaches — and a run
fires at most once per ending, whichever driver, `adopt` or `stop` looks next. An
accepted edit that leaves the run with work it can carry out again, having not found
it that way — judged by what the edit left behind, not by which operation it carried
— begins a new ending, and so does a settle that carries a failed ending to a complete
one, so a run recovered from a failure still fires the hook it then reaches. An edit
that frees nothing and leaves the run at the ending it found does not, so no ending
fires a hook twice. A hook runs in the launch directory with `ONEPIPELINE_HOOK`, `ONEPIPELINE_RUN_ID`,
`ONEPIPELINE_RUN_ROOT` and the run owner's `ONEPIPELINE_LAUNCHER` and
`ONEPIPELINE_LAUNCHER_SESSION` in its environment and one JSON document on its
stdin; it is awaited for up to `--hook-timeout SECONDS` (or `hook_timeout`, six
hundred seconds when unnamed, zero refused), its output is kept in
`hooks/<hook>.log` under the run, and `results` shows how it ended. It starts only
after the driver has let go of the run, so the run reads as undriven while it runs,
and **a hook never changes how the run settled**.

A launch may also name a **dispatch-env hook**: `--dispatch-env-hook COMMAND`, or
a launch config's `dispatch_env_hook`, run immediately before **every** node-scope
dispatch — a first dispatch, a re-asked one, a retry, a requeue, a lifecycle
node's worker launch and its drafting dispatch alike, and never the dag-scope
observer — so a run supervised for hours picks up the environment a harness
routing change merged since the driver started, instead of failing its next
dispatch on an `env_from` source the driver never inherited. It runs in the launch
directory with `ONEPIPELINE_HOOK=dispatch-env`, `ONEPIPELINE_RUN_ID`,
`ONEPIPELINE_RUN_ROOT` and `ONEPIPELINE_NODE_ID` in its environment, prints exactly
one JSON document, `{"version": 1, "env": {"NAME": "value", ...}}`, and is awaited
for up to `--dispatch-env-hook-timeout SECONDS` (or `dispatch_env_hook_timeout`,
sixty seconds when unnamed, zero refused). Its `env` is overlaid on the driver's
environment **for that one child launch only** — the driver's own environment is
unchanged — and then every `env_from` source the launch's oneharness configs name
is checked for in the refreshed environment, reading each config as it is on disk
at that moment. A hook that exits non-zero, cannot start, times out or prints a
malformed document, or an `env_from` source still missing, **refuses the launch**:
nothing is dispatched and the node settles `infrastructure-failure`, retried as
that outcome always is, with a detail naming either how the hook ended or the
config file, the harness variant and the missing key. Its stderr is kept in
`hooks/dispatch-env.log` under the run; **no value it prints is written anywhere the
run keeps**. The host's own composition — which helpers produce the variables —
lives in the hook: this crate never sources or names a host variable. Naming no
hook dispatches exactly as before.

A launch may also name a **pool-maintenance schedule**: `--maintenance-config FILE`,
or a launch config's `maintenance_config`, a file stating how old a warm worktree
slot's `last_maintained` may be before it is due — `version: 1`, a `default`
carrying `every`, and `rules` (first match wins) each carrying `match` and `every`,
in `onevcs`'s own span grammar and match vocabulary. On a pass that dispatched
nothing and has capacity to spare, the driver runs `onevcs pool maintain` over every
registered identity with that identity's `every`, paced in memory by
`ONEPIPELINE_MAINTENANCE_PACE_SECONDS` (ten minutes by default). The sibling's
recorded stamp decides what is due, so nothing is kept here, nothing runs twice, two
drivers on one host are safe, and between runs nothing runs. The command a slot
runs is the one its repository declares in its own `onevcs.toml`, else the host's
`maintain`. A sweep that ran a slot's command — or met another run inside an
identity, found a repository's `onevcs.toml` unreadable, or failed — journals one
`pool-maintenance` record carrying `onevcs`'s report, each slot's `disk` before and
after its command among it; `status` names a sweep in progress and `results` the last
record, with how much it freed and any declaration it could not read. A driver closing out mid-sweep finishes the identity in progress and begins
no other, so a settled run is not held behind the rest; its records carry
`cut_short` naming the identities it did not reach, which another driver's idle pass
or the host's own sweep picks up. Naming no schedule runs no maintenance at all.

The branch a lifecycle node's session **cuts** is named from a **branch-name
template**: minijinja, rendered over the node's own task — `task.key` (absent where
the source has none), `task.id`, `task.title`, `task.delivers` — and `plan.name`,
`plan.id`, `node.id` and `run`. `--branch-template TEMPLATE` beats
`ONEPIPELINE_BRANCH_TEMPLATE`, which beats a launch config's `branch_template`
(`schema_version: 11`), which beats the shipped default,
`{% if task.key %}{{ task.key }}{% else %}{{ plan.name }}{% endif %}/{{ node.id }}` —
so a Linear-backed node cuts `ENG-123/build` and a `local-md` one `<plan>/build`. The
name goes to `onevcs` as a name to cut, which sanitizes it, puts the host's branch
prefix in front and takes the first free `-2`, `-3`, … suffix; a node continuing a
branch it was pinned to renders nothing. The template is retained in the launch
record, so `adopt` names branches as the launch did. One that does not parse is
refused before any run exists; one that does not render at a node settles that node
`infrastructure-failure` and cuts no branch. A blank template names none, and the
branch is the one `onevcs` derives.

Read-only views — `runs`, `status`, `host`, `monitor`, `results`, `goals`,
`transcript`, `agents`, `telemetry` — report unread surfaces, driver liveness,
and provider health without touching a run. `status` says what each in-flight
node is doing right now, with an event count and an age; `transcript RUN [NODE]`
renders a dispatched turn's tools and its words; `telemetry` reports what each
party spent and where the wall clock went, in eight buckets that sum exactly.
Anything nothing in the stack measures is reported absent, never as a zero.
`telemetry RUN --changes [--json]` reads the same run one change at a time: each
retry chain's cycle time, from its first dispatch to the landing `onevcs`
recorded, with its dispatches, publications and gate runs, and where the time went
in segments that sum exactly — any segment its records cannot decide is named as
not measured, never estimated.
`status [RUN] [--providers] [--no-providers] [--json]`: by default the view neither
asks for nor prints the host's provider report, which costs a reader over twenty seconds
to learn something about the host rather than about the run. `--providers` asks for it
and closes the view with it; `--no-providers` stays accepted and changes nothing, and
naming both is refused. Every other line is the same in all three.

A run nothing drives says how it was left. `SETTLED` is a run whose every node is
`done`; `ENDED failed`, `ENDED unfinished` and `ENDED stopped` are the endings its
run-end hook fired for; `PAUSED` is a run held on a decision — a waiting human
action or a blocking question — and is told how to settle it; and `DRIVER DEAD`
is a run whose driver went while it still had work to move. `status RUN --json`
prints that reading as one JSON line a script can branch on — its word, whether it
is driven, and its ending or its pause — in the shape
[`schemas/run-reading.schema.json`](schemas/run-reading.schema.json) states.

![a live run's state: ACTIVE, NO OBSERVER, 2 of 6 nodes done, then a line saying its previous driver exited 2s ago settled awaiting-planner, then one line each for docs and service saying how long it has been running, how many events it has produced and how long ago the last one was, then the free space on the filesystem holding the runs root and a provider-health line](screenshots/images/status.svg)

Where a run's wall clock went, and what each party spent, is its own view:

![a finished run's wall clock split into eight buckets — agent, judge, llmlint, gate, publication_wait, lock_wait, setup and scheduling — three of which read 'not measured' rather than zero, above a usage line giving input, output and cache-read tokens and the run's cost in dollars](screenshots/images/telemetry.svg)

**Every agent a run launches is visible, automatically, whatever the agent
structure of the target repository.** Every dispatch the engine starts — a
node's, each lifecycle step's, the observer graph's and the drafting graph's —
runs with oneharness history on and the run's **pointer file** named,
`<run root>/oneharness-sessions.jsonl`: every oneharness turn under that launch,
however it was reached — a graph member, a nested tool a worker runs, a judge
that spawns a harness of its own — appends one line there saying which session it
wrote and where. Each line is labelled with the run, the project, the scope
(`node`, `observer` or `pr-author`), the node, the step and the attempt under
the `onepipeline.` prefix, beside whatever labels the repository's own
environment already stamps; the transcripts themselves **stay in each
oneharness's own store** — the engine never sets `ONEHARNESS_HISTORY_DIR`, and
a `history_dir` a repository configures is honoured — so nothing moves and
nothing in the target repository has to be configured. A run's sessions are
found with `onepipeline agents RUN [NODE]` (every session, or a node's), across
every run of a project with `onepipeline agents --project PROJECT`, or with
oneharness's own `oneharness history pointers <run root>/oneharness-sessions.jsonl`;
each entry names its `history_dir`, `history_project` and `history_session`,
and each of its runs its history id. How far back `oneharness history` reaches
by default — by id, by name, listed or watched — is that CLI's to say, so see
`oneharness history --help` before reaching for an older session. A turn a
repository runs with `--no-history` writes no line, and that is not an error.

**A listing groups its runs by project.** `runs`, and `status` and `goals` given
no run, render every run under a header line per project — `== <project id> —
<plan name>`, newest activity first, with the runs launched from a project that
recorded none under `== (no project)` wherever its own recency puts it — and the
run lines beneath a header are byte for byte the lines `runs --flat` renders,
so a script that greps for a run's own lines reads a grouped listing as it read
the flat one. `channel queue RUN` reads a run's channel as one JSON object —
every surface and where it is, the replies, and the command queue with the
reconciler's answers — and consumes nothing.

![two project header lines, each with its own run beneath it: plans:single-node with a run at 1/1 done, and plans:tracked-release with a run at 6/6 done, 1 not landed — both marked SETTLED and owned by this session](screenshots/images/runs.svg)

**Every post-launch verb is a typed call in the library, and the binary is
argument parsing over it.** `onepipeline::verbs` carries one function per verb
with a renderer beside each that produces exactly what the binary prints —
`verbs::runs`, `status`, `host`, `goals`, `results`, `transcript`, `agents`,
`project_agents`, `telemetry`, `monitor`, `next`, `channel`, `watch`,
`unwatched`, `reply`, `attest`,
`surface`, `stop`, `adopt` and `drive_run` — so a program embedding this crate
reads the facts behind a view and acts on a run without spawning the binary,
and cannot drift from it: `tests/parity.rs` holds the two to one another over a
recorded run, and a behaviour the binary has that the library lacks is a defect.
Exit codes do not move; each result answers the code the binary exits with.

`onepipeline monitor RUN | --flow ID [--filter NAME|SPEC | --all] [--cursor CURSOR]` —
`--flow` in the place of `RUN` reads a flow's manager landings — makes one
pass over the merged stream and returns. Every pass — including one that renders
no event — ends its stdout with exactly one resume line after the trailer,
`-- cursor 1:<run>:<byte>` — for `--flow`, the flow watch's own
`-- cursor flow:2:<flow>:<landing>@<byte>/...:<run>@<byte>/...` — whose byte is the end of the last finished record in
the journal at the moment of the read: past records the profile hid, and short of
a record whose writer has not finished it. `--cursor` renders only the events
recorded after that place, so a caller that keeps the last line and hands it back
reads nothing twice and keeps no file of its own. The cursor is the one `watch`
prints and reads — either verb resumes from the other's — and a cursor `watch`
would refuse (malformed, another run's, past the journal's end, or inside a
record) is refused the same way, exiting `2` with the reason on stderr and nothing
on stdout.

![a run's whole event document: one line per event carrying its timestamp, its stream and its kind — run-started, node-ready, node-dispatched, node-held, decision-pending, human-attested, node-settled, driver-exited, driver-adopted — closed by a status trailer and a resume line reading -- cursor 1:tracked-release:48219](screenshots/images/monitor.svg)

`onepipeline watch RUN` is the bounded wait a supervisor puts in a wake loop, and
it takes the same `--filter NAME|SPEC` / `--all` profile selection `monitor` does.
It blocks, writing one line per event a supervisor acts on — a graph edit whichever
author issued it (`edit-committed`, `command-accepted`, `edit-rejected`), a node settling at any outcome
(`node-settled`), a surface being raised (`planner-surface-queued`), a decision
beginning or clearing to hold a subtree (`decision-pending`, `decision-cleared`), a
completion being asked for (`completion-requested`), and the run being stopped
(`run-stopped`) — and one heartbeat line per `--tick-interval SECONDS` of silence, so
a quiet run and a dead stream are not the same thing seen from outside. **Every
heartbeat says how many planner surfaces are unread and of which kinds**, so a caller
matching only on event lines cannot lose the one signal that a question is waiting.
The human lines go to standard error and one NDJSON record per line to standard
output — a `watch` of `event`, of `heartbeat`, and one final `return` carrying
`run_id`, `condition`, `exit`, `node` when the condition names one, `cursor`,
`unread`, `blocking` — `true` when a blocking surface is among those that ended
the wait — and, on an elapsed wait alone, `summary` — so nothing has to match
prose.

![a bounded wait's human half, on standard error: four event lines, a heartbeat reading -- watching tracked-release ACTIVE 0 unread planner surfaces, the docs node settling done, and a closing return line reading -- watch tracked-release node-settled docs, 0 unread planner surfaces, and the cursor to resume from](screenshots/images/watch.svg)

It returns on the first of six conditions to fire, each with a status of its own:
exit `0` when the run settled complete, `3` when nothing is driving it — the same
code every other verb here uses for that — `4` when a planner surface is waiting,
`5` when the `--timeout SECONDS` wait elapsed with the run still live, `6` when a
node the wait was told to return on settled, the `return` record's `node` naming
which one, and `7` when the run changed, `run-changed`, which only a watch armed on
a run nothing was driving returns. It prints a cursor on exit, and `--cursor`
resumes from one without re-emitting what the earlier watch already did.

**A run nothing is driving is waited on, not reported at once.** Armed on one, a
watch does not return `3`: it waits for somebody to act on the run, and returns `7`
the moment the run's journal, its launch record or its channel queues move with
nothing else firing — a reply applied, an `adopt`, a surface consumed. `3` is the
run going from driven to undriven *while* the watch waits. A run whose graph is
complete still returns `0` at once. A landing `onevcs` reconciles in its own state,
writing nothing to the run, is seen only at the deadline.

**An elapsed wait says what the run did while it waited.** The `return` record's
`summary` carries `settled_since_cursor` (each `node` and `status` settled past the
cursor the watch started from), `surfaces_queued_during_wait`, `held` (each hold
the run records a node under — its dependencies, the run's concurrency, a
decision, a release, or its workspace — with its `reason` and `waited_seconds`),
`last_progress_seconds` (since the latest dispatch or settlement, `null` for a run
with neither), and `observer` — `running`, `dead`, `not-restarted`, or `none` for a
run that launched no observer graph. The human form writes the same as a few lines
after the ending line, and when nothing arrived it says so plainly: "no planner
surface arrived during this 35m00s wait; the run's observer graph is dead". What that
means for a given host is the host's to read.
`--tick-interval` is **this stream's** clock alone; what surfaces a scheduled
planner update is the observer graph's own schedule. `--log PATH` appends the human lines to `PATH` instead
of standard error, each flushed as it is written, so a quiet run and a dead one
still read apart through a file; it is created when absent and never truncated, so
a re-armed watch appends to the same log. Standard output, the exit statuses and
the ending line are what they are without it. A path that cannot be opened for
appending is refused before anything waits, naming it, as every other refusal of
this verb is; and a log that stops taking writes ends the watch as a broken stream
does.

**`--until` is repeatable, and it is how a supervisor says what the wait is for** —
so that waiting for something is this verb's job rather than a loop somebody writes
around it. Given none, a watch returns on `surface` and `node-settled`; given any,
the ones named replace that default set rather than adding to it.
`--until surface` returns on any planner surface `next` has not consumed —
blocking or not, abandoned or not, and one already unread when the watch armed
included — and on a blocking surface nobody has answered, which is what it still
returns on once `next` has handed that question out; the watch consumes nothing,
so every surface it reports is still there for `next`. `--until settled` waits
through a surface, still reporting it and counting it on every heartbeat;
`--until nothing-driving` names a condition every wait already returns on;
`--until node-settled` returns when any node of the run settles; and
`--until node=<ID>` returns when that node does. **A watch given no `--cursor`
wakes only on a settlement journalled after it armed**; the settlements before
that are still printed as lines, and answer nothing. Given a cursor, a settlement
past it answers the condition, at once if it is already there. The run settling and nothing
driving it end every wait whether they were asked for or not — a wait that could
outlive the run it watches is the silence this verb exists to end — which is why
naming them adds nothing, and why the two conditions that predate this selector
mean exactly what they always did. **Every condition is checked when the command is
invoked**, before anything is streamed and before anything waits: one this verb does
not offer is refused naming the ones it does; one naming a node the run's graph does
not hold is refused naming that node and the ids the graph holds; and one nothing in
the run's remaining life could satisfy — a node that settled `done` before this
watch's cursor, or before it armed when it was given none, which nothing dispatches
again — is refused naming that node, rather than becoming a wait that never
returns; the default set is never refused, since nobody asked for it. A condition
the run has *already* satisfied past a cursor is answered rather than refused: a
settlement at or past the cursor is read on the first pass and returns straight
away. And `--timeout none` does not bound the wait at
all, which is a different value from `--timeout 0`, whose published meaning is
unchanged: read the run once and return.

**`--flow ID` watches a flow instead of a run** — a process `onepipeline flow run`
started, and every run it launched — and returns `4` on a surface on the flow's
own channel or a member run's, `6` on a member run's node settling, `8`
(`run-joined`, a word a run's watch refuses) on a run joining the flow,
`0` when the flow ends cleanly and `9` when it fails or dies; `--until run-joined`
alone returns on a run joining and nothing else of the four. A flow also holds
the **manager landings** `publish-branch`, `repo-recover` and `integrate` register
under `ONEPIPELINE_LAUNCHER_SESSION`, and `--until landing-progress` — in the
default set — returns `0` on a landing event its `--filter` profile admits: under
the shipped `planner` profile a milestone or a blocker, never progress, with
`--filter detailed` waking on every event. `--all` is a run's alone.
<!-- llmlint: ignore-block[no_redundant_instruction_pointers] this README is the page crates.io, PyPI and npm publish, read by a user with none of this repository's agent instructions in hand, so its links to the document that states the surface are the only route such a reader has to it. -->
[`docs/stop-guard.md`](docs/stop-guard.md#flows) states it, with the flow's own
channel and what `unwatched` owes a flow. Under a
wake budget a watch given no `--timeout` gives up the wake reserve
[`docs/stop-guard.md`](docs/stop-guard.md#the-wake-reserve) names before the budget, so it
has returned by the time the budget is spent.
<!-- llmlint: ignore-end[no_redundant_instruction_pointers] -->

## Human items

One queue of what people must do or decide, across every manager session on the
host. Off by default; turn it on in the repository's shared
`.onepipeline/config.yaml` (a host may override it in the file `ONEPIPELINE_CONFIG`
names, or `~/.config/onepipeline/config.yaml`):

```yaml
human_items:
  enabled: true
  task_source: plans   # the plan-store source open tasks are projected into
```

`onepipeline human-items config` prints the effective settings and the files they
came from. Every `kind: human` node then raises one item when it becomes eligible,
and the item holds that node's branch; answering or completing it attests the step,
dismissing it drops the step and detaches its dependents.

```bash
onepipeline human-items list                 # this session's open items, blocking first
onepipeline human-items report               # the one printable manager report
onepipeline human-items report --full --all  # every item on the host, with full bodies
onepipeline human-items show ITEM            # one item and every step it blocks
onepipeline human-items answer ITEM --choice gradual --text "Start on Monday."  # a choice, your own words, or both
onepipeline human-items answer-batch --input FILE  # several answers from {answers: [{id, choice?, text?}]}, as one delivery
onepipeline human-items complete ITEM
onepipeline human-items dismiss ITEM [--reason TEXT]
onepipeline human-items reopen ITEM          # take a completion or dismissal back
onepipeline human-items note ITEM --text TEXT  # comment on it, or state why, afterwards
onepipeline human-items watch                # this session's item events, once each
```

`answer`, `answer-batch`, `complete`, `dismiss`, `reopen` and `note` each take
`--as manager|user`, defaulting to `manager`: whose words the action is, recorded on
the resolution or the event's `by` (`raise` takes none — an item is its asker's own).
`show ITEM --json` returns the item's `history`, oldest first: each event's action, its
time, who took it and whose words it was, so a reader never reads the journal itself.

A question may offer up to six `choices`, each a title and a description; an answer
records the picked choice, the person's own words, or both. Several answers sent
together with `answer-batch` are one batch: the owning manager's `watch` prints the
batch in one delivery, a run tied to its items wakes on one `human-item` surface, and
each refused entry is reported without being written.

An item belongs to the project `onepipeline runs` lists its run under, so it outlives the
run that asked. What a person does with it reaches `onepipeline watch` on every live run of
that project, whether it is planning, a spike or the main work. With none live, it waits for
the next run of the project to start or be adopted, which is told before it dispatches
anything.

Every question a manager asks a person is a question item, offering choices where a few answers cover it, and a person may always answer in their own words. An asker that must block on its harness's own question tool, because it can do nothing useful until the answer arrives, raises the question as an item first and records the answer that tool returns on that item, acting for the person, so the item store stays the record of every question.

`list` and `report` print each item as one compact entry — title, priority,
kind, what it blocks, its source and one line of its body — and `--full` prints
every body whole. With no filter they show what this session raised or its runs
raised, plus any blocking item from elsewhere that holds its work (the host, or a
plan or run it launched), and count the rest on a line naming `--all`; a process
with no `ONEPIPELINE_LAUNCHER_SESSION` sees the whole host. A filter selects
across the whole host, and `--json` always answers every matching item.

Each command returns once what it wrote is in the host's item store. The board's copy of a
task is written just after, by a process the command leaves running, which says what it did
in `human-items/finish.log` under the runs root. `report` names every open task the board does
not hold, since when, and whether it will be tried again. An item is completed, answered or
dismissed here whether or not the board ever took it.

A `check` an item expires by is waited for at most half a second by a read. One that is slower
finishes afterwards, and its item is shown with its last result and when that was.

Priorities read Critical, High, Medium and Low. Critical means drop everything
for complete development disruption or critical production journeys down with
only a human able to fix. High means substantial development outage, less
significant journeys impaired or partial critical-journey outage needing a human.
Medium means significant lifecycle or experience decisions; Low means everything
else. Bodies are pithy and contain only needed input; question titles ask at
high level, task titles say what to do. A plan states every human node's item —
kind, priority, title and body — in `onepipeline.human_item`, priority always
explicit.

A human node can require that its decision reach an authority the host configured
before the step counts as approved. The host names each authority as an adapter, a
command of its own:

```yaml
human_items:
  enabled: true
  approval_adapters:
    authority:
      command: ["/usr/local/bin/record-approval"]
      undo: ["/usr/local/bin/withdraw-approval"]   # optional
```

and the node's `onepipeline.human_item` names the adapter and the reference it
approves, which may quote what an earlier command step published:

```yaml
"onepipeline.human_item":
  kind: question
  priority: high
  title: Approve the document?
  body: Read ${steps.copy.board} and decide.
  choices:
    - {id: approve, title: Approve, description: It is right as written.}
    - {id: revise, title: Revise, description: It needs another pass.}
  approval:
    adapter: authority
    board_copy: ${steps.copy.board}
    key: ${steps.copy.version}
    choice: approve   # a task states none: completing it approves
```

Picking that choice runs the adapter with `{board_copy, key, actor, on_behalf_of}`
on standard input, and only its answer of the same `{board_copy, key}` records the
answer and attests the step. A different key means the reference moved on: the item
is replaced by one for the current version and the step keeps waiting. Any other
choice, or free text alone, is a request for revision: it is recorded, runs no
adapter, attests nothing, and can be reopened once the revision is ready.
`onepipeline attest` cannot settle such a step in the adapter's place.

## Where a dispatch runs

The [executor seam](docs/contract.md) decides. v1 ships the local executor only;
the trait and the rules grammar are shaped so a dispatch-server or Kubernetes
executor is a config change rather than a code change.

```yaml
executors:
  - {name: local, type: local, max_load1: 8.0, min_free_mem: 2GiB}
rules:
  - when: {executor_has_capacity: local}
    use: local
  - use: local
```

Ordered: the first rule whose `when` holds decides, and a rule with no `when` is
the fallback. A `when` tests an executor's capacity, the node's own labels
(`when: {node_label: {persona: reviewer}}`), or both — several conditions in one
`when` all have to hold.

## Development

```bash
just bootstrap   # from a clean clone
just check       # the deterministic gate
just gate        # check + the diff-scoped llmlint tier
```

The llmlint tier, `just lint-llm-diff <base>`, runs the llmlint CLI as a cached Nx
target keyed on the tracked tree, the resolved base commit and `llmlint
fingerprint`: an unchanged pass is replayed, a failure is judged again, and
`--skip-nx-cache` forces a fresh judgement.

`just --list` is the full command surface.
[`docs/contract-divergences.md`](docs/contract-divergences.md) records every place
the code could not compile the contract exactly as written, and what the planner
who owns the contract ruled on each.

## License

MIT.
