# onepipeline contract

Composes oneagentgraph + onevcs, owns the task DAG, merges the three event streams.

Surface kinds are an open vocabulary. A kind matches `^[a-z][a-z0-9-]{0,63}$`.
The engine declares and acts on only `check-in` (queued with source `check-in`)
and `finding` (queued with source `proposal`), and raises one kind of its own:
`edit-applied`, queued non-blocking when an edit by any author other than the
planner is applied, with `source` that author's word and the message
`<author> applied an edit: <command>`; a `finding` raises none, having already
said its piece. `onepipeline decline-ruling` raises one more, `declined-ruling`
(`SurfaceKind::DECLINED_RULING`), non-blocking and carrying the typed
`DeclinedRuling` record the paragraph on rulings below states; no other surface
carries that record. Every other well-formed kind is relayed unchanged, including its
message, source, blocking flag and unread accounting; consuming any kind resets
the check-in clock. `SurfaceKind` parses, serializes and deserializes that open
word without narrowing it to a fixed list.

**A session whose provisioning failed is told to its worker and its manager.** `onevcs` records each `post-checkout` run on the session's stream; the record is read through `onevcs::EventKind` and `onevcs::WorktreeProvision`, whose fields are that library's own. When the session a node's dispatch opened carries a `worktree-provision-failed`, the task the worker receives on its first turn carries a section headed `## Worktree provisioning failed`, above `## Additional info`, stating the hook, its trigger, how it ended (`exited with status N`, `was ended by signal N`, `timed out` or `ended without an exit status`), the event's trimmed `output` in a fenced block with a sentence when `output_truncated` is set, the `rerun` command to run in the worktree, and that the worktree's toolchain may be missing until that command succeeds. Each dispatch reads its own session's stream, so a retry onto a session whose hook passed carries no section. The engine queues one non-blocking surface of kind `provisioning-failed` per failed session, its `workstream` the node and its `planner-surface-queued` record journalled against the node with labels `significance` `attention` and `session`, the failed session's token. Its `message` is one opening sentence and then these fields, one per line and in this order: `node:`, `session:`, `worktree:`, `hook:` (the hook and, in parentheses, its trigger), `ended:`, `rerun:`, and `output (last lines[, truncated]):` followed by at most the last 20 lines of the event's `output`. Under that node `results` and `status` print `provisioning failed in session <token>: <hook> <ended>; rerun in <worktree>: <rerun>`, and `results --json` (`schema_version` 3) carries `provisioning_failures`, one object per failed session oldest first, holding `session` beside the event's own fields; a later session's success removes no entry, and the key is absent for a node with none.

Channel authors are open words. An omitted author is `planner`; otherwise the
launch's `planner-channel` bus configuration declares the author and its granted
operations. An undeclared author, an ungranted operation, and `completion: true`
without the `complete` grant are refused before anything is appended or applied.
Recorded envelopes, journals, checkpoints and parks replay any author word
unchanged. An author is who sent an envelope and decides its grants; whose words
it carries is its separate `provenance`, never read off the author. Every non-planner author's applied edit is surfaced as `edit-applied` with that
author as its source, its findings use that source, and it may requeue only its own park.
Serving a channel member protocol, resolving schema links and interpreting codec
bindings belong to the host's `onemessagebus serve`, not this engine.

**The planner-channel layout is published as a document.**
`schemas/planner-channel.json` is a `onemessagebus` schema bundle declaring
version `1.1.0` and carrying one layout, `planner-channel` — its queues and their
policies, its operations and authors, how an offer to each queue is prepared, and
the schemas those name — generated from the layout this engine compiles in through
the bus's own `LayoutDocument` and `SchemaBundle` types: the compiled-in layout is its one source, and the file is never edited by
hand. A host's bus links it from its configuration's `schemas` key at
`https://raw.githubusercontent.com/nickderobertis/onepipeline/v<version>/schemas/planner-channel.json`,
`<version>` the release its engine pin names, so its `onemessagebus` reads and
writes the channel directory this engine does. The engine itself keeps running
the compiled-in layout. Where the bus's step vocabulary cannot say what the
compiled-in preparation does, the document's bus differs from the engine, and
only there: a bare envelope that omits its author routes a command record that
omits it too, where the engine writes `author: planner`; one naming `author:
planner` routes a reply that keeps it, where the engine drops it; and a
malformed reply or command envelope is refused in the bus's words rather than
this engine's. Each of those reads back as the same record.

**A chain that stopped raises a finding.** A `member-died` published under
`oneagentgraph`'s provider rule, `provider-failure`, is read as an identity chain
that stopped when its cause — read through the linked `oneagentgraph::event::Cause`
— is `unclassified`, a candidate that ran and produced no usable result so the
chain did not move on, or `fallback_chain_exhausted`, a chain that attempted every
candidate it named and reached none. Either is raised as a non-blocking `finding`
of source `proposal` naming the node, or the run's observer, and the member: for
`unclassified`, the candidate it stopped at and what it stepped past; for
`fallback_chain_exhausted`, every attempted candidate in attempt order with its
identity, its failure kind (`unclassified` where oneharness named none) and its
detail. It fails nothing: the node settles on the death as any provider death
does, its `cause` the producer's word, and for `fallback_chain_exhausted` the
settlement's `detail` carries
`attempted: <identity> [<kind>]: <detail>; …` beside the dispatch's own. A
provider death of any other cause, and any death under another rule, raises none.

A plan is **one onetaskgraph project**, and a node is one task in it. Plan schema v3 = ai-orchestrator tracked-graph schema v7 node shapes (`agent` direct, lifecycle with `repo`, `kind: human`, nested `steps` on one branch, `expects_no_diff`, `context`, cross-DAG `run:<id>#<node>` refs, What/Why/Acceptance-criteria task prose, per-node `max_turns` and optional ordered `sets: [PATH=VALUE, ...]`), with: `repo` resolved through onevcs; new optional per-node `executor: NAME`; new optional `agent_graph: REF` overriding the default node-scope graph config; a **required** `title` on every lifecycle node and an optional `body` beside it, which are the subject and the prose its change request opens with, and an optional `draft: bool` beside those, default `false`, which leaves that change request as a draft at closeout for a person to lift; an optional `publish` beside those — reserved metadata key `onepipeline.publish`, carrying the same JSON value — which is `"land"`, the default and omitted when it is, or `"preserve"`, which keeps the node's work rather than landing it: at closeout no drafter runs and nothing is published, the session's branch is put on its identity's origin with `onevcs::preserve`, the session is closed so its worktree or pool slot is released at once, and the node settles `done` with outcome `preserved`, carrying `branch`, `head` — the commit the branch stands at — and `remote`, `pushed`, `already-on-origin` or `no-remote` as `onevcs::Preserved` answered; a branch level with its base settles `failed` as `empty-branch` exactly as a publication does, and a preservation the sibling refuses settles `failed` under `infrastructure-failure` carrying the branch, its head and `onevcs`'s reason, the work staying on the local branch; `status`, `results`, `monitor` and `watch` render the outcome as `preserved` with the branch and the head, and the run's `result.json` node and `summary.json`'s `preserved` entry carry `branch`, `head` and `remote` beside it; `publish` is refused by name below schema 3, as `draft` is, and `publish: "preserve"` is refused, naming the node and the rule, on a direct node, a `kind: human` node, an `expects_no_diff` node and beside `draft: true`, on a landing node that depends on one — nothing it builds on would ever reach a base — and any other value is refused, while a preserve node keeps every other lifecycle rule, the required `title` included; two optional placement overrides beside those, `pool: u32` and `overflow: N|unlimited`, which are `onevcs`'s own per-open overrides copied onto the session request exactly as written — `pool: 0` still counts against `overflow`, and `overflow: unlimited` opts the open out of the cap; onepipeline adds no vocabulary of its own — and refused by name below schema 3 exactly as `draft` is; and **no `done_when`** — v7's judge-only bar is retired here, because onejudge hands that field to the judge verbatim and the criterion belongs in the onejudge document the node-scope graph's worker already points at, written once. A per-node bar is the task's own `## Acceptance criteria`, which the judge reads as the first message of the transcript it is given. A plan still carrying `done_when` is refused **by name**, and the refusal says where the bar goes instead.

A preserve node may depend on any number of preserve nodes; a landing node (`publish` omitted or `"land"`, including `draft: true`) depending on one is refused with `depends_on_preserved` at load and every live edit. A node that lands nothing (a direct node, a `kind: human` or `kind: command` node, or an `expects_no_diff` node) may depend on one as an ordering edge: it is dispatched after the preserve node settles, and the edge gives it no session base and the preserve node no stacking ancestry. Among its same-repository in-run preserve dependencies, none leaves placement unchanged, one is its base dependency, and several select the candidate whose stacking chain contains every other candidate. A stacking parent is the node's own base dependency: every link is a same-repository preserve dependency whose kept branch supplies the session base. Ordering-only paths through another repository, landing work or a non-lifecycle node never count as ancestry. Independent candidates are refused as a fan-in naming the node and candidates: a session starts from one kept branch and merging kept branches is not supported. A same-repository preserve dependency beside the node's own `base_branch` is refused as two answers to where its session starts. At dispatch, `SessionRequest.base` is the base dependency's settled kept `branch`, including a retry replacement's branch and when the dependent continues its own branch through retry or resume; the dependent's new branch still uses the branch template. A base dependency recorded `done` without a branch fails the dependent as `infrastructure-failure`, naming the dependency, before any dispatch, without falling back to the default base. Cross-repository preserve dependencies order only: the dependent starts from its own repository's base and refers to the other repository's work. Cross-DAG references are unchanged. Failed or skipped dependencies skip their dependents; retry re-points them to the replacement, whose kept branch supplies their base. Unequal repository spellings on a preserve edge must both resolve to readable identities or the edge is refused at load and live edit, naming both spellings; equal spellings still denote the same repository when identity lookup is unreadable. If dispatch-time identity resolution changes the accepted base decision, the dependent fails as `infrastructure-failure` before dispatch.

`schema_version: 3` is the change that made the change request the plan's to state, and it is **additive**: this build reads **3, 2, and 1**, and what each version added is keyed to the version the *document* declares. A lifecycle node needs a `title` at 3; a plan written before it states none, and its publication takes no subject of its own — which is onevcs deriving one from the branch's own conventional commits, a better subject than anything this layer could compose about work it did not do. A plan below 3 naming `body` is refused **by that field's name**, exactly as a field no schema ever had is: the field is what its author has to act on, not the number the document was written at. `done_when` is answered the same way at every version — it is not a field of this schema, and the refusal says where the review bar goes instead. `verify_via_ci` is retired on the same terms and refused by that field's own name at every version: it was accepted here and read by nothing, and what it asked for is now observed rather than declared — a `change-auto` publication watches the host's own required checks to their conclusion, so the refusal names that policy rather than leaving its author to guess what asks for CI verification now. The **only** version refusal is a number this build has never written, and it names the versions that are read. Every optional field is omitted from what this crate writes when it is empty, so a plan round-trips as the file wrote it.

Where a plan lives: a run is launched by naming a **qualified onetaskgraph project id** — `otg:plan-store` — which reaches `onepipeline start <qualified-project-id>`. A plan file is not a launch input at any schema version. The id is qualified by **source**, so a `local-md` project id is launchable directly, with no copy into a remote system first. Nothing special-cases a remote source. That is the flow: author locally, read it back, run it, and copy it up only when it should become durable.

A project launch excludes withdrawn tasks before assigning node ids or projecting any status.
A task whose store status category is `Cancelled` is withdrawn unless its
`onepipeline.settlement` records `cancelled` and its projection-only
`onepipeline.projected_status` records `cancelled`. The latter is additive engine-owned
metadata recording the board word projected beside a settlement. A park records `parked`,
so a person's subsequent close wins and the task is excluded. The one residual is a
`cancelled` settlement with no recorded board word: it is kept for compatibility. Other
status categories remain members. A remaining task depending on an excluded task refuses
launch before dispatch, naming both qualified task ids and the cancellation status name
reported by the store.


Where a plan lives, when it spans sources. *Recorded as an amendment on the ruling of the planner who owns this contract, for ai-orchestrator's multi-source plans (node `op-multi-source-plans`), with the approved text above unedited; entry 106 of `docs/contract-divergences.md` records it.* **A plan spanning sources is a home project plus the member projects its `onetaskgraph.members` names**, never one project with members in several sources. The launched id is the **home** project's qualified id; its members are the store's to keep — at most one per other source, each naming its home at `onetaskgraph.member_of` — and the plan is read as one graph and driven as one run. The read asks the store for the home with its members (`TaskRequest.include_members`): a task of the home's project in the home's source, or of a member's project in that member's source, is a node of the plan, and a task of any other source or project is refused as before, naming it. A blocking edge between tasks of two of the plan's sources is a dependency of the plan, resolved through the far task's `onepipeline.id`; a far end outside the plan is refused as before. A member task's `task_record` carries `source`, the source its item is in, and a home task's carries none, so a record written before a plan could span sources reads as it did; a run journalled with the field cannot be adopted by an engine older than the one that writes it. Every per-task check — `require_rendered` among them — applies to a member's tasks as to the home's, and a node's `repo` is still its task's first `repositories` entry. **Each settlement is written where its task lives.** The write-back finds a lineage's item in the task's own source, and creates items through the store's routed member copy into the home's source, so the store's `routes` place each one and the engine never chooses a source. Its landed baseline accepts an item only in the home's source or in the source of one of the run's actual member projects — a member task's own as the launch read it, or a member the home's `onetaskgraph.members` names, such as one the store created for a routed live `add` — and refuses any other, a source the home's source merely routes to included; `writeback-landed.json` and `writeback-projections.jsonl` keep their schemas, each item's destination naming its own source. A live `add` whose node names a `repo` the home's source routes elsewhere lands in that source's member project, created if the plan had none there. The words, the `queued` claim, its release at closeout and `delivers` behave as for a single source, for every item of the plan in whichever source it lives.

A home in the plan's source, its member in a second, and a task record of each as a loaded node carries it:

```json
{
  "multi_source_plan": {
    "launched": "plans:spanning-board",
    "members_key": "onetaskgraph.members",
    "member_of_key": "onetaskgraph.member_of",
    "members": ["linear:spanning-board"],
    "home_task_record": {"id": "spanning-board/000-core", "title": "feat: ship core"},
    "member_task_record": {"id": "spanning-board/001-adopt", "title": "feat: ship adopt", "source": "linear"}
  }
}
```

**A plan is one onetaskgraph project; a node is one task in that project.**

* The plan-level fields — `schema_version`, `goal`, `name`, `concurrency`, `export_edges` — are reserved metadata keys `onepipeline.<field>` on the **project**, carrying the same names and the same JSON types the schema-3 plan document uses. The project's own `title` is the plan's name when `onepipeline.name` is absent. `onepipeline.export_edges` is optional, default `[]`, and is described under **Repository publication boundary** below.
* A node's **id** is the reserved metadata key `onepipeline.id` on the task: required, and unique within the project. It is a metadata key rather than the task's native id because a native id is opaque in a remote system, and a node id has to survive a copy between two sources.
* A node's **task prose** is the onetaskgraph task's `content`.
* A node's **title** is the onetaskgraph task's `title`. Every source carries one, so a title that is blank is the store's way of carrying none, and a lifecycle node whose task's title is blank is refused for the `title` schema 3 requires of it.
* A node's **deps** are real onetaskgraph dependency edges — the `blocks` edges arriving at this task — resolved to node ids through each far task's own `onepipeline.id`. An edge whose far end carries no `onepipeline.id` is refused where the plan is read, naming both ends. A cross-DAG `run:<id>#<node>` reference is the one dependency no edge can carry — it names another run's DAG, which is an item of no source — so it is the reserved key `onepipeline.deps`, which carries those references and nothing else.
* A node's **repo** is the first entry of its task's `repositories`. A `onevcs` identity that is not a normalized origin — a local checkout, named by its absolute path — is not a value that list can hold, and travels on the reserved key `onepipeline.repo`; a task naming a repository both ways is refused.
* A node's **classification** is its task's own `classification` as the store answers it — the task's own declaration and its own repositories, never its project's: a public task of a private coordinating project is public, a task recorded private stays private, and there is no plan-level visibility setting or metadata key. *Amended on this plan's approved proposal, entry 140 of `docs/contract-divergences.md`.* It is never a metadata key — a task stating `onepipeline.classification` is refused as not a node field — and it is omitted from the plan document while it is `public`, the default. Every repository the task names beyond the one `repo` carries is recorded in its `task_record` as `repositories`.
* A node's **delivers** is its task's own `delivers`: the tickets its work delivers, as qualified task ids, a bare entry naming the task's own source. It is never a metadata key — a task stating `onepipeline.delivers` is refused as not a node field — and a node whose task delivers nothing delivers nothing. An entry that is not a qualified task id, and two nodes of one plan delivering the same ticket, are refused where the plan is read and where an edit introduces them, naming the node and the entry, or both nodes and the ticket.
* Every remaining schema-3 node field — `kind`, `persona`, `max_turns`, `sets`, `skills`, `expects_no_diff`, `context`, `parked`, `executor`, `agent_graph`, `repo_type`, `workflow`, `merge_policy`, `base_branch`, `branch`, `body`, `draft`, `execution_checkout`, `pool`, `overflow`, `steps`, `resume`, `adoption`, `consumes` — is a reserved `onepipeline.<field>` metadata key carrying the same JSON value the plan document carried under that name. A retired field is refused by its own name here exactly as it is in a plan document.

Every validation a plan document crossed is applied at the point a project is read, before any provider time is spent: the shape rules, the reference rules, acyclicity, the required title on a lifecycle node, a key no plan field answers to, and the named refusal for each retired field.

**Command steps.** *Recorded as an amendment on the ruling of the planner who owns this contract, for node `op-generic-primitives`, with the approved text above unedited; entry 152 of `docs/contract-divergences.md` records what this build decided beyond it.* A node may be `kind: command` with `command: [argv...]` — a program and its arguments, run with **no shell** — and an optional `timeout_seconds` (a positive whole number; absent is no deadline at all). It is the one node kind beside `agent` and `human`. In a store they are the reserved metadata keys `onepipeline.kind` (`"command"`), `onepipeline.command` and `onepipeline.timeout_seconds`. The loader refuses, naming the node and the field, a command node with no `command` or a blank program, one carrying a field only a dispatch, a session or a person reads (`persona`, `max_turns`, `context`, `executor`, `agent_graph`, `repo`, `steps`, `resume`, `expects_no_diff`, `draft`, `branch`, `base_branch`, `sets`, `publish: "preserve"`), `command` or `timeout_seconds` on any other kind, and a step of `kind: command`. Its `task`, where it has one, is a description no one is judged against: C6b and C7's `require_rendered` exempt it as they exempt a human node. When it is eligible the engine runs it from the launch directory with the driver's environment plus `ONEPIPELINE_RUN_ID`, `ONEPIPELINE_NODE_ID`, `ONEPIPELINE_RUN_ROOT` (the run's own directory, absolute) and `ONEPIPELINE_PLAN` (the run's qualified project), and — where the run belongs to a flow — `ONEPIPELINE_FLOW` and `ONEPIPELINE_LAUNCHER_SESSION` as the launch recorded them, so a run the command starts joins the same flow and is owned by the same session (`docs/stop-guard.md`'s *Runs launched in a flow*). Its stdout and stderr are kept, appended, in `<run>/commands/<node>.log`. It dispatches no agent and opens no session; it is journalled `command-started` (`command`, `log`, and `timeout_seconds` where it has one — the record that makes it `running`, in place of a `node-dispatched`) and `command-exited` (`ending`: `exited`, `timed-out`, `cancelled` or `not-started`; `exit_code` where it exited with one; `duration_ms`), and is counted against the plan's `concurrency`. It settles `done` on exit 0; `failed` with outcome `command-failed` on any other exit or a command that could not be started, its detail the exit status and at most the last 2048 bytes of its stderr; `failed` with `command-timed-out` past its timeout, its process tree stopped; and `cancelled`, its process tree stopped, where a `cancel`, `drop` or `retry` reaches it while it runs. Then it unblocks its dependents and is written back like any node. **A command node whose driver died while it ran is run again from the start by `adopt`**, so a command must be safe to repeat. `results --json` is at `schema_version` 4: each settled node carries its standing settlement's `detail`, omitted where it has none, which is where a failed command's exit status and stderr tail are read. Journal kinds `command-started` and `command-exited` are in `PIPELINE_KINDS`, and `schemas/events.json` is at bundle version `2.1.0`.

**Repository publication boundary.** *Recorded as an amendment on the user's ruling on the repository publication boundary design, whose shared interfaces it states; what this build decided beyond that text is entry 116 of `docs/contract-divergences.md`, a proposal.* A node's **clearance** is the stricter of its classification and the effective visibility `onevcs` holds for every repository it names — its `repo` and its `task_record.repositories` — so `unknown`, local-only and unregistered repositories are private, and nothing downgrades a clearance; a node naming no repository takes the stricter of its dependencies' clearances. A plan is **mixed** when it holds a private node and a public node that names a repository. Project metadata `onepipeline.export_edges` is a list of `{from, to, source_directory, target_directory, accepted_opaque?}`, default `[]`, whose ids are node ids of the plan's own graph; both directories are relative, normalized paths (no root, `.`, `..`, empty segment, `.git` or backslash). Each edge's optional `accepted_opaque` list of strings defaults to `[]` and is validated at load by `onevcs::validate_accepted_opaque`, using onevcs's Export contract alone. It is passed to `ExportRequest::accepted_opaque` and recorded beside its edge in the private `<run>/exports.json`. Patterns are read from the launch plan only: every author's reply, `add`, `requeue` or `amend` carrying `export_edges` or `accepted_opaque` is refused. A pattern is only as trustworthy as whatever approval gate the host holds the launch plan to. No public task, boundary section, description, write-back, relayed event or printed public-node output carries a pattern. At load (`start`, `plan check`, `adopt`) and at every live edit an ordinary dependency from a private node to a public destination is refused, and so is an edge that dangles, is declared twice, is one of two edges into one consumer, or names a dependency the consumer does not state; a producer that is not a private lifecycle `publish: "preserve"` node; a consumer that is not a public lifecycle node, or that names an alternate private context — another private dependency, a `base_branch`, or, in a document, a `branch` or `resume`; and a consumer whose id, title, task, body, amendment or context, or either directory, carries a term of the run's private repositories. Every such refusal carries the engine-owned guidance `onepipeline boundary guidance [--json]` prints: one typed value — `schema_version` (`2`), the ordered `steps` `generalize`, `preserve`, `export`, `consume`, the `producer` requirements, the `coordination` lines (one private canonical plan holding the whole graph and the export dependency, each task's own visibility with no plan-level setting, a public task's neutral public projection carrying no private dependency or backlink, and screening left on), a synthetic `example` of a private `publish: "preserve"` producer, a public consumer, their `onepipeline.export_edges` entry and the consumer's projection, and the one-line `summary` a refusal appends — which the host's planner injection and plan check read rather than restate (entry 140). An export edge orders the consumer after its producer and carries nothing else: no cross-repository reference, no adoption wait, and no `depends_on_preserved` refusal. When the consumer is dispatched, the producer's kept branch is made reachable from its registered checkout and `onevcs::export` writes the edge's directory as one neutral commit on the public base, on a local branch `<host prefix>public/<opaque id>/task-<ordinal>`, which the consumer's session continues; the run records it privately in `<run>/exports.json` and every later dispatch, retry replacement, requeue and adopting driver starts from that same branch, a producer superseded by a replacement is exported anew, and nothing falls back to the default base. An export `onevcs` refuses — a change outside the source directory, a private term in a file, a path or a source commit's metadata — settles the consumer `failed` under `infrastructure-failure` in `onevcs`'s neutral words before any dispatch. In a mixed plan every dispatch's task ends with a `## Repository boundary` section carrying the template context `{"boundary": {"mixed": true, "clearance": "public" | "private", "export_directory"?: string, "target_directory"?: string}}` and its side's guidance; a producer cuts `export/<opaque id>` and a public node `public/<opaque id>/task-<ordinal>`, each under the host's branch prefix, and a public node's drafter names the run by `$ONEPIPELINE_RUN_ID` rather than spelling it. A single-visibility plan gets none of it, and its dispatches are composed byte for byte as before. The run's **term scope** is the `onevcs` identity of every private repository its plan names, resolved again whenever an accepted edit changes what the graph names, and every check the engine runs on the run's behalf derives its terms from it alone — publication, preservation and description at closeout and at `shutdown`, export, every write-back write a store whose configuration opts into the boundary makes (the engine supplies that store's `WritePolicy` from the linked `onevcs` with the scope), `boundary validate-envelope`, and every direct submission and every command the reconciler takes up; a plan naming none passes an empty scope and derives nothing, and `publish-branch` and `repo-recover`, acting outside any run, pass their own `--term-scope` or none, which is the host's registered private and unknown identities. `onepipeline boundary validate-envelope --run RUN` is a judge of what is offered to a run's queues, under the message bus's own command protocol: `onemessagebus` 0.11.1 has no validators, so a bus runs it as a hook through a wrapper that hands it the message and keeps the message on a pass, and the verb and its exit statuses are unchanged. It reads the document the bus hands it on stdin — a reply envelope, a routed command record or a surface — and passes anything of a plan that is not mixed, which has nothing private that could reach anything public; in a mixed plan it judges every command addressed to a public node over its whole prospective payload, every command addressed to a private node as passing, and text addressed to no node as public, and exits `0` to pass, `1` to refuse with a neutral reason on stderr, and `2` where it cannot decide, which the bus never sends: a command naming a node with no clearance, or a check `onevcs` answers unavailable. It keeps no cache; `--fingerprint` prints the digest of the run's scope, its clearances and the terms each scoped repository contributes, which a bus pass cache keys a pass by beside the payload's bytes. The engine applies the same judgement to every `reply`, `note` and `attest` before anything is queued or applied, and to every command its reconciler takes up, a dead driver's claimed ones included, leaving a command that names no node of the run to its own refusal of it.

```json
{
  "boundary_plan": {
    "schema_version": 3,
    "name": "generic-examples",
    "concurrency": 2,
    "tasks": [
      {"id": "generalize", "repo": "service", "persona": "engineer", "title": "feat: generalize the example", "publish": "preserve", "classification": "private", "task_record": {"id": "generic-examples-board/000-generalize", "title": "feat: generalize the example", "repositories": ["github.com/owner/service", "github.com/owner/notes"]}},
      {"id": "examples", "repo": "library", "persona": "engineer", "title": "feat: add examples", "deps": ["generalize"]}
    ],
    "export_edges": [
      {"from": "generalize", "to": "examples", "source_directory": "examples/generic", "target_directory": "examples"}
    ]
  },
  "boundary_accepted_opaque": ["*.jpg"],
  "boundary_context": {"boundary": {"mixed": true, "clearance": "public", "target_directory": "examples"}},
  "boundary_guidance_steps": ["generalize", "preserve", "export", "consume"],
  "boundary_guidance_schema_version": 2,
  "boundary_guidance_example": {
    "tasks": [
      {"id": "generic-example-producer", "visibility": "private", "publish": "preserve"},
      {"id": "generic-example-consumer", "visibility": "public"}
    ],
    "export_edges": [
      {"from": "generic-example-producer", "to": "generic-example-consumer", "source_directory": "examples/generic", "target_directory": "examples"}
    ],
    "projection": {"task": "generic-example-consumer", "visibility": "public", "dependencies": [], "backlinks": []}
  },
  "validate_envelope_exits": {"pass": 0, "refuse": 1, "unavailable": 2}
}
```

**C6b — every dispatched task states its acceptance criteria.** *Recorded as an amendment on the user's ruling, relayed by the manager of run `task-templates` as its contract C6b, with the approved text above unedited; it is a **breaking** change, entry 91 of `docs/contract-divergences.md`.* A task body is refused unless it holds **exactly one** line reading `## Acceptance criteria` and, before the next line opening a level-2 heading (`## `) or the end of the body, at least one list item (`- ` or `* ` or `N. `) whose text is not blank. The heading line may carry trailing whitespace and a list item may be indented; nothing else is loosened, so a deeper heading (`### Acceptance criteria`), a `+ ` or `N) ` item, and prose with no item do not count. It is checked at plan load — `start`, `plan check`, and `adopt`, before anything is written, attached or `--detach` — on every agent node's task and on the task of every agent step inside `onepipeline.steps`, an `expects_no_diff` node or step included; a `kind: human` node, and a `kind: human` step, is exempt, because nothing is dispatched for it and no judge reads a bar off it. `adopt` checks the run's plan of record and skips a node settled `done`, which is never dispatched again, so refusing the run over one would strand finished work and protect nothing; every other node, a `failed` or `cancelled` one included, can still be dispatched with its stored task and is held to it. It is checked, too, on the task text an `add`, `retry` or `requeue` states — the node an `add` or `retry` carries, and the node a `requeue` produces when its `amend` states `task`, `steps` or `kind` — refused before anything is applied, so the run's graph is unchanged by it; an edit that states no task text re-checks nothing. A refusal names the node, the step where there is one, and exactly one rule, checked in this order and spelled exactly: `no criteria section`, `criteria section repeated`, `no criteria listed` — rendered `node '<id>': <rule>`, or `node '<id>': step '<step>': <rule>`. Nothing is silently repaired: the rendering that places an amendment into a task's criteria section keeps its placement logic, and a task reaching it has already passed. The check is public, as `onepipeline::plan::check_criteria(task: &str) -> Result<(), CriteriaRule>`, whose `CriteriaRule` — `NoSection`, `Repeated`, `NoneListed` — spells each rule through `as_str` and `Display`, so a host applying the same rule to a task it renders, `template check` among them, reaches this one rather than restating it.

The C6b rule, as `check_criteria` answers it:

```json
{
  "criteria_rule": {
    "heading": "## Acceptance criteria",
    "section_ends_at": "## ",
    "list_markers": ["- ", "* ", "N. "],
    "rules": {
      "NoSection": "no criteria section",
      "Repeated": "criteria section repeated",
      "NoneListed": "no criteria listed"
    },
    "exempt_kind": "human",
    "adopt_skips_status": "done",
    "checked_at": ["start", "plan check", "adopt", "add", "retry", "requeue"],
    "refusal": "node '<id>': <rule>",
    "step_refusal": "node '<id>': step '<step>': <rule>",
    "examples": [
      {"task": "## What\nBuild it.\n\n## Acceptance criteria\n- It builds.\n\n## Additional info\nRun the gate.", "rule": null},
      {"task": "## What\nBuild it.\n\n## Acceptance criteria\n1. It builds.", "rule": null},
      {"task": "## Acceptance criteria  \n  * It builds.", "rule": null},
      {"task": "## What\nBuild it.", "rule": "NoSection"},
      {"task": "## Acceptance criteria\n- It builds.\n\n## Acceptance criteria\n- It ships.", "rule": "Repeated"},
      {"task": "## Acceptance criteria\n-   \n\n## Additional info\n- a note, not a criterion", "rule": "NoneListed"}
    ]
  }
}
```

**C4, C6a, C7 and C8 — task templates, registered and layered here, rendered by onetaskgraph.** *Recorded as an amendment on the user's ruling, relayed by the manager of run `task-templates` as its contracts C4, C6a, C7 and C8, with the approved text above unedited; entry 94 of `docs/contract-divergences.md` records the manager's rulings made while it was built.* A task's shape is a template its host owns. onepipeline registers named templates, layers every name the one way, states the resolved template as onetaskgraph's **loader document** (that product's C3b), and checks. **It never creates an item, renders into a store, or regenerates one**: onetaskgraph does, from the loader document a caller hands it, and onetaskgraph never calls onepipeline. The one template this crate ships is the dispatched task, `plan-task`. Every other name is a host's own.

*C4, registration and layers.* The **host root** is the first of `--template-root DIR` (on `start`, `plan check` and every `template` verb), `ONEPIPELINE_TEMPLATE_ROOT`, and — on `start`, the one of them that reads a launch config — the launch config's `template_root`. The flag and the variable are relative to the working directory, the key to the launch directory. `template_root` and `require_rendered` are keys of launch-config `schema_version: 12`, refused by name in a document declaring an earlier one and refused blank. A root that cannot be read is refused naming the rung that named it. The resolved root is retained in the launch record as `template_root`, absolute and omitted where none was named, and replayed by `adopt`, which takes no flag. `<root>/templates.yaml` registers names: `onepipeline_templates: 1` and `templates:`, a mapping from a name matching `^[a-z][a-z0-9-]*$` to `{role: task|document|project, description: <non-empty>}`, where role `project` is a template whose rendering is a project's description. Every key is required and an unknown key is refused. A root without the file, like no root at all, registers only `plan-task`. `plan-task` is pre-registered, with role `task`, and declaring it again is refused. Only the host registers; a repository only overrides a registered name. A name resolves through these layers, and the first that holds it wins:

1. **explicit**, the file `--template FILE` names, on `template resolve` and `template check`;
2. **repository**, `<checkout>/.onepipeline/templates/<name>.md.j2`, where the checkout is `--repo DIR`, else the one `onevcs` resolves the single `--repository ORIGIN` to, else the working directory; at plan load, a lifecycle node's publication checkout, or the launch directory for a direct node;
3. **host**, `<root>/<name>.md.j2`;
4. **built-in**, `plan-task` only.

*Amended on the user's ruling, relayed by the manager of run `Design-documents-show-exact-contracts--per-unit-architecture-and-graded-reversibility`:* a winning file may **extend a lower layer's file for the same name**, replacing only the blocks it overrides. When `<name>` resolves at a layer, every layer strictly below it whose directory holds `<name>.md.j2` is reachable from the chain under the reserved name `onepipeline/<layer>/<name>.md.j2`, the lower layers taken in the order above: the explicit layer reaches `onepipeline/repository/<name>.md.j2` and `onepipeline/host/<name>.md.j2`, the repository layer reaches `onepipeline/host/<name>.md.j2`, and the host layer reaches no lower-layer name. The built-in base keeps its one name and has no `onepipeline/built-in/` alias. A repository replaces one block of the host's `design-doc`, and keeps everything else, with `{% extends "onepipeline/host/design-doc.md.j2" %}` and that one `{% block %}`. The chain resolves over the loader document's `search_path` — the resolved file's own directory, then each such lower layer's directory, in layer order, so a lower file's own `extends`, `include` or `import` of a sibling in its directory still loads, and a sibling name the upper directory also holds resolves to the upper one — and then its `templates`: the embedded base, registered as `onepipeline/plan-task.md.j2`, then each such lower layer's file, whole, under its reserved name, in layer order. A reserved name for a layer that does not hold the file is not found, and the chain is refused as one that does not load, naming the layer and the file of the template that named it. A lower file that is there and cannot be read as text — unreadable, not a file, a link to nothing, or not UTF-8 — is not registered, and a chain naming its reserved name is refused as that, naming the lower layer and the file's absolute path, never as not found. Every `onepipeline/` name — the base's and each `onepipeline/<layer>/` name — is the engine's: a layer directory holding a file at that relative path is found before it. The **digest** is onetaskgraph's, taken over the files the chain actually loads, so a lower file registered and never loaded changes nothing: a chain that names no reserved lower-layer name and no file only a lower layer's directory holds — every template that extends nothing among them — keeps the digest it had before lower layers were reachable, and a name no lower layer also holds resolves to exactly the loader document it did. A chain that does extend a lower file has a digest covering both files, so changing either changes it, and C7 reads `template changed since rendering`. A name no registration declares is refused as `template <name> is not registered`, naming the registration file read. A registered name no layer supplies is refused as `no template for <name>`, naming every path searched. There is never an empty fallback. The base declares exactly `acceptance_criteria`, a required list of strings, and renders `{% block before_criteria %}`, the fixed line `## Acceptance criteria` and a blank line outside every block, one `- ` item per entry with continuation lines indented two spaces, `{% block more_criteria %}` and `{% block after_criteria %}`. A child may redeclare `acceptance_criteria` with a default where `more_criteria` supplies items.

*C6a, validation.* The template is checked without rendering it. Its chain loads, and for role `task` it extends `onepipeline/plan-task.md.j2`, followed through each literal `extends` where the stated loader document finds it — in the file's own directory, a lower layer's directory, or, for a reserved lower-layer name, into that layer's file — and declares `acceptance_criteria` as a list of strings. A repository override of `plan-task` is held to the same, so one that extends `onepipeline/host/plan-task.md.j2`, which extends the base, passes, and one that extends only a lower file that does not reach the base is refused. Roles `document` and `project` require nothing more. Nothing is probe-rendered, so how a template uses its variables is unconstrained. The rules are spelled `does not extend onepipeline/plan-task.md.j2` and `acceptance_criteria not a list of strings`, each refusal naming the layer and the file. Each **rendering** of a role-`task` template is held to C6b on this side, **after the write**. A criteria-less rendering can therefore sit in a store, and it is never dispatched: plan load and `plan check` refuse the node, and `template check --rendering` refuses the text.

*C7, rendered-only plans, opt-in.* `require_rendered` is `--require-rendered <true|false>` on `start` and `plan check`, then `ONEPIPELINE_REQUIRE_RENDERED`, then — on `start` — the launch config's key. It defaults to `false`, and is retained in the launch record, omitted when `false`, and replayed by `adopt`. When `true`, plan load refuses an agent node that fails any of these, checked in this order. Steps are held to C6b only.

1. **Provenance.** `onetaskgraph.template`'s `template` is `onepipeline:<name>` for a registered role-`task` name. Otherwise the refusal is `not rendered: no provenance`, or `not rendered by onepipeline: <template>`.
2. **Template.** The chain resolved now, under C4, has the recorded `digest`. Otherwise the refusal is `template changed since rendering`, naming both digests, the layer and the file.
3. **Body.** The SHA-256 of the stored content equals `body_digest`. Otherwise the refusal is `body differs from its rendering`.

The check reads no answers and renders nothing, so it answers the same over a copy of the item on a board that keeps none. **Accepted weakness: it trusts the recorded provenance.** A digest written by hand to match a hand-written body passes. Each refusal names its remedy, `onepipeline template resolve <name> --json | onetaskgraph task render <qualified id> --template-loader -`, adding `--answers FILE` with every required answer where the provenance is missing or foreign. `template check --item` names the same remedy with `task render` read as `document render` for a role-`document` item and as `project render` for a role-`project` one.

*C8, the verbs.* `onepipeline template list [--json]`, `template resolve <NAME> [--json]` and `template check <NAME> [--rendering FILE|- | --item <ID>]` take `[--repo DIR] [--repository ORIGIN]... [--template-root DIR]`, and `resolve` and `check` take `[--template FILE]`. None writes to a store. They are `onepipeline::verbs::template_list(&TemplateOptions) -> Result<TemplateList>`, `template_resolve(&str, &TemplateOptions) -> Result<ResolvedTemplate>` and `template_check(&str, &TemplateOptions, &TemplateCheck) -> Result<TemplateChecked>`, rendered by `render_template_list`, `render_template_resolved` and `render_template_checked`. The types and every name below are in `onepipeline::templates`.

* `list` answers every registered name, `plan-task` first, with its role, its description, and the layer and path it resolves at now, both null where no layer supplies it.
* `resolve --json` prints the loader document: `reference` `onepipeline:<NAME>`, `entry`, `search_path`, `templates` holding the embedded base and each reachable lower layer's file inline, and `digest`, with `name`, `role`, `layer`, `path` and `chain` beside it. `path` is null for the built-in. `chain` is a list of `ChainedFile`, `{"name": <string>, "layer": "explicit"|"repository"|"host"|"built-in", "path": <absolute path>|null}`, one per file the chain loaded, in the order onetaskgraph loaded them, which is the order its digest is taken in: the base is `{"name": "onepipeline/plan-task.md.j2", "layer": "built-in", "path": null}`, a reserved name carries the lower layer and that file's path, and any other name the layer whose directory supplied it and that file's path. onetaskgraph ignores the extra keys, so the output pipes straight into `--template-loader -`.
* `check` applies C6a to the resolved template. With `--rendering` it also applies C6b to that text for role `task`, and accepts any text for roles `document` and `project`. With `--item` it applies C7's three checks to that stored item — a task, a document or a project, as the name's role says — read through the linked store, and C6b too for role `task`. It exits `0`, or is refused naming the rule.

The template surface, as the verbs and the launch name it:

```json
{
  "task_templates": {
    "built_in": "plan-task",
    "base": "onepipeline/plan-task.md.j2",
    "criteria_variable": {"name": "acceptance_criteria", "type": "list", "items": "any", "required": true, "description": "What must be true when this task is done; each entry is one criterion. A string, or an object whose `verifier` is `judge`, is judge-verified: proof nothing committed will re-run, such as a measurement, a comparison against an external system, a hosted preview check, a manual journey or a claim in the report, which the judge holds to the worker's own evidence. An object whose `verifier` is `merge-path` is merge-path-verified: a property a committed check asserts, where the merge path runs that check. It names that `check` (a test file or test id, a lint rule, a recipe or target, as the repository names it) and the `merge_path` check that runs it on this change (a required check name exactly as onevcs reports it for the repository's base, or `pre-push` for the repository's pre-push hook), neither holding a backtick.", "schema": {"type": "array", "items": {"oneOf": [{"type": "string", "minLength": 1}, {"type": "object", "additionalProperties": false, "required": ["criterion", "verifier"], "properties": {"criterion": {"type": "string", "minLength": 1}, "verifier": {"const": "judge"}}}, {"type": "object", "additionalProperties": false, "required": ["criterion", "verifier", "check", "merge_path"], "properties": {"criterion": {"type": "string", "minLength": 1}, "verifier": {"const": "merge-path"}, "check": {"type": "string", "minLength": 1, "pattern": "^[^`]+$"}, "merge_path": {"type": "string", "minLength": 1, "pattern": "^[^`]+$"}}}]}}},
    "registration": {"file": "templates.yaml", "version_key": "onepipeline_templates", "version": 1, "entry_keys": ["role", "description"], "optional_entry_keys": {"plan_output": false}, "roles": ["task", "document", "project"], "name_pattern": "^[a-z][a-z0-9-]*$"},
    "host_root": {"flag": "--template-root", "environment": "ONEPIPELINE_TEMPLATE_ROOT", "config_key": "template_root", "config_schema_version": 12, "launch_record_key": "template_root"},
    "require_rendered": {"flag": "--require-rendered", "environment": "ONEPIPELINE_REQUIRE_RENDERED", "config_key": "require_rendered", "config_schema_version": 12, "launch_record_key": "require_rendered", "default": false},
    "layers": ["explicit", "repository", "host", "built-in"],
    "repository_dir": ".onepipeline/templates",
    "extension": ".md.j2",
    "reference_prefix": "onepipeline:",
    "rules": {
      "not_registered": "template <name> is not registered",
      "no_layer": "no template for <name>",
      "not_extended": "does not extend onepipeline/plan-task.md.j2",
      "criteria_type": "acceptance_criteria not a list of criteria",
      "no_provenance": "not rendered: no provenance",
      "foreign": "not rendered by onepipeline",
      "template_changed": "template changed since rendering",
      "body_changed": "body differs from its rendering"
    },
    "remedy": "onepipeline template resolve <name> --json | onetaskgraph task render <qualified id> --template-loader -",
    "loader_document_keys": ["reference", "entry", "search_path", "templates", "digest"],
    "resolved_keys": ["reference", "entry", "search_path", "templates", "digest", "name", "role", "layer", "path", "chain"],
    "listed_keys": ["name", "role", "description", "layer", "path", "plan_output"],
    "list_keys": ["registration", "templates"],
    "checked_keys": ["name", "role", "layer", "path", "digest", "checked"],
    "verbs": ["list", "resolve", "check"]
  }
}
```

```yaml
# <template root>/templates.yaml
onepipeline_templates: 1
templates:
  follow-up:
    role: task
    description: Work a finished node leaves for later.
  design-doc:
    role: document
    description: A design document a run writes before it builds.
  plan-description:
    role: project
    description: A plan's own description, with its plan-level answers.
```

**onepipeline links the store, it does not drive a binary.** `onetaskgraph-core` is a normal dependency of this crate, with the `github-projects` and `linear` plugins compiled in beside the ones the core carries, and every plan read and every write-back call goes through its `Engine` in process: a store answer arrives as that library's own types, and a failure is classified by matching its typed errors, never by an exit status or a message. The release that answers is the one this build's lock resolves, named once for the whole family and recorded in the engine's bill of materials like every other linked library, so there is no second artifact on a host whose version could drift from it and no version to check at launch. Each plan read and each write-back attempt builds its engine from configuration afresh, so a hosted source's read of its whole board never outlives the one logical command it served. `ONETASKGRAPH_BIN` names nothing: it is kept out of the environment the store's configuration is read from, and a host that still sets it reads its plans exactly as one that does not. A store that cannot be read — a configuration that does not load, a source that could not answer — is refused at launch as a store that cannot be read, distinct from a plan its author must fix, and neither refusal creates a run root or dispatches a node.

**Status writes back; the journal does not move.** As a node's state changes, onepipeline writes that state onto its task's status category: `queued` while a driver drives the run and the node waits, `in-progress` while it is dispatched, `done` when it settles done, and `cancelled` when it is parked or dropped. Before its first dispatch, every driver — the one a launch starts and the one an adoption starts — waits for one attempt at projecting the whole plan, bounded by the store's command deadline, so every task the run has claimed reads `queued` before any of that work starts; an attempt that fails or times out is reported, and the dispatch goes ahead. At closeout, whether the run settled or was stopped, a node that never started is written `todo`, which releases the claim. Each node's `delivers` is written onto its task, and the tickets those tasks deliver move by the store's own relation between the two: onepipeline writes no ticket itself. The settlement detail goes to reserved metadata. The run journal and the run ledger stay onepipeline's, and the plan of record is still the graph the run is executing, projected from that journal under this run's ownership lock rather than re-read from the store.

**Live edits write through.** Every accepted graph edit updates the onetaskgraph project's tasks after the reconciler commits it to the journal. Write-back is best effort and retried off the reconcile loop: a slow or unavailable store is reported and never changes an edit ruling, a node settlement, or a scheduling decision.

A store is configured in onetaskgraph's own document, `onetaskgraph.yaml`, discovered by the linked library exactly as its own CLI discovers it — for a plan read, from the directory the process runs in; for the write-back, from the directory the launch record names — with the `ONETASKGRAPH_*` settings and `secrets.env` of the engine's own environment layered over it, and a source's credential read from the environment variable its configuration names. So which backend a plan lives in is the operator's, and this crate ships no configuration surface of its own for it. `examples/plan-store/` is one such store, holding the example plans this crate ships.

Per-node **controls** — what a node declares about how its dispatch runs, as against what it is asked to do — reach that dispatch as node-scope overrides on its agent-graph launch, applied after the run-wide `--node-set`s: `max_turns` is the worker member's own turn ceiling. A node also carries `sets: ["PATH=VALUE", ...]`, an optional ordered schema-3 array (default `[]`, omitted when empty), mapped one-to-one from task metadata `onepipeline.sets`; a step has no `sets`. For every agent dispatch, including each lifecycle step, the engine composes effective run-wide node sets, persona, `max_turns`, then the containing node's sets, so the last entry for a path wins. The `pr-author` drafting dispatch receives none of those node overrides. `PATH=VALUE` is oneagentgraph's dotted-path grammar, applied by its own loader to the effective graph: a step's `agent_graph` wins over its node's, then the launch default applies. This includes member and side `oneharness_config` and `.model` fields where that graph schema permits them; a list-form `judge` has no invented index syntax. Plan load and edits refuse malformed entries or values the actual graph cannot apply, naming node, step where relevant, graph and entry; `human` and `expects_no_diff` nodes reject nonempty sets. Schema-1 and schema-2 plans naming `sets` are refused by that field's name. A control this build accepts and cannot apply refuses the plan at validation, and refuses the launch again where it is composed; neither path may fall back to a default. A control a dispatch could not run under is not representable on the dispatch at all — `max_turns` is a `NonZeroU32` there, and the checked conversion from the plan's own `Option<u32>` happens at the trust boundary, so `max_turns: 0` is refused where the plan is read rather than by the member that could not start. A node with `steps` declares its persona, task, and turn budget on them, and a `kind: human` or `expects_no_diff` node — which has no dispatch — declares none of the three. **Node skills.** *Recorded as an amendment on the task of node `engine-node-skills`, which relays the user's request that a plan node name the repository skills its worker must use; entry 179 of `docs/contract-divergences.md` records it.* A node also carries `skills: ["NAME", ...]`, an optional schema-3 array of repository skill names (default `[]`, omitted when empty), mapped one-to-one from task metadata `onepipeline.skills`; a step has no `skills`. It is allowed on an agent node — direct, lifecycle, and one with `steps`, where every agent step's worker gets the node's list — and refused on a `kind: human` and a `kind: command` node. A name `oneharness_core::skills::validate_name` refuses, and a name stated twice, refuse the plan, naming the node; the order is delivery order and nothing else. Schema-1 and schema-2 plans naming `skills` are refused by that field's name. It is a per-node control: `skills` is the worker member's own `required_skills`, carried as `NodeControls.skills` and applied as the one override `members.worker.required_skills=<JSON array>` on every dispatch of the node, composed after `max_turns` and before the node's `sets`; the `pr-author` and reply drafting dispatches receive none. Plan load and edits refuse a node whose effective graph cannot apply that override, as they refuse a `sets` entry; a two-party member takes it from oneagentgraph graph schema 13 on, which the shipped `graphs/node-scope.yaml` declares. Each skill is **located twice**, both times by `oneharness_core::skills::locate`, so where a repository keeps a skill is stated in that crate alone. *The load check* runs beside the destination-repository rules wherever a plan is read — `plan check` and `start` — and for the node a live `add` or `retry` states, a `reparent` rewires, or a `requeue` amends in its `skills` or `repo`. It applies to each node that names skills and depends, at no depth, on a node of the same repository in the plan: a lifecycle node's skills are located from its repository's publication checkout, and a direct node's from the launch directory (`ONEPIPELINE_PROJECT_DIR` where that is set). A missing skill refuses the plan, naming the node, the skill, the repository and every path searched. A repository whose checkout this host cannot resolve leaves the node reported on stderr as not checked, and the plan loads. A node that does depend on a node of the same repository — two nodes naming one `repo` spelling, or two direct nodes — gets a stderr notice that its skills are checked at dispatch, because that dependency may be what adds one. *The dispatch check* runs where the executing machine has the worktree, before the worker starts: each skill is located from the worktree the dispatch runs in, and a missing one settles the node `failed` with outcome `invalid-node`, its detail naming the skill and the paths searched, with no worker turn and no second attempt.

`resume` continues a node on the branch its previous attempt preserved: `{branch, checkpoint?, completed_steps?}`. `branch` is the preserved branch. `completed_steps` names the steps that branch already carries, and a continuation skips exactly those and re-runs the rest — an absent or empty list re-runs the whole workstream, which repeats work but never skips it. `checkpoint` must be a commit reachable on the remote; a local-only revision is not a checkpoint, because the machine that continues the node is not the machine that made it.

Cross-DAG edges: a `run:<id>#<node>` dep resolves by reading the referenced run's ledger, and only a `node-settled` of `done` satisfies it. An unknown run, a node that has not settled, and one that settled `failed` or `skipped` all leave the consumer **blocked, never failed** — the upstream may still arrive. Resolution is re-read on **every reconcile pass**, so an upstream that arrives after its consumer was blocked starts that consumer on the pass that observed it rather than parking the run. **A driver keeps driving while such an upstream can still arrive:** while any node is `blocked` and every dependency still holding it back is a `run:R#N` reference whose run R has not ended — in the engine's own sense of a run ending, the `ending` `status` reports — the driver does not let go, though nothing else in the run can move; it re-reads the upstream at its upstream pace and dispatches the consumer on the pass that observes N `done`, so an attached `start` and `watch --until settled` keep waiting through such a dependency rather than returning. Once R has ended without N `done`, or no run R exists, that dependency holds no driver: with nothing else to drive, the driver lets go as it otherwise would — `unattended`, the run `ENDED unfinished` — and names each such dependency still holding a blocked node back, and why, where it lets go: its `driver-exited` carries `gave_up_on`, `[{"dependency": "run:R#N", "cause": "upstream-ended" | "no-such-run", "consumers": [node ids]}]`, `upstream-ended` for a run that ended without the node `done` and `no-such-run` for a reference naming no run, omitted when there is none; an attached launch's settlement line carries the same `gave_up_on` beside `run_id` and `settlement`, omitted likewise; and the driver says each on stderr. On first resolution the consumer records how far the upstream had got (`cross-dag-satisfied`, `{dependency, last_seq}`); if the upstream passes that point afterwards the consumer reports it once (`upstream-modified`, `{dependency, captured_last_seq, observed_last_seq}`) and is **reported, not re-run** — the work was correct when it was done, and repeating it is the planner's judgement. `last_seq` is the count of records in the upstream's merged store, because a run is written by several processes and no single stream's `seq` describes it. A dep on a live node's `run:<id>#<node>` also acknowledges that node's repository session at launch; the launch-interlock paragraph below states exactly when.

The planner-channel edit vocabulary adds `{"op":"set-node-sets","id":"<node-id>","sets":["PATH=VALUE",...]}` and `{"op":"set-run-node-sets","sets":["PATH=VALUE",...]}` at the existing reply-envelope version. Each replaces its entire ordered list, including `[]` to clear it. A node edit rejects an unknown or settled node; a run edit validates every node that can still dispatch. `add` and `retry` carry whole nodes including `sets`, and `requeue` may replace a parked node's list with `amend: {"sets": [...]}`. Accepted edits write named operations to the journal; replay and checkpoints recover the latest lists in command order. A refused command changes neither the accepted graph nor either effective list. An in-flight conversation and a dag-scope observer keep the graph they launched with; edits take effect on the next node dispatch, including after `adopt`.

```json
{
  "graph_overrides": {
    "node": {"id":"build","persona":"engineer","task":"## What\nbuild","sets":["members.worker.agent.model=large", "members.worker.agent.oneharness_config=./worker.toml"]},
    "commands": [
      {"op":"set-node-sets","id":"build","sets":["members.worker.agent.model=small"]},
      {"op":"set-run-node-sets","sets":[]}
    ],
    "launch_config": {"schema_version":10,"node_sets":["members.worker.agent.model=run"],"dag_sets":["members.observer.agent.model=watch"]}
  }
}
```

Execution is **continuous and deterministic**. There are no rounds: `onepipeline start` runs the engine's reconcile loop itself, and a node — and each step within a lifecycle node — dispatches the moment its dependencies settle `done`, with settlement triggering integration and publication immediately. The loop drains the planner's durable command queue, re-resolves cross-DAG edges, and re-derives the frontier on every pass. **No agent is required to use onepipeline**: deterministic code drives the whole lifecycle.

The only thing that pauses anything is a **decision point**, and it pauses only the subtree that depends on it. A blocking surface — a ready `kind: human` node's attestation, a completion request, any surface declared blocking — holds its dependents back while independent branches proceed, and clearing it (`attest`, `reply`) auto-resumes the paused subtree inside the running loop, with no external driver action. Non-blocking surfaces never pause anything. `decision-pending` is emitted when a blocking surface begins holding dependents back and `decision-cleared` when it releases them. **A full repository identity holds, and pauses nothing.** Before a queued lifecycle node comes forward the driver asks `onevcs::workspace_capacity` with the same `SessionRequest` the dispatch would open with — the identity's pool of warm worktree slots and its overflow bound are `onevcs`'s, sized by the host — and a node the identity admits no session for now is **held under `workspace`** rather than dispatched into a refusal: skipped, not broken past, so a node of another identity behind it still starts in the same pass, and within one pass the driver counts its own dispatches per identity so two nodes of one identity do not both leave on one reading. The hold is a `workspace` entry on the node-held record (the divergence log's entry 55), carrying the `identity` and the reading it was held on — `pool`, `slots`, `idle`, `maintaining`, `overflow` (`"unlimited"` or a number) and `overflow_in_use` — beside the executor's host-wide capacity and never folded into it. A non-blocking `workspace-wait` surface, source proposal and workstream the node, is raised on the cadence a release wait is surfaced at, saying the identity admits no more sessions now, the numbers, that `onevcs pool status <identity>` names the holders, and that nothing times it out; while any node is held this way the driver re-reads the identity on a paced timer as well as on every pass, and the hold clears the pass the identity admits it. The read is advisory and `open` is authoritative: a read that fails — an unregistered identity, an unreadable record — holds nothing, and the dispatch goes ahead as it always did.

Driver contract: `onepipeline start PROJECT [--label KEY=VALUE]... [--group SOURCE:PROJECT] [--attach|--detach] [--dag-graph off|REF] [--pr-author-graph REF] [--heartbeat-interval 1800] [--set PATH=VALUE]... [--node-set PATH=VALUE]... [--acknowledge-concurrent] [--launch-config FILE] [--filter-agentgraph SPEC] [--filter-vcs SPEC] [--filter-profile NAME=SPEC]... [--success-hook COMMAND] [--failure-hook COMMAND] [--hook-timeout SECONDS] [--dispatch-env-hook COMMAND] [--dispatch-env-hook-timeout SECONDS] [--maintenance-config FILE]` executes the plan the qualified onetaskgraph project id names, holding the run ownership lock (single writer) in the process that drives it — attached, this one; detached, the driver it retains. `--dag-graph` defaults to `off`; given a REF it launches that dag-scope agent graph (the shipped example, `graphs/dag-scope.yaml`, is an observer member beside a resettable-cron `check-in` member; a host copies it or brings its own, and the engine names no member of it) as an **observer and channel author** — never as the driver, and no member of it runs an engine verb. Its channel role is supplied by the host through the configured message bus. `--pr-author-graph` names the agent graph a lifecycle node's change request **body** is drafted by, and defaults to no graph at all, exactly as `--dag-graph` defaults to `off`: this crate ships the flag, not the document. Each repeatable `--set` is forwarded opaquely and in order to that dag-scope launch; each repeatable `--node-set` is forwarded opaquely and in order to every node-scope launch. The launch config adds ordered `node_sets` and `dag_sets` arrays at schema version 10, omitted when empty and refused by key in older versions. `ONEPIPELINE_NODE_SETS` and `ONEPIPELINE_DAG_SETS` carry JSON arrays of strings; no delimiter splitting applies, so values may contain commas, equals signs and newlines. For each list independently, one or more matching CLI flag occurrences replace the environment list, which replaces the config list. An explicit empty environment array clears the config list, and a malformed variable is refused at start naming it. Both resolved lists — and the pr-author graph — are retained in the immutable launch record and replayed by `adopt`; a later journalled run-wide node edit takes precedence for future node dispatches. Dag sets apply only to the dag-scope launch and are not live-editable. Attach returns when the run settles — the graph completed, a blocking surface waits with nothing else able to move, or exit 3 = nothing is driving the run. `awaiting-planner` means exactly that conjunction: an outstanding decision **and** nothing else able to move. A node held under `workspace` **is** something able to move — the driver is re-reading its identity and dispatches it the pass the identity admits it, on its first attempt or on the re-dispatch a preserved failure earned, pinned as it was — so a run whose only remaining nodes are held that way is neither settled nor `awaiting-planner`: it is waiting on the host, and attach waits with it. An attached launch is running the loop, so it waits out every decision it can still make progress beside — independent branches keep going and a decision cleared while they do resumes its subtree inside that loop — and returns only when the run cannot advance without something arriving over the channel. A detached launch, and an attached one that has returned, hands the same state to `adopt`. What keeps driving after a launcher returns is **this executable**, never an installed sibling: a detached dag-scope launch retains `onepipeline drive GRAPH --task ... --dir ...`, which composes this build's own `oneagentgraph` so one build decides what a graph document may contain, and the detached run driver is `onepipeline drive-run RUN`, which takes the ownership lock, launches the observer graph the run declares — inside the process tree a `stop` reaps — and runs the same loop an attached launch runs in-process. Both are `hide = true`, absent from `--help` and from the surface list, and both are reached directly by `scripts/smoke-published.sh`, which is required of every hidden verb because a published artifact that cannot reach them cannot launch a detached run at all. `onepipeline adopt RUN` attaches a fresh driver to an intact ledger, resuming mid-decision from the folded state. It refuses a run something is driving — `ACTIVE`, or `PARKED`, which is a live driver gone quiet and is driven — naming the live driver's pid; a run the liveness verdict calls undriven it may take over, ending a driver a recorded stop names that is still winding down politely, waiting for it to go, and only then taking the lock, which it says on stderr and still has no `--force` for. Ownership: runs belong to the launching session; `runs --mine`; `stop` refuses another session's run and `--force` names the owner.

**Run labels and grouping.** `start --label KEY=VALUE` is repeatable. `KEY` matches
`^[a-z][a-z0-9-]{0,31}$`; `VALUE` is one line of 1 to 64 Unicode characters.
A repeated key is refused naming it. Labels are opaque: the engine never interprets
keys or values. `--group SOURCE:PROJECT` is a qualified plan-store project id,
validated for syntax only, without looking it up.

`launch.json` (`LaunchRecord`, including its view types) adds `labels: object<string,
string>` (default `{}`, omitted when empty), `group: string|null` (default `null`,
omitted when absent), and `project_origin: string|null` (default `null`, omitted when
absent). At launch, `project_origin` records the launched project's
`onetaskgraph.origin` metadata, or null. Adoption preserves all three as launched.
The resolved group is `group`, else `project_origin`, else nonempty `project`, else
none (`(no project)`). No name is used to infer membership.

**A label value holds any run id.** *Recorded as an amendment for node `op-label-cap`, whose task directs it so a run launched for another can carry `parent=<that run's id>`, with the approved text above unedited; entry 170 of `docs/contract-divergences.md` records it.* A label value — at `start --label`, at `label --label`, and read from `launch.json` and `labels.json` — is one line of 1 to **255** Unicode characters, the longest run id the engine can mint: a run id is one directory name, and no filesystem this ships on holds a longer one. A longer value, or one holding a line break, is refused with `label value must be one line of 1 to 255 characters`. Every other rule on labels is unchanged; a record written under the 64-character bound reads as it did. `labels.json` is at `schema_version` **2**, written only where a value is longer than 64 characters: an overlay whose every value fits that bound is still written at `schema_version: 1`, so a reader of version 1 alone reads it, and a longer value is refused by such a reader by the record's version rather than by its value. This build reads 2 and 1; a version-1 overlay holding a value past 64 characters is refused with `labels schema_version 1 holds label values of 1 to 64 characters; a longer value is written at schema_version 2`, and any other version with `unsupported labels schema_version N: this build reads 2 and 1`. A run's `summary.json` follows the same rule: it is written at summary schema version 11 while every label value it holds fits 64 characters, and at **12** where one is longer, which a build reading 11 alone refuses by number and folds rather than failing on a value. Version 12 is version 11's shape; this build reads 12 and 11. `launch.json` follows it too: a record whose every label value fits 64 characters declares no `schema_version`, exactly as every earlier release wrote it, and one holding a longer value declares `"schema_version": 2`. This build reads both and refuses any other version with `unsupported launch schema_version N: this build reads 2 and 1`.

`onepipeline label RUN [--label KEY=VALUE]... [--unlabel KEY]...
[--group SOURCE:PROJECT | --no-group] [--force]` replaces the whole overlay,
`labels.json`, without changing `launch.json` or the journal or journalling anything.
It prints the resulting overlay as one JSON object. Label and group validation is
identical to `start`; `--unlabel` validates keys by the same rule. It refuses a still
driven run owned by another session unless forced. An ended run may be labelled by
any session. The overlay rejects unknown fields and has this shape:

```json
{"schema_version": 1, "labels": {"kind": "spikes"}, "unlabel": [],
 "group": "authoring:example", "set_at": "2026-10-21T00:00:00Z",
 "set_by": {"launcher": "codex", "session": "example"}}
```

`labels` is an object of string to string; `unlabel` is an array of keys;
`set_at` is RFC 3339; `set_by` carries string `launcher` and `session`.
`group` is optional string or null: absent preserves the resolved launch group,
`--no-group` writes explicit null, suppressing even an inferred group. Effective
labels start with launch labels, remove `unlabel` keys, then overlay `labels`.
Every view and reading serves effective labels and group. `RunSummary` adds
`labels: object<string,string>` and `group: string|null` at summary schema version
11 (one after 10); a pre-change summary is rebuilt from its original launch and
journal, with empty labels and its previous project grouping when no overlay exists.
`views::Listing` rows carry those same fields. `RunReading` adds those fields at
run-reading schema version 2. The SDK exposes
`verbs::label(&RunPaths, LabelRequest { labels: &BTreeMap<LabelKey, LabelValue>,
unlabel: &[LabelKey], group: LabelGroup, force: bool, launcher: &str, session: &str })
-> Result<LabelOverlay>`, rendered by `render_labelled(&LabelOverlay) -> String`.
`verbs::{LabelKey, LabelValue, RunGroup, LabelTimestamp}` are validated string types, each constructed
through `TryFrom<String, Error = String>` and read through `as_str() -> &str`.
`LabelGroup` is `Keep | Set(RunGroup) | Clear`, default `Keep`; on the overlay wire,
Keep is omitted, Set is a string, and Clear is null. `LabelOverlay` has the fields
of the overlay above, with typed `labels: BTreeMap<LabelKey, LabelValue>`,
`unlabel: Vec<LabelKey>`, `group: LabelGroup`, `schema_version: u32`, `set_at: LabelTimestamp`
and `set_by: LabelAuthor { launcher: String, session: String }`. These types serialize
and deserialize the same JSON; invalid keys, values and qualified groups are refused.
The CLI parses and validates raw flags before invoking the SDK.
The raw `summary.json` cache retains immutable launch labels and the resolved launch
group; `RunSummary::of` serves effective fields by applying `labels.json` on each read.
A current cache hit reads only the summary and, where present, the overlay, never
`launch.json` or the journal.


**Run-end hooks.** `onepipeline start` takes `--success-hook COMMAND`, `--failure-hook COMMAND` and `--hook-timeout SECONDS`, and the launch config takes `success_hook`, `failure_hook` and `hook_timeout` — keys of launch-config `schema_version: 6`, refused by name in a document declaring an earlier one — with the precedence every other launch-config field has: a flag beats the config. Naming no hook is the shipped default and does exactly what a launch did before these existed; a blank value, flag or key, is this launch saying it has none. `--hook-timeout` is a positive whole number of seconds, `600` when unnamed, and zero is refused wherever it is read, the way a zero `--writeback-item-budget` is. All three are retained in the launch record — the timeout beside the hook it bounds — omitted when absent, so a record written by an earlier build reads as naming no hooks, and replayed by `adopt`, which takes none of them. A run whose record names no hook fires none, whichever build adopts it, and an ending whose hook the record does not name fires nothing and journals nothing.

A hook is judged at the moment a driver **lets go of the run** — once it has released the ownership lock — on the graph as it then stands; a node a `retry` or `drop` superseded has left the graph and does not count. **The two hooks are disjoint, and together they cover every way a run ends**: complete, failed or skipped, unfinished with no decision outstanding, and stopped. **success** fires when every node in the graph is `done`, which covers every outcome that settles done, `no-changes`, `change-draft`, `change-review-draft` and `preserved` among them. **failure** fires with reason kind `nodes` when the graph holds a `failed` or `skipped` node; with reason kind `unfinished` when it holds no failed or skipped node, holds any node that is not `done` — parked, cancelled, blocked or still pending — and no decision is outstanding (no unanswered blocking surface, no ready human action); and with reason kind `stopped` when `onepipeline stop RUN` established a clean teardown, which the stop verb fires itself, after it journals `run-stopped`. A stop whose teardown was refused fires nothing. **A run that has not ended fires neither hook.** A driver that lets go with a decision outstanding — `awaiting-planner` — has paused the run, not ended it: it journals `run-hook-withheld` with `{"settlement": "awaiting-planner"}` and says on stderr that no hook fired because the run is paused on a decision, and a driver that later adopts the run fires whichever hook the run then reaches. A driver that dies fires nothing, a launcher that detaches fires nothing — its retained driver judges instead — and a run holding a `complete-but-draft` or `complete-but-held` node has not ended. That is the whole of what "every way a driver stops" means, and it is read no wider: hooks fire **at most once per ending**, so a hook fired on a paused run would leave success unreachable for every run that ever asks a blocking question or waits on a human node. `run-hook-fired` is journaled before the command starts, and it is the marker: once a run carries one, no later driver, `adopt` or `stop` fires either hook again for that ending, which is what makes the two disjoint by construction. **An accepted edit that makes the run live again, or that carries it from one ending to a different one, retires that marker**, and the most recent such edit is the run's idempotency **epoch**. An edit makes the run live again when the graph it leaves behind holds a node the run can still carry out — one `ready` or `running`, a ready human action, or a node complete-but-draft or complete-but-held — and the graph in front of it did not, and **that is judged by what the edit left behind, not by which operation it carried**: an `add` whose node is skipped behind the very failure that ended the run has reopened nothing, and a `reparent` or a `drop` that frees a blocked node from what was holding it carries no node at all and has. An edit carries the run to a different ending when the graph in front of it and the graph it leaves behind have both ended, under different hooks: a settle that carries a failed ending to a complete one — the failed node settled `done`, its work having landed some other way — never makes the graph live, and it is an epoch all the same, because the ending the failure hook fired for is not the ending the run now has. A settle that changes why the run failed and not that it did — a parked node settled `failed` beside the failure — ends the run under the same hook and is not. So a run whose failure hook fired and whose node was then retried fires **success** when the replacement completes, and fires **failure a second time** when the replacement fails in its turn, and a run whose failure hook fired and whose failed node was then settled `done` fires **success** for the complete ending that settle carried it to; that is what makes it true that a run recovered from a failure still fires the hook it then reaches, rather than silently skipping its success-only automation. **An accepted command that leaves the run unable to advance, at the ending it found, leaves the marker standing** — a `note`, a `finding` and an amendment among them, and equally an edit that moved the graph without freeing any work — because none of them is a run that has started again, and treating one as an epoch would fire a second hook for the ending that already fired. Liveness alone is not the rule either: a run made live by something nobody edited, a cross-DAG upstream arriving among them, is not an epoch. **Adopting a live graph starts a new epoch when the hook it carries was fired over a live graph**: when a driver adopts a run whose standing marker was fired while the graph still held a node the run could carry out, and the graph it adopts is live too — judged at adoption by the same verdict the run's ending is read from, which reads no ending, or a node that can still move — the adoption retires that marker before anything is dispatched, and its `driver-adopted` record carries `"hook_epoch": true`, omitted otherwise. The run's next ending then fires its own hook once. That is the run whose `retry` was committed before its failure hook fired, so the replacement stood live behind that firing and no edit after it changed the ending; without the adoption's epoch, the success it is carried to would fire nothing. Both conditions are needed: a marker fired over a graph that had ended stands through an adoption that finds it live again, because a cross-DAG upstream arriving made it so and nobody edited it, and adopting a run whose graph has already ended fires nothing and retires nothing, however often it is adopted. The marker is read as of that epoch inside the same gated section it is appended in, so two drivers judging one run under one epoch fire exactly one hook between them. Attached and detached drivers judge and fire identically.

A hook is spawned the way a `--node-validator` command is — the command itself, with no shell and no arguments — with the launch record's `dir` as its working directory, and `ONEPIPELINE_HOOK` (`success` or `failure`), `ONEPIPELINE_RUN_ID` and `ONEPIPELINE_RUN_ROOT` (the run's own directory, absolute) in its environment. `ONEPIPELINE_LAUNCHER` and `ONEPIPELINE_LAUNCHER_SESSION` are set to the owner the launch record names when the hook fires, and removed from its environment where the record names no owner, so anything a hook launches belongs to the run's owner whichever process fired it. Its stdin carries one JSON document, then EOF: `{"version": 1, "hook": "success"|"failure", "run_id": string, "run_root": string, "reason": null | {"kind": "nodes"|"unfinished"|"stopped", "nodes": [{"id": string, "status": string, "outcome": string|null}]}}`, where `reason` is `null` for success and, for failure, `nodes` lists every node not `done` when the hook was judged, in plan order. The hook is **awaited** for up to the hook timeout, and a hook still running then has its process tree ended. Its stdout and stderr are kept, together, in `hooks/success.log` or `hooks/failure.log` under the run's own directory, and an attached driver also relays that output to its own stderr. The hook starts only after the driver has let go of the ownership lock, so while it runs the run reads as not driven — as a run whose driver has gone does — and a hook may launch or read runs, including with a verb that refuses a driven run; its ending is recorded without re-claiming the run. `run-hook-fired` carries `{"hook", "command", "reason"}` and `run-hook-finished` carries `{"hook", "exit": int|null, "ending": "succeeded"|"failed"|"could-not-start"|"timed-out", "log": string}`. **A hook never changes settlement.** Whatever its ending, these are exactly what they would be without the hook: the exit status of `start`, `adopt` and `stop`; the `{"run_id", "settlement"}` line; the run's `result.json`; every node status; and the write-back.

Run-end hooks, as a launch names them and as a hook and a reader meet them:

```json
{
  "run_end_hooks": {
    "flags": {"success": "--success-hook", "failure": "--failure-hook", "timeout": "--hook-timeout"},
    "config_keys": {"success": "success_hook", "failure": "failure_hook", "timeout": "hook_timeout"},
    "config_schema_version": 6,
    "default_timeout_seconds": 600,
    "environment": ["ONEPIPELINE_HOOK", "ONEPIPELINE_RUN_ID", "ONEPIPELINE_RUN_ROOT", "ONEPIPELINE_LAUNCHER", "ONEPIPELINE_LAUNCHER_SESSION"],
    "log": "hooks/<hook>.log",
    "results_output_lines": 20,
    "reason_kinds": ["nodes", "unfinished", "stopped"],
    "endings": ["succeeded", "failed", "could-not-start", "timed-out"],
    "stdin": {
      "success": {"version": 1, "hook": "success", "run_id": "demo", "run_root": "/runs/demo", "reason": null},
      "failure": {"version": 1, "hook": "failure", "run_id": "demo", "run_root": "/runs/demo", "reason": {"kind": "nodes", "nodes": [{"id": "build", "status": "failed", "outcome": "task-failed"}, {"id": "ship", "status": "skipped", "outcome": null}]}}
    },
    "payloads": {
      "run-hook-fired": {"hook": "failure", "command": "./scripts/report-failure.sh", "reason": {"kind": "nodes", "nodes": [{"id": "build", "status": "failed", "outcome": "task-failed"}, {"id": "ship", "status": "skipped", "outcome": null}]}},
      "run-hook-finished": {"hook": "failure", "exit": 1, "ending": "failed", "log": "/runs/demo/hooks/failure.log"},
      "run-hook-withheld": {"settlement": "awaiting-planner"}
    }
  }
}
```

**Dispatch-env hook.** A live driver re-reads harness configuration (`oneharness.*.toml`) from the checkout at dispatch time but keeps only the environment captured when it started, so a routing change merged while a run is live that adds an `env_from` indirection makes the next dispatch fail provider startup: the driver never inherited the new variable, and oneharness correctly refuses an absent `env_from` source. The **dispatch-env hook** is the generic seam a host refreshes that environment through, and the host's composition — which of its own helpers produce the variables — stays with the host: this crate never sources or names any host variable. `onepipeline start` takes `--dispatch-env-hook COMMAND` and `--dispatch-env-hook-timeout SECONDS`, and the launch config takes `dispatch_env_hook` and `dispatch_env_hook_timeout` — keys of launch-config `schema_version: 8`, refused by name in a document declaring an earlier one — with the precedence every other launch-config field has: a flag beats the config, and a blank value, flag or key, is this launch saying it has none. The timeout is a positive whole number of seconds, `60` when unnamed, and zero is refused wherever it is read. Both are retained in the launch record — the timeout beside the hook it bounds — omitted when absent, so a record written by an earlier build reads as naming no hook, and replayed by `adopt`, which takes neither flag. It runs **immediately before every node-scope dispatch attempt** — a first dispatch, a re-asked dispatch, a retry, a requeue, and a lifecycle node's worker launch alike, and the drafting dispatch a `--pr-author-graph` makes for a lifecycle node too, since it goes through the same seam and launches a harness that reads `env_from` the same way — and **never** for the dag-scope observer launch. It is spawned the way a run-end hook is: the command itself, no shell, no arguments, with the launch record's `dir` as its working directory, the driver's environment plus `ONEPIPELINE_HOOK=dispatch-env`, `ONEPIPELINE_RUN_ID`, `ONEPIPELINE_RUN_ROOT` (absolute) and `ONEPIPELINE_NODE_ID`, and nothing on its stdin. It is awaited for up to the timeout, and one still running then has its process tree ended. It prints exactly one JSON document on stdout, `{"version": 1, "env": {"NAME": "value", ...}}`, where every value is a string and every name a valid environment variable name; a document with any other top-level member, a non-string value, an invalid name, or anything that is not that one document is **malformed**. Its stderr is kept in the run's `hooks/dispatch-env.log`. The `env` members are overlaid on the driver's environment **for that one child launch only** — the driver's own environment is unchanged, and this crate's own per-dispatch variables are set beside them and are not a hook's to move. After overlaying, and before launching, the engine reads every oneharness config that launch will read — each member's `oneharness_config` after `--node-set` overrides, a two-party member's agent side and each harness judge side among them, as the file is on disk at that moment — and checks that every `env_from` source variable those configs name is present in the refreshed child environment. A hook that exits non-zero, cannot start, times out or prints a malformed document, or a missing `env_from` source, **refuses the launch**: nothing is dispatched — no session is opened for it — and the node settles under the existing outcome word `infrastructure-failure`, with its existing retry semantics; there is no new outcome word and no new event kind. A refused drafting dispatch takes that dispatch's existing ending instead, exactly as one the executor refuses today does: the change request is published with no drafted body, `body-not-drafted` says why, and the node's own settlement is untouched. The refusal's detail names **either** the hook's ending — the exit code, `timeout`, `could-not-start`, or `malformed` with what was malformed — **or** the config file, the harness variant and the missing key by name. A hook's `env` **values** are never written anywhere the run keeps — journal, events, logs, `result.json`, launch record, views or surfaces; anything recorded about a hook's output names variables only. A launch naming no hook behaves exactly as it did before the hook existed: no spawn, no added environment, no new validation.

The dispatch-env hook, as a launch names it and as the hook and the engine meet:

```json
{
  "dispatch_env_hook": {
    "flags": {"command": "--dispatch-env-hook", "timeout": "--dispatch-env-hook-timeout"},
    "config_keys": {"command": "dispatch_env_hook", "timeout": "dispatch_env_hook_timeout"},
    "config_schema_version": 8,
    "default_timeout_seconds": 60,
    "hook": "dispatch-env",
    "environment": ["ONEPIPELINE_HOOK", "ONEPIPELINE_RUN_ID", "ONEPIPELINE_RUN_ROOT", "ONEPIPELINE_NODE_ID"],
    "log": "hooks/dispatch-env.log",
    "stdout": {"version": 1, "env": {"CLAUDE_HOME_PRIMARY": "/home/op/.claude-primary"}},
    "endings": ["exit", "timeout", "could-not-start", "malformed"],
    "refusal_outcome": "infrastructure-failure"
  }
}
```

**Pool maintenance.** `onevcs` keeps warm worktree slots per identity and carries `pool_maintain`, which runs the host's own `maintain` command in each idle slot and stamps the attempt on the slot as `last_maintained`; that library holds **no schedule**, and this crate holds **no state**. `onepipeline start` takes `--maintenance-config FILE` and the launch config takes `maintenance_config` — a key of launch-config `schema_version: 9`, refused by name in a document declaring an earlier one — with the precedence every other launch-config field has: the flag beats the config, and a blank value, flag or key, is this launch saying it has none. The file is the **schedule**, a pure function of which is when each identity's slots are due: `version: 1`, a `default` carrying `every`, and `rules`, first match wins, each carrying `match` and `every`. `every` is the **only** key a rule or the default carries — no `at`, no cron shape — and is a `onevcs::Span` (digits then `s`, `m`, `h` or `d`, nothing else); `match` is `onevcs::rules::RuleMatch`, resolved through `onevcs::first_matching`, so the span grammar and the match vocabulary have one implementation each and this crate restates neither. It is external input, refused before a run is minted naming the key: an unknown key, a `version` other than 1, a rule naming no match field, a malformed span. The parsed document — `onepipeline::maintenance::MaintenanceConfig`, its `default` a `MaintenanceDefault` and each rule a `MaintenanceRule` — is retained in the launch record as `maintenance_config`, as `bus_config` is, omitted when absent so an older record still reads, and replayed by `adopt`, which takes no flag. A pass of the reconcile loop is **idle** when it dispatched nothing, nothing became ready, the run is below its own concurrency ceiling, and the local executor reports `slots_free > 0`. On an idle pass, when the launch named a schedule, no maintenance thread of this driver is running, and the driver's in-memory pacing interval — `ONEPIPELINE_MAINTENANCE_PACE_SECONDS`, six hundred seconds when unset, never persisted — has elapsed since it last started one, the driver starts **one** thread that, for every identity the host has registered in sorted order, resolves `every` (rule, else default) and calls `onevcs::pool_maintain(Scope::Repo(identity), Some(every))`. That is the whole of "due": a slot is due when `last_maintained < now − every`, and the sibling decides it — so late is fine, nothing runs twice, two drivers on one host are safe by the same fact, and between runs nothing runs and nothing needs to. A second idle tick while the thread runs does nothing. The thread is bounded by construction — every command runs under the identity's own `timeout` — and **a driver closing out stops it at the next identity boundary**: from the stop on it begins no identity, in the maintenance pass or the retirement pass beside it, and begins no retirement pass at all once its maintenance was cut short, while the identity in progress runs to completion — its `pool_maintain`, or its whole `retire_finished` with every deletion and record in it — and is never abandoned partway. Nothing outlives the driver to finish the pass: other drivers' idle passes and the host's own sweep pick up whatever it left due. It hands its reports back over the loop's own channel, and the loop journals **one** record, `pool-maintenance`, carrying `started_at` and, per identity it records, the `every` it was maintained on and the sibling's own `outcome` — per slot, what ran and how it ended, or the `error` that stood in for an outcome — only when some slot ran, is `unavailable` or is `broken`, or some identity was `claimed` or failed; nothing is written when every identity answered `no-maintain-command` or `no-slots`, or every slot it reported was `not-due` or `in-use`. A pass cut short carries the optional key `cut_short`, `{"reason": "driver-closing", "unreached": [...]}`, on its `pool-maintenance` record and on the record of the sweep's retirement pass (divergence entry 92) alike: `reason` is the closed word `driver-closing`, and `unreached` is the non-empty list of identity keys that pass never began, spelled as the record's `identity` fields are and in the sorted order the sweep visits. The identity in progress when the stop arrived is an ordinary entry and never one of `unreached`; a pass cut short writes its record even where it would otherwise write nothing; a retirement pass never begun is written with empty `retired` and `failed` and every enumerated identity unreached; and a pass that visited every identity, or whose identities could not be enumerated, carries no `cut_short` and is written or withheld exactly as before. `status` names a maintenance in progress while the thread is live; `results` names the last record, and where it was cut short says so and names the identities it did not reach. A launch naming no schedule runs no maintenance, spawns no thread, and behaves exactly as before.

A launch naming the schedule, and the schedule itself:

```yaml
schema_version: 9                     # maintenance_config is a schema 9 key
maintenance_config: ./maintenance.yml # the schedule, by path; --maintenance-config overrides it
```

```yaml
version: 1
default:
  every: 7d                      # a onevcs `Span`: digits then s|m|h|d, nothing else
rules:                           # first match wins; `match` is the onevcs `RuleMatch`
  - match: {host: github.com, owner: nickderobertis, name: onevcs}
    every: 3d
```

**Branch names.** *Recorded as an amendment on the user's ruling, relayed by the manager of run `human-readable-branches` — Contracts 3 and 4 of that project — with the approved text above unedited.* The branch a lifecycle node's session **cuts** is named from one minijinja template. `onepipeline start` takes `--branch-template TEMPLATE`, which beats `ONEPIPELINE_BRANCH_TEMPLATE` in the environment, which beats the launch config's `branch_template`, which beats the shipped default; `branch_template` is a key of launch-config `schema_version: 11`, refused by name in a document declaring an earlier one. A blank value, flag, variable or key, is this launch saying it has none: its sessions propose no name, and `onevcs` derives each branch as it always has. The resolved template is retained in the launch record as `branch_template`, omitted where the launch named none — which is what a record written before the field reads as — and replayed by `adopt`, which takes no flag, so a run's branch naming cannot change because a different shell adopted it. The template is rendered over exactly these: `task` — the node's own task record in onetaskgraph: `key` (absent where the source has none), `id` (its native id), `title`, and `delivers` (the tickets it delivers); `plan` — `name` (`onepipeline.name`, else the project's own title) and `id` (the qualified project id); `node` — `id`; and `run` — the run id. A loaded node carries its task's record as `task_record` — `id`, `key` where the source has one, and `title` — filled from the task itself and never from metadata, so a task stating `onepipeline.task_record` is refused as not a node field; a `retry` replacement that states none inherits the one its superseded node carried. The shipped default is the one literal the block below names: `<task key>/<node id>`, falling back to `<plan name>/<node id>` where the node's task has no key. **The template applies only when a branch is cut.** The rendered name is handed to `onevcs` as `SessionRequest.branch_name` — a name to cut — and set only where the request sets no `branch`, so a pinned resume, a `retry` naming a branch, the engine's own re-dispatch after a merge-path refusal and a stacked dependent render nothing and keep the branch they had. This crate renders and does nothing else to the name — no sanitization, no prefix, no suffix, no existence check: `onevcs` sanitizes the proposal, puts the host's branch prefix in front of it and takes the first free of `<name>`, `<name>-2`, `<name>-3`, …, so a collision takes the suffix and never continues somebody else's branch. A template is external input, refused at its trust boundary: one that does not parse is refused at the launch naming the flag, the variable, or the key and the file that carried it, and no run is minted; one that fails to render at a node, or renders empty, settles that node `failed` under the existing outcome word `infrastructure-failure` — the executor refusing before any work began — its detail the template's own error naming the node and the template, with no session opened and no branch cut. It never falls back to a name nobody asked for, and no outcome word or event kind is added for it. **A public repository's branch carries no private source's task identity.** *Recorded as an amendment proposed in divergence entry 184, with the approved text above unedited.* A branch name is published with the change, before any review. So where the boundary's oracle reads a node's repository as `public`, and the node's task is in a source the run's plan store declares `visibility: private` — the source its task record names, else the source of the launch's home project — the template is rendered **without** `task.key`, `task.id`, `task.title` and `task.delivers`; `task.delivers` is left out too wherever a task it names is in a source declared private. On such a branch a template may use `plan.name` (the run's public id where the plan's own name may not be named there), `plan.id`, `node.id` and `run`, and nothing of the task. The shipped default therefore renders `<plan name>/<node id>` there, as it does for a task with no key. A template that prints a withheld variable is refused at that node exactly as a template failing to render is — settled `failed` under `infrastructure-failure`, no session opened, no branch cut — its detail naming the variable (`` `task.key` ``, …) and never the value it holds. A private repository's branch, and a task whose source is not declared private, are rendered over every variable as before. The template syntax is unchanged.

The branch-name template, as a launch names it and as a node's branch is rendered from it:

```json
{
  "branch_template": {
    "flag": "--branch-template",
    "environment": "ONEPIPELINE_BRANCH_TEMPLATE",
    "config_key": "branch_template",
    "config_schema_version": 11,
    "launch_record_key": "branch_template",
    "default": "{% if task.key %}{{ task.key }}{% else %}{{ plan.name }}{% endif %}/{{ node.id }}",
    "variables": {
      "task": {"key": "ENG-123", "id": "demo-board/000-build", "title": "feat: build it", "delivers": ["tickets:board/ENG-123"]},
      "plan": {"name": "demo", "id": "plans:demo-board"},
      "node": {"id": "build"},
      "run": "demo"
    },
    "rendered": "ENG-123/build",
    "rendered_without_key": "demo/build",
    "task_record": {"id": "demo-board/000-build", "key": "ENG-123", "title": "feat: build it"},
    "session_request_field": "branch_name",
    "refusal_outcome": "infrastructure-failure"
  }
}
```

```yaml
schema_version: 11                              # branch_template is a schema 11 key
branch_template: "{{ task.key }}/{{ node.id }}" # --branch-template and ONEPIPELINE_BRANCH_TEMPLATE override it
```

**Every agent a run launches is visible through oneharness's own run history, automatically, whatever the agent structure of the target repository.** On **every** dispatch the engine starts — a node-scope dispatch, each step of a lifecycle node, the dag-scope observer graph and the `pr-author` drafting graph — the engine overlays three variables on the environment the launch inherits: `ONEHARNESS_HISTORY=1`; `ONEHARNESS_HISTORY_POINTER_FILE`, naming the run's **pointer file**, `<run root>/oneharness-sessions.jsonl`, absolute — written into the launch record as `oneharness_sessions` at launch (a record that predates the field reads as none), reachable as `RunPaths::oneharness_sessions()`, and carried on `RunSummary.oneharness_sessions` from summary schema 7; and `ONEHARNESS_HISTORY_LABELS`, composed **key-wise**: the pairs already in the value the launch would otherwise carry — the driver's environment, then the dispatch-env hook's document, which runs before the engine's own pairs are composed and so is inherited input — with every key under the `onepipeline.` prefix removed, then the engine's own keys put in: `onepipeline.run_id`; `onepipeline.project` (the qualified project id off the launch record, absent when it names none); `onepipeline.scope` (`node` for a node-scope dispatch, a lifecycle step included, `observer` for the dag-scope graph, `pr-author` for the drafting graph); `onepipeline.node` (absent on the observer); `onepipeline.step` (lifecycle steps only); and `onepipeline.attempt` (the attempt number that dispatch's `node-dispatched` records, decimal — carried to the executor as `DispatchRequest.attempt` — absent on the observer). The value is rendered in oneharness's wire format, comma-separated `key=value` in key order, every value held to oneharness's label grammar — a 1–64-character key starting alphanumeric, a non-empty value of at most 256 code points with no control character, and no comma, because the wire format has no escape — through that library's own `HistoryLabels::new`; a value the grammar refuses **refuses the launch** naming the key, the way a missing `env_from` source does. Three things a repository owner can rely on. **A repository's own labels survive**: only the keys under the `onepipeline.` prefix are the engine's, so an `owner=ci` the launch inherits stands beside them, and a stale `onepipeline.node` a nested launch inherited is replaced. **A repository's history store is its own**: the engine sets no `ONEHARNESS_HISTORY_DIR` — an inherited one passes through untouched, and a `history_dir` in the repository's own configuration or environment is honoured — so every transcript stays in the store the operator already reads with `oneharness history`, and the pointer line says which. **A repository that wants no history for a turn opts out** on the oneharness CLI (`--no-history` outranks the environment) or in a layer of its own that oneharness ranks above the environment, in which case no pointer line is written for that turn and that is not an error. Nothing in the target repository has to be configured for any of this. The pointer line's shape and its reader are oneharness's (`oneharness-core`'s `HistoryPointer` and `io::history::read_pointers`, from 0.17.0), and this crate consumes them: `verbs::agents(&RunPaths, AgentScope::Run | AgentScope::Node(NODE)) -> Agents` and `verbs::project_agents(root, PROJECT) -> Agents` — the union over the runs whose summary names that project — read **only the run's pointer file** through that reader, never a store listing, never the locking indexed reader, never a spawned `oneharness`, and never a session file, keeping the lines whose `onepipeline.node` is the node or every line, **grouped by `history_session`**. `Agents` carries one entry per session — `history_session`, `name`, `history_dir`, `history_project`, `history_file`, the project directory it ran in, `started` (the earliest among its lines), its `labels`, and its `runs` in file order, each `{history_id, harness, variant, harness_id, started}` — and `skipped`, the torn or foreign lines the reader counted; a run with no pointer file is an empty list, not an error; and each entry carries exactly the three fields the existing `oneharness_session` reference resolves through — `history_dir`, `history_project`, `history_session` — so a reader opens it to its transcript the way it opens that reference kind, through the store the line names. The CLI is `onepipeline agents RUN [NODE]` and `onepipeline agents --project PROJECT`, rendered by `render_agents`, and `oneharness history pointers <run root>/oneharness-sessions.jsonl` reads the same file with that library's own verb. The constants below live in `onepipeline::agents`, and `tests/contract.rs` reconciles them against this block:

The block's `summary_schema_version` records this history surface's introduction
version; the run labels section states the current summary schema version.

```json
{
  "oneharness_history": {
    "environment": {
      "history": "ONEHARNESS_HISTORY",
      "pointer_file": "ONEHARNESS_HISTORY_POINTER_FILE",
      "labels": "ONEHARNESS_HISTORY_LABELS"
    },
    "never_set": "ONEHARNESS_HISTORY_DIR",
    "pointer_file": "oneharness-sessions.jsonl",
    "label_prefix": "onepipeline.",
    "labels": {
      "run_id": "onepipeline.run_id",
      "project": "onepipeline.project",
      "scope": "onepipeline.scope",
      "node": "onepipeline.node",
      "step": "onepipeline.step",
      "attempt": "onepipeline.attempt"
    },
    "scopes": {"node": "node", "observer": "observer", "pr-author": "pr-author"},
    "inherited": "owner=ci,onepipeline.node=other",
    "stamp": {"run_id": "demo-1", "project": "plans:demo", "scope": "node", "node": "service", "step": "implement", "attempt": 1},
    "composed": "onepipeline.attempt=1,onepipeline.node=service,onepipeline.project=plans:demo,onepipeline.run_id=demo-1,onepipeline.scope=node,onepipeline.step=implement,owner=ci",
    "summary_schema_version": 10,
    "opt_out": "--no-history"
  }
}
```

**A plan is checkable without launching it, and the check is the engine's own.** `onepipeline plan check <SOURCE:PROJECT> [--check <PATH>]... [--json]` runs, in this order: first the engine's own plan loader — every refusal `onepipeline start` would make before dispatching anything, and no other rule — and then each registered consumer check, in the order its `--check` flags were given. A consumer registers a check with a repeatable `--check <PATH>` flag naming an executable, resolved against the working directory `plan check` was run from; naming none runs the loader alone. Each is spawned with the loaded plan as a single JSON document on its **stdin**, and with `ONEPIPELINE_PLAN_CHECK_SCHEMA=1` in its environment; its working directory is the one `plan check` was run from. The document is `{"schema_version": <int>, "project": <string>, "name": <string|null>, "goal": <object|null>, "concurrency": <int>, "tasks": [<node>, ...]}`, where `project` is the qualified id, `<source>:<native id>`, of the project `plan check` or `start` loaded — an additive key, so `ONEPIPELINE_PLAN_CHECK_SCHEMA` stays `1` — and where each node is the engine's own loaded node with every default already resolved — so a check sees exactly what the engine loaded and not the store's raw text. Each node additionally carries **`metadata`: the store's own metadata map for that task, verbatim**, including the keys outside the reserved `onepipeline.<field>` namespace, because a consumer's checks read keys the engine does not. On **stdout** a check answers with one JSON object, `{"refusals": [{"node": <string|null>, "field": <string|null>, "reason": <string>}, ...]}`; an empty list is an accept, `node` and `field` are always present and may be null, and `reason` is always a non-empty string. A check that ran answers with exit status **0**, whatever its `refusals` list holds; any **non-zero** exit status, an unparseable answer, or a missing or non-executable path means the check **could not be run**, which is reported separately from a refusal — naming the path, the exit status and the check's own stderr — and is never read as an accept. A check is handed the *loaded* plan, so when the loader itself refuses there is no loaded plan to hand it: the registered checks do **not** run, and each is reported as not run for that reason rather than as accepting. Engine refusals come first and carry `"source": "engine"`; each check's refusals follow in flag order and carry `"source": "<the path as given>"`, and the human output prints them in that order, one per line, each naming its source, its node and field where it has them, and its reason. `--json` prints exactly one object — **always**, a project this build could not read included, because a consumer parses this verb's stdout without first asking which failure it met, and the diagnosis for that one goes to stderr where every other refusal this binary makes goes: `{"project": <string>, "accepted": <bool>, "refusals": [{"source","node","field","reason"}, ...], "unrunnable": [{"check": <string>, "exit_code": <int|null>, "stderr": <string>}, ...]}`. The exit codes are chosen to match the consuming wrapper's own convention so it forwards rather than translates: **0** — the loader and every check accepted; **1** — at least one refusal, from either source; **2** — the project could not be read at all, or a registered check could not be run. `plan check` is a new verb: `onepipeline start` is unchanged, and a consumer built against an engine that does not have it keeps working. `plan check` takes `--template-root DIR` and `--require-rendered <true|false>`, each read by its flag and then its environment variable as `start` reads them (C4 and C7 above); it reads no launch config, so their launch-config keys are `start`'s alone. A node C7 refuses is an engine refusal like any other.

**Release adoptions onevcs says can never complete are refused at load.** *Recorded as an amendment on the ruling of the planner who owns this contract, for node `op-link-libraries`, with the approved text above unedited; entry 158 records it.* Last of the loader's own refusals, and so made by `plan check` and by `start` before any run exists, the engine asks the `onevcs` it links — `onevcs::adoption_check` — about every lifecycle node and each of its dependencies that lands in another repository: the node's repository as consumer, the dependency's as producer, the node's `adoption`, its `consumes` entry for that dependency and its `merge_policy`. Each `never-completes` verdict refuses the plan, one refusal per rule onevcs names, each carrying `"source": "onevcs"`, the node, the field the rule is about (`adoption` or `consumes`) and a reason of `dependency '<id>': <rule id>: <onevcs's reason verbatim>`; the human output prints `onevcs: node '<id>': `<field>`: <that reason>`, `plan check` exits 1 and `start` exits 2 and creates no run directory. Which adoptions can complete is onevcs's alone to say: the engine states none of the rules, keeps none of their reasons, and adds no flag or launch-config key. An `unanswered` verdict — a repository this host has not registered, a declaration that does not read — refuses nothing and is a notice on stderr naming onevcs's reason. A dependency that is not one of the plan's nodes, lands in no repository or in the node's own, or reaches it over an export edge is not asked about, and a verdict onevcs answers with `releasing: false` — a producer that declares no release targets, which the release watch never waits on — is set aside. A live `add` or `retry` of a node, a `reparent` of one, and a `requeue` whose amendment states its `repo`, `adoption`, `consumes` or `merge_policy` ask the same of that node alone, and a `never-completes` refuses the whole reply as any refused reply is (exit 2), nothing of it applied. `adopt` asks the same of every node it has not finished with but **refuses nothing**: each `never-completes` is raised on the planner channel as one non-blocking surface of kind `adoption-never-completes` naming the node, the dependency and onevcs's rule and reason, and the run is driven as before.

**Registered checks at launch.** *Recorded as an amendment on the ruling of the planner who owns this contract, for node `op-generic-primitives`, with the approved text above unedited; entry 152 records it.* The launch config gains `checks: [[argv...], ...]`, a key of launch-config `schema_version: 14`, refused by name in a document declaring an earlier one, and an empty argv or a blank program in it is refused by that key's name. `start` gains a repeatable `--check <PATH>` — one executable, resolved against the working directory exactly as `plan check --check` resolves one — appended after the config's. Each runs after the engine's own loader and before any run exists, **exactly as `plan check --check` runs a registered check**: the same document on stdin, the same `ONEPIPELINE_PLAN_CHECK_SCHEMA=1`, in order, with the same reading of its exit status and answer; a config argv runs from the launch directory as written and its refusals carry its words joined by one space as their `source`. Any refusal, or any check that could not be run, refuses the launch (exit 2) with the report `plan check` prints — each refusal naming its source, node, field and reason, then each check that could not be run — and creates no run directory. `adopt` runs none of them.

**A plan-edit hook on live edits.** *Recorded as an amendment on the same ruling; entry 152 records it.* The launch config gains `plan_edit_hook: {"command": [argv...], "timeout_seconds": <N, default 600>}`, also a key of `schema_version: 14`, refused by name below it, refused with an empty or blank-program `command`, and `timeout_seconds` refused zero; `start` gains `--plan-edit-hook <PATH>`, naming one executable — resolved against the launch directory — at the default 600-second timeout, which replaces the config's hook entirely. The resolved hook is retained in the launch record as `plan_edit_hook`, omitted where none was named, and replayed by `adopt`. For each node a reply's `add`, `retry`, `requeue` (where its amendment states `task`, `steps` or `kind`) or `amend` introduces or changes — once per node, in the order the commands name them — the hook runs where the edit is applied: in the live driver's validation of the envelope, after every command has passed the engine's own checks, the node validator included, and before any command of it is applied or journalled as an edit; or, when nothing drives the run, in the replying process's own apply phase. It is shown that node's task exactly as its next dispatch is given it, composed by the one function dispatch composes it with, from the run as the envelope leaves it: the node's rendered task (an amendment under its acceptance criteria above its operational notes, a carried planner note after them), the out-of-repository reference block, the Stack section where it is drafted on stack parents, the manager's notes an attempt of it waiting to resume carries, and a mixed plan's boundary section — for a node of `steps`, the step its next dispatch is. What a session reports on its own first turn is not part of it. The command runs once, from the launch directory, with one document on stdin: `{"schema_version": 1, "run": "<id>", "plan": "<source:project>", "op": "add"|"retry"|"requeue"|"amend", "node": {"id", "kind", "persona", "agent_graph", "repo", "deps"}, "task": {"title": "<text>", "body": "<the composed task>"}}`. Exit 0 passes the node; exit 1 refuses, its stderr the reason; any other exit, a signal, a command that will not start, or outliving `timeout_seconds` — its process tree then stopped — is *could not be judged*. Either refusal refuses the whole reply before anything of it is applied or appended to the run's journal, is journalled `edit-rejected` naming the hook and the node against the command that named it, and is answered to the sender as a refused reply is (exit 2). A hook slower than the reply's own wait leaves the reply answering `queued`, as any envelope the driver has not answered within it does, and its refusal then arrives as that journalled `edit-rejected`. An envelope a host bus writes to the queue directly is judged by the hook as one sent through `reply` is. A `note`, and every op that changes no node's task, never reaches the hook; with no hook named nothing is run. In the library the launch config's two keys are `LaunchConfig::checks`, a list of `onepipeline::filter::Argv` — a program and its arguments, built by `Argv::new(words)`, which refuses words that are empty or whose program is blank, as reading the document does, and read through `program` and `arguments` — and `LaunchConfig::plan_edit_hook`, an `Option<onepipeline::filter::PlanEditHook>`, built by `PlanEditHook::new(command, timeout_seconds)` on the same refusal and read through `command`, `program`, `arguments` and `timeout_seconds`, with `DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS` the 600 seconds a hook naming none is awaited.

The three primitives, as a plan, a launch config and the hook's document state them:

```json
{
  "generic_primitives": {
    "command_node": {"id": "publish-notes", "kind": "command", "command": ["./scripts/publish-notes.sh", "--quiet"], "timeout_seconds": 300, "deps": ["write-notes"]},
    "metadata_keys": ["onepipeline.kind", "onepipeline.command", "onepipeline.timeout_seconds"],
    "environment": ["ONEPIPELINE_RUN_ID", "ONEPIPELINE_NODE_ID", "ONEPIPELINE_RUN_ROOT", "ONEPIPELINE_PLAN", "ONEPIPELINE_FLOW", "ONEPIPELINE_LAUNCHER_SESSION"],
    "log": "<run>/commands/<node>.log",
    "outcomes": {"failed": "command-failed", "timed_out": "command-timed-out"},
    "journal_kinds": ["command-started", "command-exited"],
    "endings": ["exited", "timed-out", "cancelled", "not-started"],
    "results_schema_version": 4,
    "events_bundle_version": "2.3.0", "step_outputs_env": "ONEPIPELINE_STEP_OUTPUTS", "step_outputs_max_bytes": 65536, "placeholder": "${steps.<node>.<output>}", "unraised_surface_kind": "human-item-unraised",
    "launch_config": {
      "schema_version": 14,
      "checks": [["./scripts/check-plan.sh"], ["python3", "./scripts/check-budget.py"]],
      "plan_edit_hook": {"command": ["./scripts/judge-edit.sh"], "timeout_seconds": 120}
    },
    "start_flags": ["--check", "--plan-edit-hook"],
    "launch_record_key": "plan_edit_hook",
    "plan_edit_hook_default_timeout_seconds": 600,
    "plan_edit_hook_document": {"schema_version": 1, "run": "notes-run", "plan": "plans:notes", "op": "amend", "node": {"id": "write-notes", "kind": "agent", "persona": "engineer", "agent_graph": null, "repo": null, "deps": []}, "task": {"title": "docs: write the notes", "body": "## What\nWrite the notes.\n\n## Acceptance criteria\n- The notes are written."}, "record": {"kind": "task", "id": "plans:notes/write-notes"}, "context": {"project": {"id": "plans:notes", "title": "Release notes", "body": "Notes for the next release.", "metadata": {"onepipeline.goal": {"text": "Ship the notes"}}}, "tasks": [{"id": "plans:notes/write-notes", "node": "write-notes", "repo": null, "title": "docs: write the notes", "body": "## What\nWrite the notes.\n\n## Acceptance criteria\n- The notes are written.", "status": "open", "depends_on": [], "metadata": {"onepipeline.id": "write-notes"}, "amendment": null}], "edges": []}}, "plan_edit_hook_retry_document": {"schema_version": 1, "run": "notes-run", "plan": "plans:notes", "op": "retry", "node": {"id": "write-notes-2", "kind": "agent", "persona": "engineer", "agent_graph": null, "repo": null, "deps": []}, "task": {"title": "docs: write the notes", "body": "## What\nWrite the notes.\n\n## Acceptance criteria\n- The notes are written."}, "record": null, "replaces": "write-notes", "context": {"project": {"id": "plans:notes", "title": "Release notes", "body": "Notes for the next release.", "metadata": {"onepipeline.goal": {"text": "Ship the notes"}}}, "tasks": [{"id": "plans:notes/publish-notes", "node": "publish-notes", "repo": null, "title": "chore: publish the notes", "body": "## What\nPublish the notes.\n\n## Acceptance criteria\n- The notes are published.", "status": "open", "depends_on": [], "metadata": {"onepipeline.id": "publish-notes"}, "amendment": null}], "edges": []}},
    "plan_edit_hook_retry_fields": ["replaces"], "plan_edit_hook_exits": {"pass": 0, "refuse": 1},
    "plan_edit_hook_ops": ["add", "retry", "requeue", "amend"], "plan_edit_hook_review_ops": ["review"], "plan_edit_hook_review_document": {"schema_version": 1, "run": null, "plan": "plans:notes", "op": "review", "node": {"id": "publish-notes", "kind": "agent", "persona": "engineer", "agent_graph": null, "repo": null, "deps": ["write-notes"]}, "task": {"title": "chore: publish the notes", "body": "## What\nPublish the notes.\n\n## Acceptance criteria\n- The notes are published."}, "record": {"kind": "task", "id": "plans:notes/publish-notes"}, "context": {"project": {"id": "plans:notes", "title": "Release notes", "body": "Notes for the next release.", "metadata": {"onepipeline.goal": {"text": "Ship the notes"}}}, "tasks": [{"id": "plans:notes/write-notes", "node": "write-notes", "repo": null, "title": "docs: write the notes", "body": "## What\nWrite the notes.\n\n## Acceptance criteria\n- The notes are written.", "status": "done", "depends_on": [], "metadata": {"onepipeline.id": "write-notes"}, "amendment": null}, {"id": "plans:notes/publish-notes", "node": "publish-notes", "repo": null, "title": "chore: publish the notes", "body": "## What\nPublish the notes.\n\n## Acceptance criteria\n- The notes are published.", "status": "open", "depends_on": ["plans:notes/write-notes"], "metadata": {"onepipeline.id": "publish-notes"}, "amendment": "Publish to the wiki, not the README."}], "edges": [{"from": "plans:notes/write-notes", "to": "plans:notes/publish-notes"}]}}, "plan_review_flags": ["--kind", "--bar", "--by", "--launch-config", "--plan-edit-hook", "--json", "--without-outputs"], "plan_edit_hook_record_kinds": ["task", "project", "document"], "plan_review_exits": {"all_valid": 0, "record_refused": 1, "not_answered": 2},
    "requeue_keys": ["task", "steps", "kind"]
  }
}
```

Before launch, every targeted repository is checked through `onevcs session holders REPO --json`. A plan node is on the identity its `repo` resolves to there; a node with no `repo` is on none. **Only work that lands is in the interlock's scope, on either side**, because work that keeps its branch cannot race another run's landing. On the launching side, a node stating `publish: "preserve"` is not counted as on its identity: for a live holder on identity I, only the plan's **landing** nodes on I — `publish` omitted or `"land"`, `draft: true` included — are the nodes that must reach its reference, preserve nodes need no dependency and are never named among the nodes that do not reach it, and a live holder on an identity where the plan has no landing node is neither a conflict nor dependency-acknowledged, so a plan whose every lifecycle node on I is preserve launches beside any live holder of I with no `--acknowledge-concurrent` and no dependency. On the holder side, every node session this engine opens for a `publish: "preserve"` node carries one more `onevcs` session label beside `run` and `node`: `publish`, with the value `preserve` (`onepipeline::executor::SESSION_PUBLISH_LABEL`); a landing node's session carries no such label. A live holder carrying `publish=preserve` is never a conflict for any launch; a holder without it — a landing node's, an older engine's, or a session opened by hand — is judged by the rest of this paragraph. A live holder is **attributed** to run R and node N by the `run` and `node` labels this engine stamps on every node session; a holder missing either — a session opened by hand, or by an older engine — is unattributed. A live, attributed holder on identity I is **dependency-acknowledged** when **every** landing node of the plan on I reaches the exact reference `run:R#N`, as its own dep (`onepipeline.deps`) or through the plan's in-plan edges. Deliberately not counted, because each is wider than the concurrency the edge removes: a dep on another node of R, even one downstream of N (R is live-editable, so that node settling need not mean N has); one `run:R#N` edge while another landing node on I lacks it; and any unattributed holder. Every live holder in scope that is not dependency-acknowledged refuses the launch (exit 2) unless `--acknowledge-concurrent` is passed. The refusal starts `concurrent project work refused for run '<run>':` and names each conflicting holder only, as `identity '<id>' held by session '<token>' (owner_pid N)` followed — for an attributed one — by its run and node, the plan's landing nodes on that identity that do not reach it, and the remedy `run:<R>#<N>` under `onepipeline.deps` on them, or — for an unattributed one — that only the flag passes it; it closes with both ways forward, including `pass --acknowledge-concurrent`, and the judgment `--acknowledge-concurrent`'s `--help` states too: Depend on the holding node (a cross-DAG `run:<run>#<node>` dep) when this work needs that work first; acknowledge when this work outranks the concurrent run or no conflict between the two runs' changes is expected. The flag acknowledges **every** live holder in scope, dependency-covered ones included, and none out of it; that override remains visible on stderr and emits `concurrent-acknowledged` with the shared identities and runs — `{shared_identities, runs: {launching, holding_sessions}, holders: [{session, owner_pid, identity?, run?, node?, dependency?}]}`, where `dependency` (`run:R#N`) is present exactly when a dependency also covers that holder and the optional keys are omitted when absent. Every dependency-covered holder, with or without the flag, is named, by identity, run, node and dependency, on one stderr line listing them all, and in `concurrent-deferred`, `{launching, holders: [{identity, session, owner_pid, run, node, dependency, dependents}]}`, `dependents` being the plan's landing node ids on that identity. A stale holder is reported and does not refuse. The interlock sees only live sessions: a concurrent run whose next node on the identity has not opened a session yet is invisible to it, with or without a dependency.

Channel (public contract): `onepipeline next RUN [--filter NAME|SPEC] [--all]`, `reply RUN [FILE] [--correlation C] [--as manager|user]`, `surface RUN --kind KIND --message TEXT`, `decline-ruling RUN --ruling REF [--reason TEXT] [FILE]`, `attest RUN REF`, `stop RUN`. Surfaces and events are emitted as they occur. Reply envelope: legacy verdicts plus `{"version": 1, "commands": [...]}` with ops `add | drop | reparent | retry | cancel | requeue | attest | complete | context` — required fields and validation semantics exactly as ai-orchestrator's live-edit protocol (docs/orchestration.md#live-graph-edits): applied-or-rejected-with-reason, durable command queue, reply exit 0 = applied, 1 = accepted-not-yet-reconciled, 2 = refused/malformed. **Every envelope the reconciler claims is answered.** `reply`'s check is not the only way onto the durable queue: the bus appends what the planner channel's layout passes, and the layout reads only each command's `op`. So a record that does not decode as this build's envelope — a `drop` without `dependents`, a `settle` at an outcome other than `done` or `failed`, an unknown field, a `commands` that is not a list — is refused whole as it is claimed, never discarded: exactly one `command-outcomes.jsonl` line, `{"id": <the record's id as an unsigned integer, else 0>, "applied": false, "reason": "refused: the envelope is malformed: <the decoder's message>"}` with no `results`; one `edit-rejected` per command it carried, whose `author` is the record's own (else `planner`), whose `command` is the command exactly as sent — `{"op": "unreadable", "value": <the command>}` for one that is not an object, since the record's `command` is one — and whose `reason` is the same, so a record whose list is empty journals none; or, for a record with no readable `commands` list, one whose `command` is `{"op": "unreadable", "value": <the record>}`; and one non-blocking `edit-rejected` surface naming the envelope's id and that reason. Nothing in such an envelope applies, a command in it that would decode on its own included, and a driver holding the run answers every such record queued before it lets go — a driver adopted onto a run whose graph has already settled included. **An envelope claimed behind one awaiting a live note's answer is held, in claim order, only when it names a node the envelope awaiting the answer names, or a node an envelope already held behind it names; any other envelope is judged and applied on the pass that claims it.** A command names the node its `id` names and the nodes in its `deps` where it carries any, and an envelope names every node any of its commands names — so an envelope awaiting a note's answer names the nodes its notes address and those its other commands name, and an envelope naming no node, a `complete` or a `finding` about no node among them, is never held. So no envelope's edit to a node commits ahead of an earlier one's: an `amend` of a node a held `add` creates waits behind that `add` rather than being refused for a node not yet there. An envelope naming nodes of two envelopes awaiting answers waits for both, and a held envelope is answered when it is applied, while one that is not held gets its `command-outcomes.jsonl` line and its record in the journal on the pass that claims it. **A live note a `withdraw-note` took back stays withdrawn when a later command of the same envelope refuses as it is delivered.** *Recorded on the manager's ruling `c-41dfb3e80a73b07b16c16c2083ff9868`, approving proposal A of `docs/contract-divergences.md` entry 133.* A conversation has no undo, so once a note's withdrawer has succeeded, the withdrawal's `edit-committed` — operation `note-withdrawn`, `from: "live"`, carrying the supplied `reason` — is journalled exactly once, even though the envelope is otherwise refused. That envelope's one outcome is **applied in part**: `applied: false`, a reason opening `applied in part:`, the withdrawal `applied`, each command that refused `refused` with its own reason, and every other command `validated`, having had no effect. The withdrawn note's own command is answered `refused`, carrying the withdrawal's reason, and no turn is ever presented with it. A driver that dies before answering such an envelope leaves the driver that takes the run over to commit the withdrawal, still exactly once, and to answer the envelope the same way. Until the withdrawal is journalled, that driver offers the note to nobody. **`drop` takes optional `reason` and `close_change_request` fields**, `{"op": "drop", "id": <node>, "dependents": "detach" | "drop", "reason": <text>, "close_change_request": <boolean>}`: absent it is the drop it always was, blank it is refused by name, stated it is carried in the `edit-committed` record's `command`, and `dependents` stays required. `close_change_request` defaults to false and is omitted when false: omitted or false preserves publications and branches. True requests launch-withdrawal semantics for removed lifecycle nodes: close unlanded drafts and clean their branches through onevcs, leave landed work alone, and record the existing task withdrawal so restoration is new work. Retained drafts stacked on a withdrawn parent refuse before effects; failed or partial closes retain graph anchors and can be retried. This applies to CLI and SDK replies with live or absent drivers, including settled runs. A selected lifecycle dispatch or publication still in flight refuses the whole closing drop before effects, naming every such node: cancel them, wait for settlement or parking, then send the same drop. A parked or cancelled draft is closed from its settlement, publication record or the session’s own change request; inability to establish that request refuses without removing its anchor, while a confirmed absence drops normally. Ordinary human retirement is unchanged. An engine older than this release refuses an envelope naming `close_change_request` because commands reject unknown fields; silently dropping without closing would be wrong. It is how a `waiting` human action is retired — `cancel` on a waiting node is refused naming `attest` and `drop`. **A reply is routed by the halves it carries, never by which reader reaches the queue first.** It answers a pending surface only when it carries a **verdict half** — `completion`, `message`, or `reason` — and a **commands-only** envelope (a version and commands, no verdict) belongs to the command path alone: it leaves the pending surface, and any reader waiting there for a verdict, untouched. One carrying both is delivered to both — its commands to the command path, and the envelope itself to the pending surface, out of which that reader reads the verdict. Neither reader advances the other's cursor: the command path has its own durable queue behind its own cursor, so an envelope one reader passes over is still waiting, exactly once, for the reader it was addressed to. **A verdict is addressed to one question.** A question the configured bus raises carries a correlation, and a verdict is bound to one question and carries that question's correlation: `--correlation C` binds it to the question `C` names and refuses, naming it, a correlation no pending question holds; one naming none is bound to the question whose `ask-manager-token:` its `message` echoes, else the question the pending slot holds, else the oldest outstanding question a live listener waits on, and with none of those it is queued carrying no correlation, for the next listener to read. A listener reads its own question's answer, a verdict on any other question its asker raised, and a verdict bound to no question — never a verdict on another asker's question. **A graph edit answers no *question*, and it answers the reconciler finding that asked for it.** A finding the reconciler raises whose text asks for a graph edit carries a **stable correlation**, derived from the finding's kind and the node it concerns, and from the attempt beside them for a finding that can recur per attempt, of which this build raises none — each asks for the edit that takes its node out of the graph, so the finding and the node it is about go together — so the same finding raised again is the same question rather than a second one; the run records against that correlation the op and the target node the finding asked for, in its own state and not on the surface. Committing that edit is what answers it: whether the reply carrying it was bound with `--correlation C` or bound to nothing, the engine appends an answer for that correlation through the same reply record a verdict is appended to, and the finding leaves both what is waiting and what is pending — so nothing reports the run as held on a decision whose answer is already on the graph. A committed edit that is not the one the finding asked for answers nothing, a finding an earlier reply already answered is not answered twice, and a pending surface no finding recorded a request against is left exactly where a commands-only envelope has always left it. Neither wire shape moves for this: a stable correlation is a value in the `correlation` field a surface already declares, and what the engine records beside it is the run's own state. A question an **earlier** reply answered is still not one a verdict can name, and is refused naming it. The one reply that is not refused for naming an answered question is the reply that answered it: an envelope's commands are committed before its verdict half is delivered, so a `--correlation C` naming a finding **and carrying the edit that finding asked for** finds C answered by its own edit by the time it is bound, and that verdict is appended carrying C, releasing the pending slot as any answer does, rather than reporting a failure for a reply whose edit has already landed. It is decided from that envelope's own commands: a verdict carrying none of them, or one whose edit was turned away, is refused exactly as it was, as is a correlation no question ever carried. **A decision about a node a committed edit removed is discharged by that edit.** When a committed `retry` supersedes, or a `drop` removes, the node a standing blocking surface names as its `workstream`, the same commit discharges that surface: one raised under a correlation no reply has answered is answered through the same reply record a verdict is appended to, carrying that correlation and a `reason` naming the edit that removed the node, and one raised under no correlation is marked abandoned by its own id, since nobody is left to act on its answer. This holds for a reconciler finding whatever edit it asked for. Either way the surface stops being a decision the run is held on — `status` no longer reports it and `watch --until surface` does not end on it once `next` has consumed it — it is discharged once, and a surface about a node still in the graph is never discharged this way. A `--correlation C` reply carrying the `retry` or `drop` that removed C's node is the reply whose edit answered C, and its verdict is appended beside that answer rather than refused. A reply carries an open `author` word, defaulting to `planner`. The launch configuration declares every non-planner author and its operation grants; undeclared authors and ungranted operations are refused before anything is written, as is `completion: true` without `complete`. Every accepted non-planner edit is surfaced non-blocking with that author as its source. A `retry` naming neither `branch` nor `resume` **inherits both** from the node it supersedes — a node that ran, committed, and stopped leaves work on a branch, and its own settlement pins that branch to it, so the replacement continues it rather than cutting a fresh one beside committed work nothing points at; a `retry` that names either is answered with what it named. The superseded node leaves the graph in the **same edit**, which emits `node-dropped` — a cancelled node left in a continuous graph holds the run in `waiting` for ever — and what became of it stays in the run's record as its own `node-settled` and the `edit-committed` that replaced it. A `context` note carries exactly **one dispatch**: it attaches to the node's next dispatch and is consumed on delivery. It carries one further optional field, `deliver: auto|live|next`, defaulting to `auto`: `auto` delivers the note into the node's running turn when it has a controllable one and otherwise attaches it to the next dispatch, `live` refuses with a reason when it cannot deliver into the running turn, and `next` is the next-dispatch behaviour explicitly. Anything else is refused. Live delivery is `oneagentgraph interrupt RUN MEMBER --input`, addressed by the graph run and member the dispatch's own relayed envelopes stamp; that verb's exit 3 — no controllable turn in flight — is the `auto` fall-through and the `live` refusal and is not an error, while a delivery that was attempted and failed is refused under both. A note the running turn took is not also owed to the next dispatch, and `edit-committed` records which happened as `delivery: live | deferred` on the `context-added` operation it compiled. Surface consumption restarts the check-in clock of **every member the run's recorded observer graph declares `resettable` in its `schedule`** — `oneagentgraph reset-timer RUN MEMBER` for each, addressed by the graph run the launch record names; a scheduled member that is not `resettable` keeps its cadence, and a run whose observer graph declares no resettable member, or that launched no observer graph, resets nothing and reports no failure for it. The engine names no member: the graph document is the configuration that says which clocks a planner's reading restarts. That is the whole check-in reset contract.

**What an author other than the planner meets when it is refused.** The per-author allowlist is the `planner-channel` layout's, which this crate declares, and the launch's bus configuration is what grants an author its ops: an op nothing grants is refused naming the author by its own word and the reason — the one the configuration states for it under that author's `refusals`, else `nothing grants it to this author`. For an author declared as `observer` and granted none of these, a refused reply's error is `refused: ` followed by the text below, word for word, for each op and for a verdict declaring completion:

```json
[
  {"author": "observer", "command": {"op": "complete", "reason": "every node landed"}, "refused": "'complete' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "command": {"op": "attest", "ref": "sign-off"}, "refused": "'attest' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "command": {"op": "drop", "id": "build", "dependents": "detach"}, "refused": "'drop' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "command": {"op": "reparent", "id": "build", "deps": []}, "refused": "'reparent' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "command": {"op": "amend", "id": "build", "text": "the gate is green"}, "refused": "'amend' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "command": {"op": "note", "id": "build", "addressee": "worker", "text": "stop re-running the judged tier"}, "refused": "'note' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "command": {"op": "settle", "id": "build", "outcome": "done", "evidence": "the change is on the base"}, "refused": "'settle' is not an op the observer may issue: nothing grants it to this author. Surface it to the planner instead"},
  {"author": "observer", "verdict": {"completion": true}, "refused": "declaring the run complete is not something the observer may do: nothing grants it to this author. Surface it to the planner instead"}
]
```

**Whose words a ruling is.** `onepipeline::provenance::Provenance` is `Manager` or `User`, serialized as the lowercase words `"manager"` and `"user"` and defaulting to `Manager`. A manager's ruling is a strong default a dispatch may decline with its reason; a user's — the user's words, relayed by the manager — binds. Reply envelope version 4 adds one optional top-level field, `provenance`, to `channel::Reply` and `channel::layout::ReplyEnvelope`; absent, it is `manager`, so every version 2 and 3 envelope reads as the manager's, and an envelope of the manager's writes no key. `REPLY_ENVELOPE_VERSION` is 4 and `REPLY_ENVELOPE_VERSIONS_READ` is `[4, 3, 2]`. `reply RUN [FILE] [--as manager|user]` and `verbs::reply_as` set it; an envelope stating one provenance while `--as` names the other is refused, exiting `2` with nothing queued, and `verbs::reply` keeps the envelope's own, or `manager`. The command queue's record of an envelope carries it as `provenance` beside `author`, and the journal records it on `edit-committed`, its command-accepted twin and `planner-replied`, on the `note-delivered` and `task-amended` operations, and on each recorded note a `node-dispatched` names as carried or spent; on every one of them the key is written only for `user`, and a record without it — every record written before it existed — reads as `manager`. **Every ruling a dispatch reads is rendered beside one attribution**: a live note's text as onejudge carries it to the worker and the supervisor opens with it as its first line; a carried note's entry under `## Planner context`, an amendment under `### Amendment`, whose precedence sentence names the party — `plan::AMENDMENT_PRECEDENCE` for the manager's and `plan::USER_AMENDMENT_PRECEDENCE` for the user's — and each continuation note under `## Manager notes` carry it, stored with the node so a checkpoint and an adoption keep it; and the answer `onepipeline ask` prints adds to its reply record the `provenance` it was sent as, stated outright for `manager` too, the `attribution` sentence and, for the manager's, the `ruling` reference. The attribution names the party, says that a user's ruling binds, and says that a manager's may be declined with its reason through `onepipeline decline-ruling`, naming the manager's **ruling reference**: an opaque token the engine mints and resolves, stable for the run's life, naming the envelope and command a note or an amendment came in, or the reply that answered a question. **`onepipeline decline-ruling RUN --ruling REF [--reason TEXT] [FILE]`** takes the reason as `--reason TEXT` when given, reading neither `FILE` nor stdin — the one form a caller that can pass only arguments, such as a read-only judge, can use — and otherwise reads it from `FILE`, or from stdin, as `surface` reads its message; `--reason` together with `FILE` is refused naming both, exiting `2` with nothing appended. A reason given by `--reason` raises the same surface, with the same record, as the same text read from stdin. Its library form is `verbs::decline_ruling(paths, ruling, reason) -> Surfaced`. It raises one non-blocking surface of kind `declined-ruling` whose `workstream` is the node and whose `declined_ruling` field is the typed record `channel::DeclinedRuling { node: String, ruling: String, provenance: Provenance, kind: RulingKind, reply: u64, text: String, reason: String }`: the node the ruling was addressed to, the reference it was given, the ruling's party (always `manager`), its kind (`RulingKind`: `note`, `amendment` or `answer`), the id of the reply envelope that carried it — the id `reply` answered it with — the ruling's text, and the reason. **A reader takes every fact of a declined ruling from that record and never from the surface's `message`, which is for people.** The record is present on every `declined-ruling` surface and absent from every other, so every other surface serializes as it always did, and every write of a surface holds it to that, after the channel's hooks as well as before: a `declined-ruling` surface without its readable record, or made blocking, or about a node other than its record's, and a surface of any other kind carrying the record, is refused — at a verb, exiting `2` — with nothing appended, whether the writer offered it so or a hook left it so; the channel's `surfaces` queue, `onepipeline next` and `channel queue` return it. A reference the run does not know, a ruling that is the user's, and an empty reason — a `--reason` that is empty once trimmed among them — are each refused, exiting `2` with nothing appended. The engine acts on the surface no further: it is a report to the manager.

**The user's words, from the session they said them in.** *Recorded as an amendment on the manager rulings of the plan `authoring:user-words-in-briefs`: `c7.0` and `c1.0` of its fifth planning run, `a0` of its sixth, and `a0` of its tenth revision.* A person's own harness session is the regular oneharness session file its hooks record — `oneharness-core`'s `oh-user-hook-events`, read through `resolve_history_dir()`, `find_session_path`, `record_user_turn` and `read_user_turns` and restated nowhere here — keyed by the harness's own session id, which is a launch record's `session` and the `ONEPIPELINE_LAUNCHER_SESSION` a verb runs under. Its **user turns** are the texts `read_user_turns(resolve_history_dir(), <session>)` returns; a run's prompt is never among them. onepipeline keeps no copy of them, adds no store and no read layer, and adds this one flag. *The launching session.* `onepipeline transcript <RUN> --launching-session`, which conflicts with `<NODE>`, prints the turns of the session file of the run's launcher session in order — each turn's prompt under `instruction` and each tool event beneath it, exactly as `transcript` renders a dispatch's turns. A run that records no launcher session, or whose session has no recorded history, prints a short explanation that the launching session is recorded by oneharness's hooks — `[[sync.hooks]]` entries with `event` `user-prompt`, `user-answer`, `post-tool` and `turn-end`, each running `oneharness history record {harness}`, installed with `oneharness sync` — and exits `0`; an unknown run exits `2` as the other run views do, and a history directory that cannot be read exits `2` naming it. `transcript` without the flag is unchanged. *Answers.* Inside the one function every answer path goes through — `human-items answer`, `answer-batch`, and the library call onepipeline-ui's Action items page makes — an answer recorded under `user` provenance is appended through `record_user_turn` to the history of each session it concerns: its free text as one turn, and each label it chose as one turn of its own unless `on_behalf_of` is set, every turn labelled `onepipeline.item=<item id>` and `onepipeline.answer=text|choice`. The sessions an item concerns are those `human-items report` scopes it to — the session that raised it, the session that launched the run whose node raised it, and the sessions that launched a run or plan it blocks — and, for an item blocking all work on the host or one the host raised (an owner naming no manager session and no run, or a dedup key under the engine's `host:` prefix), every session the runs root names by its runs' launch records and its items' raisers. Each such session receives an answer's turns once, however many paths reach it, and only a session whose recorded history exists is written to. An answer under `manager` provenance is never recorded, and a write that fails neither fails nor undoes the answer: it is said on stderr naming the session and the store. *Matching.* A quote is verified when it is a case-sensitive substring of one of a session's user turns once every run of Unicode whitespace in both is one space and both are trimmed; nothing else is normalised and nothing elided, and a blank quote never verifies. A store or session that does not exist holds nothing; a history directory that cannot be read, and a verb that needs a session and has none, are refused as could-not-check, exiting `2`. *Replies.* An envelope under `user` provenance — from `--as user` or its own `provenance` field — is refused, exiting `2` with nothing appended, when it carries no text the engine attributes to the user (its verdict's `message` and `reason`, a `note`'s text and `criterion`, an `amend`'s text) or when any such text is not verified against the acting session, the refusal naming each one; `reply RUN`, `reply --flow` and `verbs::reply` and `verbs::reply_as` apply the same rule. *Human items.* The CLI records `--as user` on the person's behalf, so `human-items answer`, each entry of `answer-batch`, `dismiss --reason` and `note` under it require a `--text` (a `--choice` alone is refused) that is verified against the acting session, and with no acting session are refused as could-not-check, exiting `2` with the item unchanged; a `--choice` beside a verified text is recorded as given, and its label is kept out of the session's user turns. A person's own action — the library call onepipeline-ui's Action items page makes, with no `on_behalf_of` — is recorded exactly as before. *Plans.* A project or task whose metadata holds `onepipeline.user_words` claims that each quote is the user's verbatim words in the session it names, which a host writes from the `ONEPIPELINE_LAUNCHER_SESSION` of the planning session. `onepipeline plan check` and every `start`, under any launch config, refuse with exit `2`, launching nothing, a plan whose project or any task the load reads holds a claim not of the shape below, or any of whose quotes is not verified against the named session — whichever session launches it — naming the record, the session and each quote. A record without the key loads as before. The key is the plan author's, never one the run writes back, so `plan writeback-keys` does not name it.

```json
{
  "onepipeline.user_words": {
    "session": "8f0c2c1e-4a5b-4d6e-9f70-1a2b3c4d5e6f",
    "quotes": ["Keep the old spelling working for a minor."]
  },
  "answer_labels": {"onepipeline.item": "hi-0123456789abcdef0123", "onepipeline.answer": ["text", "choice"]},
  "hook_events": ["user-prompt", "user-answer", "post-tool", "turn-end"],
  "hook_run": "oneharness history record {harness}"
}
```

**A plan launches on any host, and its preflight reports every defect at once.** *Recorded as an amendment on the task of node `portable-launch` of the plan *plans written on one machine, launch on another*, on its manager rulings `a0` and `a1`, with the approved text and the user's-words amendment above unedited; entry 189 records it.* `plan check` and `start` evaluate one preflight, and a plan one accepts under a set of checks is one the other launches. Once the store has loaded the plan it gathers, without stopping at the first, every refusal of the plan's own rules, of the shape of its `onepipeline.user_words` claims, of its templates (C4, C7), of its repositories and execution checkouts on this host, of its release adoptions, and of every registered check, which is handed the loaded plan whatever the engine refused; `plan check` adds, as before, its graph-override and merge-path refusals. Only a plan the store refuses to load leaves the registered checks not run, each reported so. The exit statuses are unchanged: a check that could not be run is still `2`. **A registered check's refusal may carry `human_item`**, one optional key beside `node`, `field` and `reason`: a `HumanItemInput` exactly as `human-items raise --input` takes it, at its `schema_version: 1` — `dedup_key`, `kind`, `title`, `body`, `choices`, `priority`, `owner`, `block`, `approval` and the optional `approval_action` and `expiry` — decoded and validated as that type is, so an item no raise would take makes the whole answer one this build cannot read. Absent is none, so a check written before the key answers as it did. `plan check --json` carries it on that refusal and omits it where there is none; a check's result is an observation, and **`plan check` raises nothing**. A refused `start` raises each supplied item through the host's human-item store under the launch directory's configuration, once per dedup key in the order the refusals carry them — raising one key again is the existing raise, so repeated starts ask nothing twice — an approval reference among them, which completes through the configured adapter the item names; it reports each raised item, and each that could not be raised beside the defects, and it is still refused (exit `2`) and creates no run directory. *User's words.* `plan check` gains `--verify-user-words`, a switch absent by default: only with it is each quote of the plan's claims held to the user turns of the session it names, as the amendment above states, and each unheld quote is an engine refusal on `user_words` naming the record, the session and the quote. Every `start` and every other `plan check` refuses a claim not of the stated shape and reads no session history, so a plan whose quotes were verified where they were planned, and sealed by its review, launches on a host that never saw that session. What a reply, an item answer, a dismissal or a note records as the user's words is held to the acting session exactly as before. *Repositories.* Each repository a node names is resolved through `onevcs`'s public registry; one this host's registry does not list is an engine refusal on `repo` naming its normalized identity and `onevcs register <PATH>`, in `plan check` as in `start` — so `plan check`, which used to load such a plan with a note that its repository's checks had not run, now refuses it. A registered repository `onevcs` cannot resolve for another reason is no such refusal, and its nodes are refused before dispatch with `onevcs`'s own reason as before. A node's `execution_checkout` is a preference: an alias registered here for the node's own identity is kept; an alias registered here for another identity is an engine refusal on `execution_checkout`; an alias this host has not registered is left out of the node's session request, so `onevcs` clones the session from the identity's publication checkout, and `start` and `plan check` say so on stderr, naming the alias and that checkout. The authored task is never changed, so neither is its review; every session still works in its own clone and isolated worktree, and the publication checkout is only ever cloned from.

A check's answer carrying one, as the check writes it on stdout:

```json plan-check-human-item
{
  "refusals": [
    {"node": null, "field": null, "reason": "the design document at v2 has no recorded approval",
     "human_item": {"schema_version": 1, "dedup_key": "design-approval:board:notes:v2", "kind": "question",
       "title": "Approve the design at v2?", "body": "Read the design document at v2 and approve it, or ask for another pass.",
       "choices": [{"id": "approve", "title": "Approve", "description": "It is right as written."},
                   {"id": "revise", "title": "Revise", "description": "It needs another pass."}],
       "priority": "high", "owner": {"session": "8f0c2c1e-4a5b-4d6e-9f70-1a2b3c4d5e6f", "run": null, "plan": "board:notes"},
       "block": {"scope": "plan", "plan": "board:notes"}, "approval": {"board_copy": "board:notes", "key": "v2"},
       "approval_action": {"adapter": "authority", "choice": "approve"}}},
    {"node": "write-notes", "field": "task", "reason": "write-notes is over the host budget"}
  ]
}
```

**The planner channel runs on `onemessagebus`, under a `planner-channel` layout this crate owns.** A run's channel directory is kept by the `onemessagebus` core's local transport under the `planner-channel` layout, which this crate declares itself, at `onepipeline::channel::layout`, over the core's public `Layout` trait — the engine's half of onemessagebus#126, which moves the layout out of `onemessagebus-agent`, where it lived through that crate's 0.7 line. The layout is its four queues, `surfaces`, `replies`, `commands` and `command-outcomes`, and their policies; the op vocabulary and the planner's grants, which make up the per-author allowlist above; the asker a serving session is named by, read from `ONEPIPELINE_CHANNEL_ASKER`; the stamping, renaming, split routing and grant checks a reply is prepared with before it is appended; and the records it registers — `agent.planner-surface@1`, `agent.queued-reply@1`, `agent.queued-commands@1` and `agent.command-outcome@1`, and the reply envelope family `agent.reply-envelope` at versions 2, 3 and 4, from this crate's `schemas/reply-envelope-v2.schema.json`, `schemas/reply-envelope-v3.schema.json` and `schemas/reply-envelope-v4.schema.json`. The agent profile crate registered that family for this channel alone, since its shape is this crate's reply, so the layout registers it too. Every id is the one that crate registered through its 0.7 line, so a record validates against the same id whichever build wrote it, and every byte on disk is what `onepipeline` 0.28.2 writes: a channel directory the `onepipeline-cli` 0.28.2 wheel wrote is read by this build, and one this build writes is read by that wheel, across all eleven files — `surfaces.jsonl`, `queue.json`, `replies.jsonl`, `replies.jsonl.count`, `replies-cursor.json`, `replies-cursor.json.offset`, `commands.jsonl`, `commands.jsonl.count`, `commands-cursor.json`, `commands-cursor.json.offset` and `command-outcomes.jsonl`. Three behaviours of the layout are manager rulings this crate now owns: a waiting surface is superseded on **`source == check-in`**, not on `kind`, because that is what 0.28.2 did; a bare reply is **routed by its halves** — its commands to `commands`, its verdict to `replies`, and an envelope carrying commands and no verdict to `commands` alone; and **an edit envelope requires version 4**, so a version this build reads is read at 4 where a bare envelope is routed — a framed record is checked and kept whole, its declared version included — and an edit envelope declaring any other is refused as `an edit envelope requires version 4`. The queues, cursors, projection and exclusive sections themselves, the wait for a question's answer, and the carry store a note no running turn took waits in are the core's; `onemessagebus`'s own `docs/contract.md` and `docs/transport.md` are the one source of how they behave. What stays this crate's beyond the layout is its vocabulary and its policy: the channel verbs and their exits, the reply envelope and its ops, which question a verdict is addressed to, the surface kinds, and the bytes of every record the channel directory holds. `start --bus-config PATH`, or a launch config's `bus_config`, names an `onemessagebus` configuration the run's channel is kept under, and the launch record keeps it. **A launch record's bus configuration is read best-effort.** A codec it describes without a field the linked `onemessagebus` requires only since the record was written — `select` and `frames`, which that crate's 0.7 line made required — is read with each such field empty, by the type the bus's own schema gives it, and no migration is kept; so `status`, `results`, every other view, the run-end hooks and `adopt` read a run an older build launched. Reading never rewrites the record, and `adopt`, which rewrites it for its own fields, writes the bus configuration back exactly as it was recorded. This engine resolves no codec, so the empty field is refused only where a `serve` resolves that codec, naming it: `codecs.<name>.select is not a dot-separated object path`, then `codecs.<name>.frames is empty`. The launch refuses it, naming the key and its value and creating no run, when it names a transport other than `local`, a `transport.dir`, a profile other than `planner-channel`, a `queues` block, an `authors` block the planner-channel layout refuses. `bus_config` and `envelope_reviewer_bar` are the keys launch-config `schema_version: 7` adds, `dispatch_env_hook` and `dispatch_env_hook_timeout` the keys `schema_version: 8` adds, and `maintenance_config` the key `schema_version: 9` adds, each refused by name in a document declaring an earlier one.

**The envelope and the filter are this crate's, over the `onemessagebus` core.** The envelope's *shape* — a version, a stamp, a stream, a sequence number, a source, a kind, the dimensions, the labels, the payload, the artifacts — and the filter grammar over it are the core's, and **`onemessagebus`'s own `docs/contract.md` is the one source of that shape**, with its `docs/wire.md` beside it; what this document says about the shape and the grammar is a marked copy of it, decided against `onemessagebus` 0.11.2, whose envelope, filter and parser are 0.9.1's (0.9.2 and 0.9.3 add an inbox offer and a shared clock, and change neither — entry 132; 0.9.4 leaves the envelope and the filter grammar as 0.9.3 had them, and its numbered queues and cursors gain a record count and an offset file — entry 143). The **words** in one are `onepipeline`'s, declared at `onepipeline::vocabulary` as the `Agent` vocabulary: the closed `Source` naming the three producers, the four `Phase`s, the six reserved `Labels`, and the `MatchFields` a matcher may name. This is the one crate in the stack that links every producer, so it is the only one where the whole closed set is nameable; each producer declares its own vocabulary over the same core, and `onevcs` owns `Phase`, which is re-exported here rather than restated. **This document is the one source of that vocabulary**, and `tests/contract.rs` drives its fixtures through the types, including the drift check that holds each sibling's labels, source word and phases to this crate's. The envelope, its labels, sources and phases and the artifact reference are re-exported at `onepipeline::event`, and the filter and its matcher at `onepipeline::filter`, at the paths this crate has always published them at. A relayed envelope is no longer one Rust value on both sides of a relay: it crosses at its JSON form, and one that does not cross is reported, naming the session and the reason, with the rest of the batch still relayed. What stays this crate's beside the vocabulary is its policy: the launch config and its `filters:` block, the shipped profiles, the `PipelineKind` set, and each of its payloads, every one registered as the bus message `agent.pipeline.<kind>@2` beside the envelope that carries it.

**The event vocabulary is published as a document.** `onepipeline::vocabulary` generates a `SchemaBundle` — the bus's own type — holding `agent.event-envelope@1`, `agent.event-envelope@2`, `agent.event-filter@1`, `agent.artifact-ref@1` and `agent.labels@1`, followed by the **pipeline payload schemas**: one entry per kind in `PIPELINE_KINDS`, in that order, under `agent.pipeline.<kind>@2` — the id the engine registers that kind's payload as. It is committed at `schemas/events.json` at bundle version `1.1.0`, which is what a host's configuration links by its pin. The compiled-in registry is its one source: `onepipeline::payload::registry` — public, returning the `onemessagebus` `Registry` holding the event vocabulary and every pipeline payload — is what every document is read from, `onepipeline::payload::schema_of` maps a `PipelineKind` to the `SchemaId` its payload is registered under, every document is generated from the type it names, and `tests/contract.rs` fails when the committed file omits a registered kind or differs from that registry, by id or by document. So a record validates against the same document whether a reader holds the compiled registry or the linked bundle, and a consumer's fixture of a journal record is checked against the released engine's own schema rather than a copy. The payload types behind those schemas stay this crate's; the schemas are the contract. `agent.note@1` is not among them: the note contract is `onejudge`'s, published in that crate's own bundle.

Merged stream: envelope NDJSON, one store per run, interleaving the three sources `pipeline`, `agentgraph`, `vcs`. A relayed envelope keeps its producer's own `stream`, `seq`, `source`, and kind, so a sibling's kind is a wire string this library never rejects. A lifecycle node's `onevcs` session is **followed** — `onevcs events TOKEN --follow` — from the moment there is a token until the session closes, so the gate run, the push, the change request, the description written onto it, the draft lifted, the check polling, and the merge reach the store while they happen rather than in one batch at settlement; each session envelope is stamped with the node it belongs to, which its producer cannot know, and an enricher never rewrites a key the producer stamped. A follow that never started, or that neither ended cleanly nor relayed a record, falls back to reading the stream once. This library's **own** kinds are a closed set — the `PipelineKind` enum, which is what emits them — and exactly these, in its order: `run-started`, `concurrent-acknowledged`, `concurrent-deferred`, `node-ready`, `node-dispatched`, `node-settled`, `landing-closures`, `home-status`, `node-requeued`, `edit-committed`, `command-accepted`, `edit-rejected`, `planner-surface-queued`, `planner-surface-dropped`, `planner-surfaced`, `planner-replied`, `human-attested`, `driver-adopted`, `run-stopped`, `driver-exited`, `quiet-worker`, `node-held`, `node-unheld`, `decision-pending`, `decision-cleared`, `cross-dag-satisfied`, `upstream-modified`, `completion-requested`, `release-wait`, `release-arrived`, `release-adopted`, `criterion-checked`, `body-not-drafted`, `note-shown`, `run-hook-fired`, `run-hook-finished`, `run-hook-withheld`, `pool-maintenance`, `dispatch-stopped`, `host-shutdown`, `branches-superseded`, `branches-retired`, `change-retitled`, `review-comments-read`, `title-unverified`, `node-restack-started`, `node-restacked`, `node-landed`, `node-absorbed`, `change-reopened`, `node-readjusted`, `stack-landed-out-of-order`, `change-closed`, `node-checks-read`, `readjust-read-failed`, `review-reply-posted`, `review-reply-not-drafted`, `driver-taken-over`, `driver-superseded`, `landing-registered`, `landing-drafting`, `landing-started`, `landing-finished`, `landing-refused`, `landing-died`, `scratch-removed`, `scratch-retained`, `check-failed`, `checks-unfollowed`, `command-started`, `command-exited`, `guard-started`, `guard-evaluated`, `conversation-fresh`, `hook-migrated`, `store-request-unanswered`, `skills-linked`. **`driver-exited`** is a driver's account of how it let go of the run: every driver that drove a run and lets go of it without crashing — the run settled, paused on a decision, left with nothing it can drive, or a driver-side error it reports — journals exactly one, after its last outcome line, **before it releases the run's ownership lock** and before any run-end hook of that ending fires, so a reader that finds the run free already finds it. Its payload is `{"pid": u32, "settlement": "complete" | "awaiting-planner" | "unattended" | "error", "reason": string | null, "last_answered_command": u64 | null}`: `settlement` is the attached settlement word the driver returns, or `error`; `reason` is the error's message for `error` and `null` otherwise; `last_answered_command` is the highest command envelope id this driver wrote an outcome line for, or `null` where it answered none. A driver killed by a signal or a panic writes nothing, so **the absence of a `driver-exited` after the last `driver-adopted`, on a driver proved over, is how a crash reads**. It carries no state change: the run projection, the views, `watch` and the run-end hooks read a run the same with it as without it, and a reader that predates the kind skips it. `status <RUN>` prints the last one's time and settlement, with an error's reason, and names every command envelope at or below the queue's cursor that has no outcome line. `edit-committed` carries the `author` that submitted the edit. A *dispatch* that produced **nothing** and failed is re-asked, and only that one — an attempt that answered has already answered — and each attempt is recorded as its own `node-dispatched` carrying `attempt`, `attempts`, and the bounded reason the previous attempt gave, so a reader counts dispatches per node to see a retry while the settlement still distinguishes `no-agent-progress` from `task-failed`. A dispatch that ended for a reason that is **not the agent's verdict on its task** settles `dispatch-died` and not `task-failed`, chosen by classifying the failure's own detail rather than by inspecting the branch — so it covers both a dispatch that died holding finished work and one that produced nothing at all. It carries `cause`, the producer's own classification (`rate_limit`, `quota`, `auth`, `spawn-error`, and whatever else that layer spells) carried as the producer spelled it, and `head`, the commit the node's branch was left at; both are omitted where there is none, `branch` carries the branch a node that had one left, and the per-node views — the `died:` line of `results` and the failed node's line of `status` — name the cause and then **say where the work stands, in exactly one of three forms: landed, retired, or a branch that may carry finished work**. Where the run recorded the node's `merge-completed`, the line says the dispatch died after its work landed on its base at the landed commit, and names no branch as recoverable; where no landing is recorded and an idle pass of the run's driver retired the node's branch, as the record of that pass says and the projection folds, that the branch was retired as holding no work beyond its base; otherwise, where a branch is present, that the branch may carry finished work, naming its head where one is present. `dispatch-died` opens `the dispatch died (<cause>)`; a death the provider itself caused keeps its own opening, `the provider killed the dispatch (<cause>)`. Which form the views print changes nothing about the settlement. It is deliberately not `infrastructure-failure`, which is the dispatch layer refusing **before any work began** — an executor that could not start anything, or a session the sibling refused to open, which is never a session that opened with its base's merge left in progress: that one is dispatched, as the publication-failure paragraphs below say — and which is retried for exactly that reason: none of it is the agent's and the failure carries no work to lose. `dispatch-died` is the opposite case, the dispatch started and the agent worked, and it is not retried. One session refusal is neither retried nor settled: a session open the sibling refused as **pool exhausted** (`onevcs::Error::PoolExhausted` — the identity's every slot held and its overflow spent, which the capacity read above can still race) is classified off the typed value at the executor seam, ends the attempt loop at once with no backoff, no boundary attempt spent, no `no-agent-progress` and no `infrastructure-failure`, and **returns the node to queued**: the driver journals `node-requeued` against the node carrying `reason: workspace-exhausted` and the sibling's own `detail`, takes it out of flight without a settlement, holds it under `workspace`, and re-evaluates it on the next paced read. That holds on **any attempt of any node** — no pool-exhausted refusal writes a settlement or spends a boundary attempt. A re-dispatch inside the publication-retry loop refused this way — the attempt after a preserved failure, pinned to the branch the attempt before preserved — **keeps that pin through the queue**: its `node-requeued` also carries the `branch` the wait is against and the `attempt` the refusal interrupted, the wait is shown by `status` for as long as it lasts, and the pass the identity admits it that same attempt is made again on that same branch, recorded as the re-dispatch it is (`attempt`, `attempts`, the reason it answers) and composed with the notes the record holds then, with no settlement in between. A `retry` is never what continues a node the host was merely too busy for. A whole *lifecycle node* is re-dispatched under those same fields where its publication failed in a way that left the work on its branch, which the publication-failure paragraph below decides; the two are one kind and one payload shape, and neither is inferred from the other. The envelope's reserved `round` label is **deprecated and no longer stamped by anything this library writes**; it survives on the envelope because `onepipeline::vocabulary`'s `Labels` still declares it, and a store written when it was stamped still reads. `planner-surface-dropped` records a surface a hook kept off the channel, naming the hook, or what refused it and why; a dropped surface is never delivered or counted as queued.

**Reader records.** *Recorded as an amendment on the ruling of the planner who owns this contract, for node `engine-reader-records`, with the approved text above unedited; entry 159 of `docs/contract-divergences.md` records what this build decided beyond it.* Each addition is optional on the payload, so a record written before it still validates and a reader that ignores it reads what it read before; `schemas/events.json` is at bundle version `2.3.0` and states every field. **`human-attested`** gains `item`, absent where the node was attested with no human item answering or completing it — `onepipeline attest` while its item was open, or a run whose configuration enables no items — and otherwise `{"id": string, "action": "answered" | "completed", "resolution": HumanItemResolution}`, the resolution exactly as the human-item store records it (`actor`, `on_behalf_of`, `provenance`, `choice`, `text`, `reason`). **A surface is joinable by its channel id**: `planner-surface-queued` and `planner-surfaced` carry `surface`, the unsigned integer id `onepipeline surface` prints and `next` delivers, and `correlation`, a string or `null`, from every writer — the engine's own surfaces, `surface`, `decline-ruling`, a review comment and `ask`. A surface naming a node carries it as the record's `node` label. The records written beside a surface — `quiet-worker`, `check-failed` and `checks-unfollowed` — carry that surface's `surface` id, written after the surface is offered, and omit it where a hook dropped or rerouted the surface so it never reached the channel. **`ask` journals the question it puts on a run's channel** as `planner-surface-queued` with `kind: "planner-question"`, its `correlation`, and its `--about` node (by default the asking dispatch's) as the `node` label; a flow's question has no run journal to hold one. **`planner-replied`** gains `correlation`, the question the reply answered, `null` for a reply answering none, beside every field it carried.

**Step outputs and the items that quote them.** *Recorded as an amendment on the ruling of the planner who owns this contract, for node `engine-reader-records`, with the approved text above unedited; entry 159 of `docs/contract-divergences.md` records what this build decided beyond it.* Every command step is also told `ONEPIPELINE_STEP_OUTPUTS`, an absolute path no earlier run of that command used, and may write to it one JSON object whose values are strings: what it **publishes**. On exit 0 the engine records that object as `outputs` on the step's `command-exited`; the key is absent where the command wrote no file, and a step whose command did not exit 0 reads none. A file holding anything else — invalid JSON, a list or another non-object, an object with a value that is not a string, or more than 65536 bytes — settles the step `failed` with `command-failed`, its detail naming the variable, the file and what it holds instead. A `kind: human` node's `human_item` `title`, `body` and each choice's `description` may quote a published value as `${steps.<node>.<output>}`: `<node>` is everything before the placeholder's last `.`, and `<output>` is letters, digits, `_` and `-`. The syntax is deliberately not Jinja's `{{ }}`, because a plan template that renders node metadata is itself Jinja. The loader refuses, naming the node and the field `human_item`, a placeholder that is never closed or names no step or no well-formed output, and one whose `<node>` is not one of the human node's `deps`. When the node becomes eligible the engine substitutes each placeholder with what that step's latest `command-exited` published. **A placeholder naming an output the step did not publish raises no item**: the node keeps waiting, and the engine queues one non-blocking surface of kind `human-item-unraised` about the node, saying which placeholder quoted what, once per reason across drivers; the planner attests the node or drops it.

**Every publication failure is named, and a preserving one is re-dispatched.** `onevcs` reports a `FailureKind` on a publication that ran and did not land, and each one settles its node under a word of its own: `checks-failed` — a required check the host reports concluded red; `checks-unsettled` — the bound on watching the host elapsed with the change still outstanding; `push-rejected` — the publishing push was refused by the merge path; `sync-conflict` — the base moved under the publication and the bounded resolve-and-requeue did not converge; `pushed-unverified` — the publishing push reached the remote and the merge path could not then be read, so the work is on the origin and what a further attempt re-reads is that path rather than the push; and `infrastructure-failure` — the publishing push was refused by the merge path because **this host** is missing a tool or a credential one of its hooks needs, which the hook said itself on the one line beginning with the host-prerequisite marker whose spelling is onevcs's to state, so it is the host and never the work standing in the way, and it settles under the word the dispatch layer already uses for a host that could not launch a dispatch rather than under a word of its own. A cancel, drop or retry of the node **interrupts the publication's watch**: the node's cancellation is handed to onevcs, which asks it wherever the publication waits — on the host's checks, on a merge the host was armed to perform, or on the identity's merge queue — so the stop is not held to the watch's bound. A publication it stops settles the node `cancelled`, the status every stopped dispatch settles under and not a failure word, and is never re-dispatched; nothing is undone, so the branch stays on its remote and the settlement names it and the commit it stands at, any change request stays open, and the session is closed — its worktree released, its branch kept — before the node settles. A retry's replacement that opens a session is not dispatched while the dispatch it superseded is still in flight, so a replacement continuing the same branch opens its session only after the superseded attempt has released it, and nothing the superseded attempt does afterwards can close a session the replacement holds. `publication-failed` is the **residual** and keeps exactly the meaning it had: the gate the repository's own rules name, a request refused at a trust boundary, a seam with no implementation behind it, and a refusal of the publish call itself. Nothing that already had a word changes meaning, and a kind the sibling adds later is a routing decision this crate makes rather than a residual it falls into silently. Every change policy meets them: a publication carrying no draft reason opens its change request as a draft while the required checks run — `onevcs`'s draft lifecycle — so `change-open` watches its checks exactly as `change-auto` does, and a red required check or an elapsed bound under it is `checks-failed` or `checks-unsettled`, re-dispatched on the same branch the same way. What `change-open` still does not do is wait for a merge somebody else owns: once its checks are green the node settles with its change unlanded — `change-open`, the draft lifted, or, where the identity's approvals are required, **`change-review-draft`**: status `done`, the checks green and the change request **kept as a draft for its user's review**, lifted on the host or with `onevcs change ready`. Its dependents proceed. It is distinct from both other drafts: `change-draft` under `done` is a draft the plan asked for with `draft: true`, and `change-draft` under `complete-but-draft` is a fast-adoption node awaiting a release; and a fast-adoption node awaiting a release whose publication opens **no** change request (`local-direct`) is never published as a draft: its finished, accepted branch is held unlanded on its identity's origin through `onevcs preserve`, nothing lands on its base and no change request opens, and it settles **`complete-but-held`** with outcome **`held-for-release`** — read everywhere `complete-but-draft` is, so it holds the run and its dependents — until the release arrives and re-dispatches it on that branch, whose publication then lands as any `local-direct` one does, its merge path running once, at that landing; a publication carrying either reason is never lifted by green checks, and this engine passes the reason on every publication of such a node, a retry's included. A change the host already holds ready is never drafted again — the lift is one-way — so a re-dispatch onto a lifted change's branch republishes with no draft reason unless the plan or a release asks for one. The closeout lifts nothing itself: what its settlement says of a draft the session held is what the publication answered — lifted, merged, or kept for its user's review.

Four of them are **preserving**: the work is still on the branch the session handed back and the *tree* is what was rejected, so the node is **re-dispatched on that branch** rather than settled `failed`. `pushed-unverified` is the exception and is recovered differently — its work is on the origin as well, so nothing about its tree is what has to change, and the recovery is a **bounded re-read of the merge path** rather than a dispatch of the agent: re-dispatching it buys a fresh clone and a fresh complete gate to re-push what the remote already carries. The re-read is bounded by `ONEPIPELINE_MERGE_PATH_READS`, three by default and the whole budget, so `1` is reading once and settling on whatever that said; it stops early on a cancellation, and a verdict that arrives on any read — merged, change request open, queued, or a check the host reports red — settles the node exactly as though the first read had answered it. Reads that never get a verdict settle the node `failed` under `pushed-unverified`, carrying the branch, the commit the push landed at, and `onevcs`'s own sentence about what stopped the read, which also names the `publish-branch` that lands it once the host answers. An **armed** `checks-unsettled` is recovered the same way: where a `change-auto` or `change-direct` publication's wait for its checks elapsed with no required check red and `onevcs` lifted the draft and armed the host's own merge — `PublishOutcome::Failed` with kind `ChecksUnsettled` carrying `armed` — nothing about the tree was rejected and the change lands on the host's clock once its checks pass, so the engine publishes the same session again under the same bound and backoff rather than dispatching the agent. A read that answers `merged` settles the node `done` with its landing like any merge; one that answers `checks-failed` is re-dispatched on the same branch as a red check always is; and an armed `checks-unsettled` still standing when the reads are spent takes the `checks-unsettled` route below. The node's settlement detail — and, where it is re-dispatched, the reason its next dispatch carries — names the change whose merge was armed and how many reads of the merge path it took, beside `onevcs`'s own `merge-armed` record on the journal. A `checks-unsettled` `onevcs` did not arm — a repository that does not allow auto-merge or will not say, or a required check that concluded skipped — is nothing on its way to the base and is handled exactly as before. The re-dispatch is pinned to the preserved branch — continuing it rather than cutting a second one beside committed work — and records **no step as completed**, so every step runs again against the tree that has to change; republishing an unaltered tree meets the same refusal, which is the one ending this must not have. The failure's own reason and the id of every artifact its publication recorded — the check's log, the push's output, the conflict's hunks — reach that dispatch as its **node context**, in the same `## Planner context` section a planner's note is rendered into and disclaiming itself the same way, so a worker meets the diagnosis instead of going to look for it. The planner's own note is not carried again: a note carries exactly one dispatch and the attempt that just ran was it. A preserving failure whose branch the execution checkout did not take back is settled and not re-dispatched — there is nothing left to continue — and `invalid` and `not-implemented` stay terminal by their kind, because they answer the same way however many times they are asked. A refused push carrying the host-prerequisite marker is **not** re-dispatched either, whatever the budget has left: no change to the tree can clear a tool the host does not have, and a worker sent back to the branch would spend every attempt meeting the same refusal. It settles the node `failed` under `infrastructure-failure` — no word of its own and no new event kind — carrying the preserved branch, the commit it stands at, and the hook's own remediation in its detail, so the fix is one install on the host and a `retry`. A refused push carrying no such line is `push-rejected`, exactly as before.

The loop is **bounded**, by `ONEPIPELINE_PUBLICATION_ATTEMPTS` and three by default — the whole budget, so `1` is publishing once and settling on whatever that said. Each attempt after the first is recorded as its own `node-dispatched` carrying `attempt`, `attempts`, and the bounded reason the previous attempt gave, which is the same shape a dispatch that produced nothing is re-asked under. A node that spends the budget settles `failed` under the **last** failure's word, with a detail naming how many attempts were made, the branch they were made on, and what each one ended with — the difference between a check to fix and a check that is never going to pass.

**A conflict with the base is the worker's to conclude.** This engine leaves `SessionRequest.refuse_conflicts` unset, so `onevcs` opens a session continuing a branch whose base has moved to conflict with it **with the merge in progress** — `MERGE_HEAD`, the unmerged entries and git's markers in the worktree — and reports it as `Session.conflict` (`paths`, `base_commit`, `branch_tip`). Every session the engine opens that opens that way — a node's first step, a pinned continuation, a preserving re-dispatch, a retry pinned to a branch — is **dispatched to the worker as an ordinary attempt**: it is never settled `infrastructure-failure` and nothing is surfaced at that point. The `session-opened` envelope the executor relays carries the conflict under `conflict`, in `onevcs`'s own shape, and the task that dispatch's worker and judge receive carries two additions. Under `## Planner context`, as observed state and ahead of any diagnosis a re-dispatch already carries there: that the session opened with a merge in progress; the base's name and `base_commit`, and the branch and its `branch_tip`; the unmerged paths; the base's commits between `branch_tip` and `base_commit` that touch those paths, one line each, at most twenty, with a note naming how many more there are when there are more; and that concluding the merge, as a merge commit on top of the branch, comes before anything else and that it is never aborted, rebased, squashed or force-pushed. And one criterion, at the end of `## Acceptance criteria` — after the task's own criteria and after any `### Amendment` — under its own sub-heading, opening with a sentence saying the engine added it because the session opened with an unfinished merge, which is deliberately not the amendment's precedence sentence because nobody amended the bar. The heading, that sentence and the criterion's template are `pub` constants of `onepipeline::plan` — `MERGE_RESOLUTION_HEADING`, `MERGE_RESOLUTION_PREAMBLE` and `MERGE_RESOLUTION_CRITERION` — and are exactly these, `{base_commit}`, `{branch}` and `{paths}` (each unmerged path in backticks, comma-separated) being filled in per dispatch:

```json
{
  "merge_resolution": {
    "heading": "### Merge resolution",
    "preamble": "The engine added this criterion because this dispatch's session opened with an unfinished merge of its base into its branch.",
    "criterion": "The merge of `{base_commit}` into `{branch}` is concluded by a commit on `{branch}` whose parents include `{base_commit}`; no merge is in progress; no path is unmerged; no conflict marker remains in {paths}; and the checks that exercise the files the resolution touched are green over the finished tree."
  }
}
```

A later step of a multi-step node works in the first step's worktree, and no step reaches publication with the merge unfinished other than into `onevcs`'s refusal. A conflicted dispatch spends the node's **publication budget**, `ONEPIPELINE_PUBLICATION_ATTEMPTS`, and nothing else — no knob of its own, and not the dispatch boundary's: a worker that does not conclude the merge publishes into `onevcs`'s refusal, which is `sync-conflict` and preserving, and is re-dispatched onto the same branch while the budget lasts. Such an attempt cannot move the branch, so publishing the same commit twice does not end its loop early as it ends any other. When the budget is spent the node settles `failed`/`sync-conflict` exactly as the loop above settles it, and — where at least one of its dispatches was handed a conflicted session and the last attempt ended `sync-conflict` — the reconciler then raises one **blocking** finding of kind `session-conflict`, under that kind's stable correlation and asking for a `retry`. Its text says the worker was dispatched into the conflict with the base N times and did not converge, and names the last such attempt's unmerged paths, the branch, and `onevcs`'s last reason; it asks the supervisor for a decision — a `retry`, with an amended task where the resolution needs direction — and never for a merge by a person. No outcome word is added for any of this.

**Filtering is owned by the stream's source.** Consumers have different attention budgets, so each producer takes a filter and narrows what it emits, rather than every consumer downstream re-filtering the same firehose. One grammar across the stack: `{include: [matcher, ...], exclude: [matcher, ...]}`. A matcher's fields are all optional and conjoin — every field it names must hold — and they are `source` (exact equality), `kind` (a glob over the kind's kebab-case wire string, where `*` stands for any run of characters including none and every other character is itself), `phase` (exact equality against this vocabulary's one reserved top-level dimension, which this crate stamps on nothing it writes and relays as `onevcs` stamped it), the reserved labels `run_id`, `node`, `step`, `member`, `persona` (exact equality; a matcher naming a label the envelope did not stamp does not match it), and — *amended on the planner's ruling recorded at entry 123 of `docs/contract-divergences.md`* — `significance` (exact equality against the word — milestone, blocker or progress — a producer stamped among an envelope's labels; an unstamped envelope does not match it). An absent or empty `include` admits everything; a match in `exclude` always rejects, whatever `include` said. `stream` is deliberately not matchable — it names a producing process rather than anything a consumer means — and neither are payload fields, nor the deprecated `round`. A **relayed** envelope's `kind` is matched as the wire string it arrived as: a sibling library's kind is not the reading library's own set, and is never rejected for being unknown. Like the envelope, the filter type is the `onemessagebus` core's `Filter` over this crate's own vocabulary, re-exported as `onepipeline::filter::EventFilter`; every producer in the stack declares the same grammar over its own vocabulary, so one implementation of the grammar filters all of them and a filter crosses to a sibling at its JSON form. This paragraph is a marked copy of `onemessagebus`'s contract, and this crate's contract test drives the example below through the re-exported type, so a bus release whose grammar stops matching this text fails this crate's gate. A spec is **external input** and is refused where it is read, naming what it is about: a field that is not a matcher field is named in the refusal, placed by its line and column in the spec (re-decided against `onemessagebus` 0.11.2, whose parser places it so, as 0.9.3's did — entries 123 and 143), and a matcher naming no field at all is named by its list and its position in it (it matches every envelope, so one in `exclude` silences the stream entirely) and one whose field is empty (nothing on the stream carries an empty kind or an empty label).

A launch declares a `filters:` block, in a **launch config** — `onepipeline start PROJECT --launch-config FILE`, a YAML or JSON document of its own — and equivalently on the command line, as `--filter-agentgraph SPEC`, `--filter-vcs SPEC`, and repeatable `--filter-profile NAME=SPEC`, each `SPEC` a path to a file holding a filter or the document itself inline as JSON. The config is the base and each flag overrides the part of it that it names: the two source filters wholesale, and a profile **by name**, so a config holding a team's profiles beside a plan can have one replaced for one launch without restating the rest. The resulting block is retained in the launch record and replayed by `adopt`.

Launch config (YAML or JSON, by path):

```yaml
schema_version: 2                     # this build reads 2 and 1; another number is refused by it
pr_author_graph: ./graphs/pr-author.yaml  # a schema 2 key, the operator's own graph; --pr-author-graph overrides it
filters:                              # optional, and omitted from what this crate writes when empty
  agentgraph:                         # forwarded to every oneagentgraph launch this run starts
    exclude: [{kind: turn-activity}]
  vcs:                                # the typed value every followed onevcs session is read through
    include: [{kind: "gate-*"}, {kind: session-closed}]
  profiles:                           # named read-time views; planner and detailed ship and are overridable
    planner:
      include: [{source: pipeline}]
    detailed: {}
```

The config is **external input**: an unknown key is refused by name rather than dropped, a `schema_version` this build does not read is refused by its number — naming the ones it does — and a filter it carries is refused by the grammar's own rules above; all of it before a run is minted, so a launch that could not be honoured never cuts a session. `schema_version: 2` is `pr_author_graph`, and the bump is **additive** the way the plan schema's is: a version-1 config is a complete document this build still reads, and naming that key there is refused **by the key's own name** rather than by the number. A document declaring only its version is a launch that says nothing at all, which is what a launch naming no config already means; every optional key — the block, and the graph — is omitted from what this crate writes when it is empty, so a config round-trips as the file wrote it, a launch that names no drafting graph is written as a document a version-1 reader accepts, and a launch record from a build predating either still reads.

The filter block itself has two halves, and they are not the same thing:

**Source filters** decide what enters the merged store, and are passed through to the library that owns each stream: `filters.agentgraph` reaches every `oneagentgraph` launch this run starts — the observer graph and every node-scope dispatch — as that binary's own `--event-filter` / `events.filter`, and `filters.vcs` is the typed value the linked `onevcs` `EventStream` filtered constructor takes for every followed session, and for the read that covers that follow's tail. Declared once at launch, so a run also stops paying to relay events nobody will read. A launch naming no `filters:` block ingests exactly what it always did.

**Read-time profiles** shape what one reader is shown and **never touch the store**: `onepipeline next RUN [--filter NAME|SPEC] [--all]` and `onepipeline monitor RUN [--filter NAME|SPEC] [--all]`, where a bare name selects one of the run's profiles, a spec is read inline or from a file, `--all` is no profile at all, and naming neither is the shipped `planner` profile. `next` reports its shaped event view beside the surface it claimed. A profile that names no profile this run has is refused, naming the ones it does. Shipped: `planner` is `include: [{source: pipeline}, {source: vcs, significance: milestone}, {source: vcs, significance: blocker}], exclude: [{source: pipeline, significance: progress}]` — every pipeline-level event but one stamped progress, and every `vcs` milestone and blocker, with the detailed `agentgraph` activity and `vcs` progress behind them left out; an unstamped pipeline event is in and an unstamped `vcs` event is out (*amended on the planner's ruling recorded at entry 123 of `docs/contract-divergences.md`*) — and `detailed` is unfiltered — the whole merged stream, which is what an observer reads; both are overridden by declaring a profile of that name, and no other name is an alias of either. A profile shapes the **event view** and nothing else: which surfaces exist and the unread-surface accounting over them belong to the channel, so a blocking surface is delivered under every profile.

Executor seam:

```rust
pub trait Executor {
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities;      // { vcs_sessions: bool, ... }
    fn capacity(&self) -> CapacityReport;        // { slots_free, load1, mem_free_bytes }
    fn dispatch(&self, req: DispatchRequest) -> Result<Box<dyn DispatchHandle>>;
}
pub struct DispatchRequest {
    pub graph: ConfigRef,                        // content-addressed node-scope agent-graph config (oneagentgraph type)
    pub task: String,
    pub labels: Labels,                          // reserved: run_id, node, step, persona
    pub controls: NodeControls,                  // the node's own dispatch controls: { max_turns: Option<NonZeroU32>, skills: Vec<String> }
    pub workspace: WorkspaceSpec,                // Path(PathBuf) | VcsSession(SessionRequest: onevcs type)
    pub cancel: CancellationToken,
    pub attempt: NonZeroU32,                     // which attempt of the node this is, counting from one: what its node-dispatched records
}
pub trait DispatchHandle {
    fn events(&mut self) -> EventStream;         // envelope NDJSON relayed from wherever it runs
    fn wait(&mut self) -> Result<DispatchOutcome>;
    fn cancel(&self, mode: CancelMode);          // Cooperative | Kill
}
#[non_exhaustive]
pub struct DispatchOutcome {
    pub succeeded: bool,                         // the settlement itself: a stream of turns does not carry it
    pub detail: String,
    pub session: Option<String>,                 // the executing machine opened it, so it hands the token back
    pub branch: Option<String>,
}
```

`WorkspaceSpec::VcsSession` means the machine running the dispatch opens the onevcs session there — so the request carries `onevcs::SessionRequest`, the *ask*, and never an opened `onevcs::Session`; v1 ships `LocalExecutor` only (supports both variants), the trait + rules grammar are shaped for WS dispatch-server and k8s executors. `DispatchOutcome` is `#[non_exhaustive]`: naming a further field later is additive.

**Every session a node opens says whose it is, on `onevcs`'s own record.** Where the executing machine opens a `WorkspaceSpec::VcsSession`, it opens it with `SessionRequest.labels` carrying three keys that mirror the dispatch's own event labels: `run` (the dispatch's `run_id`), `node` (its `node`), and `launcher` (the launching session `ONEPIPELINE_LAUNCHER_SESSION` named at launch, as the launch record holds it — the identity `runs --mine` and `unwatched --session` are keyed on). A launch nothing attributed stamps `run` and `node` and **omits** `launcher` rather than stamping it empty or as `unknown`. That holds for every shape of session a node opens — a fresh one, one a retry onto the same branch takes up (whose `run` and `node` become the retry's), and a pooled slot — and the observer graph, which opens no session, stamps nothing. `onevcs` stores them and reports them on `session holders` and every `recoverable` row, and filters both by `--label`, so a listing of a host's preserved branches says whose each is without joining a run's journal. The keys are a contract three parties hold to — this crate stamping, `onevcs` storing and filtering, and a consuming host reading — and they are the constants `onepipeline::executor::{SESSION_RUN_LABEL, SESSION_NODE_LABEL, SESSION_LAUNCHER_LABEL}`, which `tests/contract.rs` reconciles against this block:

```json
{
  "onevcs_session_labels": {
    "keys": {"run": "run", "node": "node", "launcher": "launcher"},
    "mirrors": {"run": "run_id", "node": "node"},
    "attributed": {"run": "demo-1", "node": "service", "launcher": "session-a"},
    "unattributed": {"run": "demo-1", "node": "service"}
  }
}
```

Executor rules (YAML, ordered predicates over capacity + node labels):

```yaml
executors:
  - {name: local, type: local, max_load1: 8.0, min_free_mem: 2GiB}
rules:
  - when: {executor_has_capacity: local}
    use: local
  - use: local
```

`min_free_mem` is carried as the string a rules file wrote it as, so the file round-trips; the units are exactly `B`, `KiB`, `MiB`, `GiB`, `TiB`, and a bare byte count. Any other unit is refused when the rules file loads, naming the executor and the list — read leniently an unreadable limit means *no limit at all*, so the one file written to keep dispatches off an exhausted host would be the file that removed the bound.

`when` is a mapping, and there are exactly two predicate families in it. `executor_has_capacity: NAME` matches on **capacity**: the named executor's `CapacityReport` against the limits its `executors` entry declares. `node_label: {KEY: VALUE, ...}` matches on the **node's labels** by exact string equality, never a glob or a pattern. The keys it may name are the reserved ones that exist when the choice is made — `run_id`, `node`, `persona` — because an executor is chosen once per node, before any of its steps run; `step`, `round`, and a free-form extra are refused at load rather than left as a condition nothing can satisfy. Several conditions in one `when` conjoin: all of them hold or the rule does not fire. A `when` naming neither family is refused at load rather than read as an always-true rule. A rule with no `when` at all is the fallback, and the first rule that holds decides.

Views (CLI): `runs`, `status`, `host`, `monitor RUN [--filter NAME|SPEC] [--all]`, `results`, `goals`, `transcript RUN [NODE]`, `telemetry [--breakdown]` — unread-surface accounting, driver liveness (DRIVER DEAD vs PARKED vs UNDRIVEN, where `PARKED` is a live, quiet driver and is driven), provider-health block sourced from `oneagentgraph health`. No view reports a round: the read model is the continuous graph state folded from the journal, and the ledger records it as one `result.json` per run, rewritten whenever a driver closes out. `results` names each run-end hook that fired — which hook, its reason kind, its ending, its exit, its log path, and the last 20 lines of its output — and each let-go that withheld one. `status` reports, per in-flight node, **what its dispatch is doing now**, how many events it has recorded, and how long since the last one, read from the `turn-activity` records `oneagentgraph` emits from both member kinds through `views::transcript` below. `transcript` renders a dispatched turn's tools from those same records, read the same way, and its words from the report a `member-settled` retained at `report_path` — a two-party member's conversation as onejudge's own transcript, and a single-sided member's as the answer each harness that ran gave, because that is the report each kind settles with. That report is **copied into the run's own storage as the settlement is ingested** — from a process this library started, refusing anything that is not the producing library's own plain file, of its own name, within a bounded size — and every reader afterwards opens only that copy, at a path derived from the settlement rather than taken from it. A settlement whose copy the run does not hold is named as unretained, and the path it claimed is printed and never opened. `telemetry` carries per-party `usage` — `agent`, `judge`, `llmlint`, `total`, each with `input`, `output`, `cache_read`, `cache_write`, and `cost_usd` — and eight WALL buckets that sum exactly: `agent`, `judge`, `llmlint`, `gate`, `publication_wait`, `lock_wait`, `setup`, `scheduling`. Where two nodes are doing different things across one millisecond it is named by the more specific of the two, which is what keeps gate time and lock waiting separable from agent time. A bucket or a party nothing in the stack measures is served **absent**, never as a zero that reads as measured.

**A turn record's content is resolved in one place: `views::transcript`.** Once history is on, the linked `oneagentgraph` relays `turn-started`, `turn-message` and `turn-activity` with a `transcript` reference into the oneharness history file instead of bounded copies, and every engine view of a turn's content reads it through `views::transcript::resolve(&TranscriptRef) -> Result<Resolved, Unresolved>`. `TranscriptRef::of(kind, payload)` reads a relayed record's `transcript` — its `history_dir`, `history_project`, `history_session`, `history_id`, and, on an activity, its `index` and `tool_call_id` — as `TranscriptRef::Instruction`, `TranscriptRef::Message`, `TranscriptRef::Decision` (a supervisor's — `role: user` — `turn-message`) or `TranscriptRef::Activity`, and a record carrying a bounded copy and no reference as `TranscriptRef::Copy { text, cut }`, so a journal written before references and a turn with history off go through the same call; `views::transcript::of_record(kind, payload)` is the two in one. A reference is resolved by the rules `oneagentgraph`'s `docs/contract.md` states — an activity by its `type: event` line whose `run_id` is the `history_id` and whose `event.index` is the `index` (and whose `tool_call_id` agrees, where both carry one), an instruction by the `type: run-started` line with that `history_id`, else the closing `type: run` line's `prompt`, a message by the closing `type: run` line's `text`, and a supervisor's message by the `message` of the decision that `text` holds, read through onejudge's own `parse_supervisor` — the instruction the agent was handed, as its copy carried it, never the decision document around it, and unreadable where the decision carried none; a supervisor's own `turn-started` resolves to the whole `run-started` prompt of the judge's session — the brief it was actually given, with the agent's reply rendered into it — where its bounded copy carried only that reply, which the conversation already holds as the agent's own `turn-message` — always matching the `history_id` and never the `index` alone, because the index restarts for each fallback candidate written into one file. The file is found through the linked `oneharness-core`'s `io::history::find_session_path`, and a file still being written is read up to its last complete line. `Resolved` holds the entry's whole `text` — `Text::Instruction`, `Text::Message`, `Text::Reasoning`, or `Text::Tool { kind, name, input, output }`, whose `kind` is a `ToolKind` (`Call`, `Result`, or `Other` for a kind oneharness adds later) — its `description`, and `cut`, the copy's own cut flag, which nothing read out of a history file sets. The `description` is one line of at most `DESCRIPTION_MAX_CHARS` (120) characters: for a shell tool the command's first line, its shell wrapper removed; for a file tool its verb and path; for a search tool its pattern; for any other tool its name and first argument; for a tool's result the first line of its output; for a message or an instruction its first line. `Unresolved` names the file and why — `Why::MissingFile`, `Why::MissingEntry` or `Why::Unreadable`, spelled `missing-file`, `missing-entry`, `unreadable` — where an entry whose fields are not the types oneharness writes is unreadable rather than empty, and a copy whose text is not a string or whose cut flag is not a boolean is unreadable too, naming `<KIND copy>` for its file; every view renders it as `transcript unavailable: <path>: <why>`, never as a blank. Its readers are the summary line `monitor` and `watch` share, which appends a reference's description to the record's kind; `watch`'s machine record; `transcript`, which shows a reference's whole instruction and message text under its turn and an activity's whole input and output, cut by no view ceiling; `status`'s "doing now", whose fold keeps the last activity's reference and resolves it when the readout is drawn; and note confirmation, which matches a note against the whole resolved prompt. A record carrying a copy renders exactly as it did before references. `watch` shows, beside its own closed set of kinds and through the caller's own profile, every `turn-started`, `turn-message` and `turn-activity` that carries a reference — never a copy, and never through the `planner` profile, which admits no relayed turn — and its machine record for one carries an optional `transcript` object beside `event`, omitted for a record carrying no reference: the description and the whole text under the field naming what it is (`instruction`, `message`, `reasoning`, or a tool's `input` and `output`), or the diagnostic with the `path` and `why` it names:

```json watch-transcript
[
  {"watch":"event","event":{"kind":"turn-activity"},"transcript":{"description":"cargo nextest run --workspace","input":"{\"command\":\"cargo nextest run --workspace\\necho done\"}","output":null}},
  {"watch":"event","event":{"kind":"turn-started"},"transcript":{"description":"## What","instruction":"## What\nthe whole prompt"}},
  {"watch":"event","event":{"kind":"turn-activity"},"transcript":{"unavailable":"transcript unavailable: /state/oneharness/history/project/session.jsonl: missing-file","path":"/state/oneharness/history/project/session.jsonl","why":"missing-file"}}
]
```

The relay journals a reference record **exactly as `oneagentgraph` wrote it**: the ingest re-bound that keeps a relayed payload text inside the envelope's bound applies only to records still carrying a copy. **The engine never removes a referenced history file**: nothing it does — `onepipeline scratch discard`, scratch removal at a run's ending, and worktree reaping included — touches the oneharness history store, which follows oneharness's own retention rule. Relayed `onevcs` records are journalled unchanged as well, and a `change-check` keeps the `started_at` and `completed_at` `onevcs` records on it.

**Each change's cycle time is `telemetry RUN --changes [--json]`.** No single record is a change's cycle time, so the view aggregates it from the run's merged store, where the streams meet: the lineage's `node-dispatched` records, its publications, the `gate-run` records and the `landed_at` / `landing` fields the linked `onevcs` writes on the session streams a run follows, and its waits. `--changes` requires a run and conflicts with `--breakdown`; `--json` requires `--changes`. The text form is one line per change; `--json` prints exactly one line, this document:

```json
{"schema_version": 1, "run_id": "demo-1",
 "changes": [{
   "node": "service-2",
   "lineage": ["service", "service-2"],
   "repository": "github.com/owner/service",
   "branch": "demo-1/service",
   "change_url": null,
   "outcome": "merged",
   "dispatched_at": "2026-10-05T03:00:00.000Z",
   "landed_at": "2026-10-05T05:44:36.500Z",
   "landing": "555628ca697c4530fe152e784dfa4773cd0b70d1",
   "cycle_seconds": 9876.5,
   "dispatches": 3,
   "publication_attempts": 2,
   "gate_runs": [{"gate": "pre-push", "attempt": 1,
                  "started_at": "2026-10-05T03:30:00.000Z", "ended_at": "2026-10-05T03:53:14.200Z",
                  "seconds": 1394.2, "verdict": "failed"},
                 {"gate": "pre-push", "attempt": 2,
                  "started_at": "2026-10-05T05:00:00.000Z", "ended_at": "2026-10-05T05:23:14.200Z",
                  "seconds": 1394.2, "verdict": "passed"}],
   "gate_seconds": 2788.4,
   "segments": {"agent": 5400.0, "scheduling": 600.0, "gate": 2788.4, "publication": 900.0,
                "review_wait": 0.0, "merge_queue": 188.1, "release_wait": 0.0, "other": 0.0},
   "not_measured": []
 }]}
```

**One entry per lineage**, in order of its first dispatch: a `retry` chain is one change, `lineage` lists its ids first id first, and `node` is its last member. A node that never opened a session — a direct node — is an entry with `repository: null`. `repository` is the identity `onevcs` named on the lineage's session records; `branch` the branch its settlement or session named; `change_url` the change request its publication opened; `outcome` the settling node's outcome word, or its status where it recorded none. **Timing.** `dispatched_at` is the lineage's first `node-dispatched`, the first id's and not a retry's. `landed_at` and `landing` are the fields of the `onevcs` landing record — a `landed_at` before the first dispatch, or beside no landing commit, is read as `null`, never estimated — — `merge-completed` or `change-merged` — the run's store holds for the lineage, each `null` where there is none; a record an older `onevcs` wrote names its commit as `sha` and no time, and is read as a `landing` with `landed_at: null`. `cycle_seconds` is `landed_at - dispatched_at`, and `null` when the change has not landed — a `preserved`, `change-open` or `change-draft` change has not. `segments` are seconds, each a whole number of milliseconds, that sum **exactly** to `cycle_seconds`, or, for a change that has not landed, to the run's last record minus `dispatched_at`: every boundary a record states is cut once, and every slice between two cuts is named by one segment. `agent` is a dispatch from its `node-dispatched` to its agent's `member-settled` — to its node's settlement, for a node that publishes nothing; `scheduling` is a change waiting on a decision — after a failed settlement, a requeue or a hold, until its next dispatch; `gate` is each `gate-run`'s own `started_at` to `ended_at`; `publication` is the closeout outside a gate, from the agent settling to its required checks settling or its landing; `review_wait` is a change waiting on a person — a green change kept a draft for its user's review (`draft-kept-for-review`, which accounts for the wait from its checks settling), or a draft its plan held (`change-drafted` of kind `held`); `merge_queue` is from `merge-queued` to the landing; `release_wait` is a change held for a release — a node held waiting on releases, or a draft opened `awaiting-release`; and `other` is time the records do not decide. `not_measured` names each segment the records could not decide, and that segment's time is counted in `other`, never estimated: `review_wait` where a change request waited to merge after its checks settled with nothing recording whether on a reviewer or its host, and `gate` — with `publication`, for a change that published, because the gate would have run inside it — where the run's records carry no `gate-run`. A change settled `done` without landing counts the rest of its interval in `other`. **Counts.** `dispatches` counts `node-dispatched` across the lineage. `publication_attempts` counts the dispatches whose closeout published — a `published`, `push`, `gate-run`, change request, merge or sync conflict recorded after its agent settled — so a re-dispatch after a preserving failure is one more. `gate_runs` lists every `gate-run` across the lineage's sessions in time order, each `{gate: pre-push | required-checks, attempt, started_at, ended_at, seconds, verdict: passed | failed | no-verdict | passed-with-skipped}` with `seconds` exactly `ended_at - started_at`, and `gate_seconds` is their sum; a `gate-run` naming a gate or a verdict this build has no word for, or whose interval does not hold together, is passed over. Every time in the document is a UTC millisecond stamp, `YYYY-MM-DDThh:mm:ss.sssZ`. **Older runs** are read the same way and the view never fails on one: a run recorded before the linked `onevcs` emitted `gate-run` has `gate_runs: []` and `gate` in `not_measured`. The SDK surface is `onepipeline::telemetry`: `ChangeTelemetry { schema_version, run_id, changes }`, `ChangeCycle` with exactly the fields above, `Stamp` (each time above: `as_str`, `millis`, and refused on read in any other shape), `GateRun` (refused on read where its interval runs backwards or its `seconds` is not its stamps' difference), `GateName { PrePush, RequiredChecks }` and `GateVerdict { Passed, Failed, NoVerdict, PassedWithSkipped }` kebab-case on the wire, `Segments` with the eight `f64` fields and `get(Segment)`, `Segment` (snake_case, `Segment::ALL` in the order above, `as_str`), `CHANGE_TELEMETRY_SCHEMA_VERSION` (`1`), `changes_of_run(&RunPaths, &[Envelope]) -> ChangeTelemetry`, and `render_changes(&ChangeTelemetry) -> String`; every document type refuses an unknown field and a `schema_version` other than `1`, and a change that does not hold together is refused on read — a `landed_at` before `dispatched_at` or without a `landing`, a `cycle_seconds` that is not `landed_at - dispatched_at` or is present without a landing, a `gate_seconds` that is not its gate runs' sum, a landed change's segments not summing to its cycle, or a segment that is not a whole, non-negative number of milliseconds.

**A host is shut down with one command, and it is not a stop.** `onepipeline shutdown [RUN] [--mine] [--host] [--grace SECONDS] [--force]` ends the running work on this host the way a person would want it ended: it asks every live dispatch to wrap up and commit, waits, stops what is left, and then makes sure every branch that work is on has reached its origin. Exactly one scope, and it is required — the positional `RUN`, `--mine` (every run this session owns, as `runs --mine` selects them), or `--host` (every run under the runs root this invocation reads, whoever owns it); naming none, or naming two, is refused before anything is signalled. The three scopes behave **identically** — interrupt, wait, forceful stop of survivors, then the preserving push — and differ only in which runs they enumerate. `RUN` and `--mine` keep `stop`'s ownership rule and refuse a run another session owns, naming the owner and signalling nothing; `--host` deliberately does not, because shutting a host down is a decision about the host rather than about one run, and what stands in for the refusal is the report, which names every run's owner. `--grace SECONDS` is how long a dispatch has to end itself after it is asked, **default 600** — integer seconds, as `--hook-timeout` and `--heartbeat-interval` are, with no environment rung under it; `--force` skips the interrupt and the wait and goes straight to the teardown, and `--grace 0` is the same path. There is no `--json`: the typed answer below is what a program reads.

Per run, in order: **nothing new starts** — once a run's shutdown has begun that run dispatches no further node; **every live dispatch is asked to stop** through the lever a `cancel` already pulls, `oneagentgraph interrupt RUN MEMBER --input` per turn address with the cancellation's own redirection and the same three answers, none of which is a failure, a dispatch that has named no turn recorded as having none to ask, and the addresses read off the graph run and member that dispatch's own relayed envelopes stamp; **the wait**, up to `--grace`, watching the dispatch processes the run's own dispatch registry names with its start token and never `ps`; **the teardown**, of whatever is still standing at the deadline and then the run's driver, the way `stop` ends them — SIGTERM first, escalation after, the whole descendant tree and never a process group, survivors reported by pid, answering `stop`'s own teardown vocabulary unchanged; and **the preserving push**, `onevcs::preserve` for every branch the run's own records name — the session each node worked in, in flight or closed, and every branch the run preserved — attempted whether or not the teardown ended everything, with a push that fails for one branch reported and the others still pushed. Nothing here opens a change request, runs a merge path, or touches a base.

**Nodes are left where they are, and the run stays adoptable.** No node is parked, no node is settled by the shutdown, nothing is written back to the plan store and no claim is released. A node whose dispatch was in flight is left in flight, which is exactly the state `adopt` already reconciles, and `onepipeline adopt <run-id>` reattaches a driver as it does after a `stop`. **A shutdown journals no `run-stopped` and fires no run-end hook** — the run has not ended, it has been put down mid-flight to be picked up again, and a failure hook here would launch follow-up work on a machine that is going away. What it journals instead, on each run's own journal, are the two kinds the closed list above carries: `dispatch-stopped`, labelled with the node, one per live dispatch it acted on, `{"pid": u32, "interrupt": "delivered"|"no-turn"|"failed"|"not-asked", "detail": string, "ended": "graceful"|"killed"|"still-running", "waited_ms": u64}`; and `host-shutdown`, one per run acted on, written after the teardown and the pushes, `{"scope": "run"|"mine"|"host", "owner": string, "forced": bool, "grace_seconds": u64, "dispatches": u32, "graceful": u32, "killed": u32, "teardown": <the word `run-stopped` already carries>, "root": string, "branches": [{"identity", "branch", "result": "pushed"|"already-on-origin"|"no-remote"|"refused", "remote": string|null, "commit": string|null, "detail": string}]}`. `not-asked` is the `--force` path. Between them a later reader can tell a host shutdown from a stop, a crash and a kill, and can tell a dispatch that ended on its own terms from one the deadline reaped.

The whole verb is a seam beside `verbs::stop`, so a program linking this crate — the browser view among them — calls it rather than reimplementing any of the above:

```rust
pub enum ShutdownScope { Run(String), Mine, Host }
pub struct ShutdownRequest { pub scope: ShutdownScope, pub session: String,
                             pub grace: Duration, pub force: bool }

pub enum DispatchEnding { Graceful, Killed, StillRunning }
pub enum Preserved { Pushed, AlreadyOnOrigin, NoRemote, Refused }

pub struct DispatchStopped { pub node: String, pub pid: u32,
                             pub interrupt: String, pub detail: String,
                             pub ended: DispatchEnding, pub waited: Duration }
pub struct BranchPreserved { pub identity: String, pub branch: String,
                             pub outcome: Preserved, pub remote: Option<String>,
                             pub commit: Option<String>, pub detail: String }
pub struct RunShutdown { pub run: String, pub owner: String, pub forced_over_owner: bool,
                         pub dispatches: Vec<DispatchStopped>,
                         pub teardown: journal::StopTeardown,
                         pub branches: Vec<BranchPreserved> }
pub struct Shutdown { pub root: PathBuf, pub scope: ShutdownScope,
                      pub grace: Duration, pub forced: bool,
                      pub runs: Vec<RunShutdown>,
                      /// Every unpublished branch on this host the shutdown did
                      /// not push, read from `onevcs::recoverable(&Scope::All)`.
                      pub not_pushed: Vec<(String, String)>,
                      /// Named when that read could not be made, so an empty list
                      /// is never read as "there are none".
                      pub not_pushed_unread: Option<String> }

pub fn shutdown(root: &Path, request: ShutdownRequest) -> Result<Shutdown>;
pub fn render_shutdown(shutdown: &Shutdown) -> String;
impl Shutdown { pub fn exit_code(&self) -> i32; }
```

**The report is the product.** `render_shutdown` writes, per run: the run, its owner, and which scope selected it; per dispatch, the node, what the interrupt was answered with, and whether it ended within the grace or was killed at the deadline — including a dispatch killed while it was inside a publication, which is named as such together with the state that leaves and the verb that resumes it, since the engine already recovers a pushed-but-unverified change; the teardown, in `stop`'s own words, including any survivor by pid; and per branch, what was pushed where, what was already on its origin, what had no origin, and what was refused and why. **A branch that was pushed is reported as on its origin *unproven***, in those words, because a preserving push skips the repository's own pre-push hook — carried by every pushed branch rather than stated once at the foot of the report. The runs root it read is named, because a run under another runs root is one this will never list. Its **last section** names, by count and by branch, every other unpublished branch still on this host that the shutdown did not push, so somebody decommissioning the machine can see them and push them by hand — a fact, never a failure, and a read that could not be made says so rather than reporting none. The exit status is `EXIT_REFUSED` when anything was killed at the deadline, when a teardown was not clean, or when a push was refused, and `EXIT_SUCCESS` otherwise: a branch already level with its origin, a branch whose identity has no origin at all, and a run with nothing live to interrupt are facts this reports at exit 0.

**`status` reads a shut-down run as one.** A run carrying a `host-shutdown` reads as ended by a host shutdown, naming when and saying `onepipeline adopt <run-id>` resumes it — never as the bare `PARKED` a run whose driver is alive and quiet reads as, which is still driven and which an operator ends with `stop` only on judging its driver wedged. `results` names, for each node that was in flight, the branch its work is on and whether that branch reached its origin.

**A retained run view refreshes from the journal suffix.** `views::RunView::refresh(&mut self) -> crate::Result<views::Refreshed>` returns `views::Refreshed { Unchanged, Appended { first: usize }, Reread }`:

- `Unchanged`: the journal and externally resolved view data are unchanged; nothing about the view changed and no journal record was parsed or folded.
- `Appended { first }`: `self.events[..first]` are exactly the events the view held before the call, unchanged; `self.events[first..]` are the records appended since, in merge order; only those records were read, parsed and folded. This applies only where externally resolved data remains compatible with suffix-only processing; otherwise the outcome is `Reread`.
- `Reread`: appended records do not all sort at or after the held records under `journal::merge_order` (the checkpoint coverage marker's condition), the journal is shorter than what the view read or its read prefix changed, or externally resolved view data — label overlay, cross-DAG resolution or landing information — changed, even without journal growth. The view re-reads the whole store as `open` does. A reader unable to establish append continuity also falls back to this outcome.

After every outcome, `self.events`, `self.state` and `self.launch` equal a fresh `RunView::open` for the journal as it now stands, including the run's label overlay, cross-DAG resolution and landing re-reads. `RunView::open` keeps its existing behavior for every caller.

**A run nothing drives reads as ended, paused, or left with work it could move — and says which to a script.** One verdict decides it, the run-end hook judge's own: the hooks and the views reach it through one function both call. A run that is not driven (`DriverLiveness::is_undriven()`) is read in this order: every node `done`, graph non-empty — ending `complete`; a recorded stop (`RunState::stop_recorded()`) — ending `stopped`; any node `ready`, `running`, `complete-but-draft` or `complete-but-held` — no ending and no pause, because the driver went while it still had work it could move; a decision outstanding (`views::decision_outstanding`, a `waiting` human action or an outstanding blocking surface) — paused; otherwise ending `failed` when a node is `failed` or `skipped`, else ending `unfinished`. A driven run has no ending and no pause. The non-stop endings are the run-end hook judge's verdict: success is `complete`, failure reason kind `nodes` is `failed`, `unfinished` is `unfinished`, and `at_stop`'s `stopped` is `stopped`.

The word `status`, `status <RUN>` and `runs` print for a run, and what `views::liveness_word` returns, is `SETTLED` for a complete run; `ENDED failed`, `ENDED unfinished` or `ENDED stopped` for an ended one; `PAUSED` for a paused, undriven one; and for anything else the `DriverLiveness` word as before — `ACTIVE`, `PARKED`, `DRIVER DEAD`, `UNDRIVEN` — so `DRIVER DEAD` is an undriven run with movable work and no stop. An `ENDED` run is given no advice naming `adopt`: its ending is its whole reading. A `PAUSED` run's advice names its decision and how to settle it — each waiting human action, completed with `attest` or retired with `drop`; an outstanding blocking surface, answered with `reply` — or `stop`, to end the run. `DRIVER DEAD` advice is unchanged, and so are `DriverLiveness` and its words, `liveness_of`, `RunView::liveness`, `watch`'s exit statuses, `unwatched` and `stop-guard`.

**`PARKED` is a live driver, and is driven.** A run reads `PARKED` when the driver its record names is not proved over on this host and its journal has been quiet past `ONEPIPELINE_PARKED_AFTER_SECONDS` (default 1800) with no decision outstanding. A quiet journal is not a stopped driver, so `DriverLiveness::is_undriven()` is true for `DriverDead` and `Undriven` only, never for `Parked`, and every reader follows from that: `adopt` refuses a `PARKED` run as it refuses an `ACTIVE` one, naming the live pid; `watch` never ends `nothing-driving` on a run going from driving to parked; and `status <RUN> --json` reports a `PARKED` run `driven: true` with `ending` and `paused` both `null`, whatever its graph holds — so a quiet driver over a graph whose every node has settled has not ended. `status` and `runs` advice under a `PARKED` run names the live driver's pid and how long the journal has been quiet, and offers `stop` for a driver the operator judges wedged; it never offers `adopt`, which would end that live work. `DRIVER DEAD`, a recorded stop, a driver proved over, and the threshold variable are unchanged.

`onepipeline status <RUN> --json` prints that reading as exactly one line, one JSON object, and exits `0`. `--json` requires a run, and the argument parser refuses it without one; an unknown run is refused the way `status <RUN>` refuses it. `schemas/run-reading.schema.json` is the authoritative statement of the document, which reads, for a run that ended over a failed node:

```json
{"schema_version": 5, "labels": {}, "group": null, "run_id": "demo-1", "public_id": "demo-1", "word": "ENDED failed", "liveness": "DRIVER DEAD", "driven": false,
 "ending": {"kind": "failed", "nodes": [{"id": "sign-off", "status": "failed", "outcome": "settled-from-evidence"}]},
 "paused": null,
 "nodes": [{"id": "build", "status": "done", "outcome": "merged", "detail": null, "provenance": {"settled": "run", "run": "demo-1"}},
           {"id": "sign-off", "status": "failed", "outcome": "settled-from-evidence", "detail": "the release notes were never signed", "provenance": {"settled": "run", "run": "demo-1"}, "changed_dependencies": ["build"]}]}
```

and lists a node held for its release, in a run that has not ended, as:

```json
{"id": "consumer", "status": "complete-but-held", "outcome": "held-for-release",
 "detail": "complete, and held unlanded: awaiting the crate release of github.com/owner/engine, kept on feat/consumer at 4f2c9e1 (pushed); it lands when that release arrives",
 "awaiting": [{"producer": "github.com/owner/engine", "target": "crate"}],
 "provenance": {"settled": "run", "run": "demo-2"}}
```

`public_id` is what the run is named by wherever the destination is not private — the run id itself where the linked `onevcs`'s public-output check passes it as metadata bound for a public destination over every private identity registered on the host, and otherwise `run-` followed by the first 12 lowercase hex digits of the SHA-256 of the run id's UTF-8 bytes — decided once at the launch and kept in its record, a record holding none reading the same derivation over its id (entry 135 of `docs/contract-divergences.md`); `word` is the word above; `liveness` the `DriverLiveness` word; `driven` is `!liveness.is_undriven()`; `ending` is `null` or `{kind: complete | failed | unfinished | stopped, nodes}`, where `nodes` is every node not `done`, in plan order, each `{id, status, outcome}` with `outcome` `null` where none was recorded — the same list a failure hook is handed, and empty for `complete`; `paused` is `null` or `{human_actions: [node id, ...], blocking_surface: bool}`; `nodes` is every node of the run's graph, in plan order, each `{id, status, outcome, detail, awaiting?}` — `status` its node-status word, `outcome` the outcome its settlement recorded and `detail` the detail of its standing settlement, each `null` where there is none, and `awaiting` — `[{producer, target}]`, one entry per release still awaited, `producer` the producer's normalized origin and `target` the release target, in the order the node's reference rows list them — present only on a `complete-but-held` or `complete-but-draft` node whose `node-settled` record carries it, and omitted on every other node; and `provenance?` and `changed_dependencies?`, which the paragraph **A node reads which of its dependencies changed** below states. `ending` and `paused` are never both non-null, and both are `null` when `driven` is true. `schema_version` is `3` from the release that added `nodes`, and `4` from the release that added `provenance` and `changed_dependencies`; a reader holding the document to its exact field set and version updates with it. The SDK surface is `onepipeline::views`, so a consumer calls it rather than restating it: `RunReading` (`Serialize`, exactly those fields), `EndingKind { Complete, Failed, Unfinished, Stopped }`, kebab-case on the wire, `Ending { kind, nodes: Vec<EndedNode> }` with `EndedNode { id, status, outcome }`, `Paused { human_actions: Vec<String>, blocking_surface: bool }`, `ReadingNode { id, status, outcome, detail, awaiting, provenance, changed_dependencies }` with `AwaitedRelease { producer, target }` and `Provenance { settled: SettledIn, run: Option<String> }`, `SettledIn { Run, Store }` kebab-case on the wire, `reading(&RunView) -> RunReading`, and `standing_word_of(&RunSummary) -> &'static str` — the word `runs` prints for that summary's row, reading the run's channel under `ONEPIPELINE_RUNS_DIR` the way `liveness_of` does. A summary and a fold of the same run give the same word.

**Every note admitted and not yet taken is read with its mode, its wait and what holds it.** *Recorded as an amendment for node `op-live-notes`, with the approved text above unedited; entry 108 of `docs/contract-divergences.md`, under* Ordered per delivery mode*, records the order it reads.* A live driver's `channel/deliveries.json` writes one `queued` entry per note it has admitted to a receiver's inbox and not yet seen taken, withdrawn, expired or answered, and every field below is optional on the wire, so an entry a driver built before them wrote reads unchanged: `index`, the note's 0-based position among its envelope's commands; `mode`, `live` or `turn-end`; `stage`, `offered` — in the receiver's conversation inbox for its running turn — or `held` — kept by the driver, unoffered, behind an earlier note to the same receiver of the same mode, or earlier in its own envelope — with `behind_envelope`, a decimal envelope id, present exactly where it is `held`; and `cannot_interrupt`, on an offered `live` note whose receiver's turn-control record (`oneagentgraph::control::Turn::Unavailable { reason }`, for the party the note addresses, the worker's for a note to both) states the turn was opened without interrupt control, carrying that reason verbatim. Such a note is not refused: it waits for the turn's end and is delivered then. `since` is when the note was admitted. `status <RUN> --json`'s `inbox` carries each entry as its `delivery` beside `waited_seconds`, the whole seconds since `since` at the moment of reading; the reading gains `answered_notes`, omitted when empty, one `{envelope, index, node, answer, undelivered?}` for each of the latest five notes answered `queued` that have left their inbox, `answer` being what that note's own record says as the human `status` prints it and `undelivered` the conversation's own reason where the note was offered, answered undelivered and carried; the reading's `schema_version` is unchanged, the additions being optional. The human `status` prints one `inbox:` line per such note — `envelope <id>'s note <index> to <node> (<mode>), admitted <since>, waiting <elapsed>[, until its deadline <deadline>] — ` then `offered to <node>'s turn, not yet taken`, `offered to <node>'s turn, which cannot be interrupted (<reason>), so it waits for that turn to end and is delivered then`, or `held in onepipeline, not yet offered, behind envelope <id>'s note to <node>` — and a `note:` line for each `answered_notes` entry. A note's `note-delivered` operation gains `offer`, the id of the offer its `note-admitted` named, which the `turn-interrupted` or `note-withdrawn` answering it names too, so the journal says which turn took it; it is present wherever the note was offered and its conversation answered, and absent otherwise. A note offered and answered undelivered, and carried to the node's next dispatch, has its `note-delivered` operation carry `undelivered`, the conversation's own reason, beside `reason` naming the same; one such an answer leaves nowhere to go is refused, its refusal carrying that reason. `answered_notes`' `undelivered` is read from the operation's. A `cancel` of a node whose note a turn has already taken, the delivery not yet recorded, leaves that note's record to its delivery, which records it delivered; the cancel answers `refused` only a note it took back from the conversation, or one never offered.

**A read command names a run by its run id or by its recorded public id.** *Recorded as an amendment for onepipeline#1659, so a host hands back the public id the engine gave it rather than resolving it again, with the approved text above unedited.* Every read command whose `<RUN>` names one run — `status`, `telemetry` (with `--breakdown` and with `--changes`), `results`, `transcript`, `agents`, `monitor` and `watch` — accepts either the run's id or the `public_id` its launch recorded. A run directory of exactly that name wins, even where the name is also another run's recorded public id; otherwise the name is looked up as a recorded public id the way a store claim's run is, so it finds a run only through a `launch.json` its own directory holds, naming that directory as its run and recording a public id its launch could have decided. A run found by its public id is read exactly as it is by its run id: every document and text view is the same, `run_id` included, so nothing is shown that its run id would not show and nothing is redacted that it would not. A path-like name is still refused as not a run id, and a name that is neither a run nor a recorded public id as no such run, each exiting `2` with the message it always had.

**The post-launch verbs are the SDK, and the CLI is argument parsing over them.** `onepipeline::verbs` carries one typed function per post-launch verb, each with a public renderer beside it that produces exactly the text the binary prints, and every post-launch arm of the binary is parse → call → render → exit code over that call and nothing else: a post-launch behaviour the binary has and the SDK lacks is a defect, and `tests/parity.rs` drives the compiled binary and the call over one recorded run and holds stdout and exit code byte for byte. The functions, with the type each answers: `runs(root, session, mine) -> Projects` rendered by `render_runs(&Projects, Grouping::Grouped | Grouping::Flat, session)`; `status(root, Option<&str>) -> Status` — `Status::Run(RunStatus)` is the detail of the run named, read off its checkpoint and the records appended past it, so `RunStatus.view` holds the run's whole state and no event of its history, and `Status::Listing(Projects)` the bounded listing, which never folds — rendered by `render_status`, which neither asks for nor prints the host's provider report; `Status::render_without_providers` renders the same text and `Status::render_with_providers` asks for the report and prints its `providers:` line, as the binary's `status [RUN] [--providers] [--no-providers] [--json]` does, naming both flags being refused; `host(root) -> Host` and `render_host`; `goals(root, Option<&str>) -> Goals` — the survey with, given no run, the grouping — and `render_goals`; `results(&RunPaths) -> Results` and `render_results`; `transcript(&RunPaths, Option<&str>) -> Transcript`, refusing an unknown node, and `render_transcript`; `telemetry(root, Option<&str>) -> Vec<RunTelemetry>` through the public `telemetry::of_run` (the fold over a view the caller holds), with `render_telemetry` and `render_telemetry_breakdown`; `change_telemetry(root, &str) -> ChangeTelemetry`, read on the CLI as `telemetry RUN --changes`, through the same fold as `telemetry::changes_of_run`, with `render_change_telemetry(&ChangeTelemetry, json: bool)` — the one line per change, or the document as one JSON line; `monitor(&RunPaths, &EventFilter, cursor) -> Monitored { view, events, cursor }` and `render_monitor`; `next(&RunPaths, &EventFilter) -> Next { status, surface, events }` — it claims, journals `planner-surfaced` and resets the check-in clock exactly as the verb does — and `render_next`; `channel(&RunPaths) -> ChannelQueue { surfaces, waiting, held, replies, commands, outcomes }` with `pending()`, `abandoned()` and `answered()`, read on the CLI as `channel queue RUN`, rendered by `render_channel`, over the channel's own record types `channel::{Surface, QueuedReply, QueuedCommands, CommandOutcome, CommandResult, CommandVerdict}`; `watch(&RunPaths, &WatchRequest { filter, timeout, tick, cursor, until }, sink) -> WatchOutcome { ending, cursor }`, where the sink is `&mut dyn FnMut(WatchFrame<'_>) -> Result<()>` and a `WatchFrame` — an `Event`, a `Tick`, or the `Ended` condition, each carrying the `RunView` it was decided from — is rendered by `render_watch_frame` into `WatchLines { human, machine }`; the sink's error ends the wait, which is a caller's way to end one early; the call registers the calling process as the run's watcher for the length of the wait; a `WatchEnding` is `Settled`, `NothingDriving`, `SurfaceWaiting`, `Elapsed`, `NodeSettled(node)` or `RunChanged`, exiting `0`, `3`, `4`, `5`, `6` and `7`, and an empty `until` is the default set, `surface` and `node-settled`; `unwatched(root, session) -> Unwatched { reported, unresolved }` and `render_unwatched`; `unpublished(&UnpublishedRequest) -> Unpublished` and `render_unpublished`, and `acknowledge_unpublished(&AcknowledgeRequest, Option<PathBuf>) -> UnpublishedAcknowledged` — the acknowledgement recorded, then the session listing read after it, `graph` the drafting graph its landing commands name — and `render_unpublished_acknowledged`, the verb entry 120 of `docs/contract-divergences.md` states; `discard_unpublished(&DiscardRequest) -> UnpublishedDiscarded { project, dry_run, branches, unresolved }`, each branch an `UnpublishedDiscardedBranch { identity, branch, run, outcome }` whose `DiscardOutcome` is `Discarded`, `WouldDiscard`, `Kept(refusal)` or `WouldKeep(refusal)`, rendered one line per branch by its `render` and exiting by its `exit_code`, the verb *Discarding a project's preserved branches* states; `reply(&RunPaths, Option<&Correlation>, envelope_json) -> Receipt { outcome: ReplyOutcome, advice }`, over the envelope's **bytes**, parsed and validated through the whole submission path — the declared author and its grants, the completion grant, the node validator and the envelope reviewer with its bar, a local apply when nothing drives the run and the durable queue with the reply timeout otherwise — with `render_receipt` printing the object entry 64 of `docs/contract-divergences.md` states and `advice` process-local, off the wire, for an embedder to show; `reply_as(&RunPaths, Option<&Correlation>, envelope_json, Provenance) -> Receipt`, `reply` recording the envelope as `Provenance`'s words — `reply RUN --as manager|user` on the CLI — and refusing, with nothing queued, an envelope that states the other provenance itself; `attest(&RunPaths, reference) -> Receipt`; `surface(&RunPaths, SurfaceKind, message) -> Surfaced` and `render_surfaced`; `decline_ruling(&RunPaths, ruling, reason) -> Surfaced`, rendered by `render_surfaced`, the verb the paragraph on rulings states; `stop(&RunPaths, StopRequest { session, force }) -> Stopped { run, owner, forced, teardown: StopTeardown, clean }` — the session passed in, never read from the environment inside; a run another session owns refused with `Error::NotOwned` unless forced; a teardown that was not clean answered with `refusal()` rather than a stop — and `render_stopped`; `shutdown(&Path, ShutdownRequest { scope, session, grace, force }) -> Result<Shutdown>` — the whole of the host-shutdown verb, the scope and the session passed in the way `stop`'s are, answering the `Shutdown` the shutdown paragraph above spells field by field — and `render_shutdown`; `adopt(&RunPaths, Adopt::Attached | Adopt::Detached(Retain { program, args })) -> Adopted::Attached { run, settlement: Settlement } | Adopted::Detached { run, pid }` — attached drives in-process as the verb does; detached validates and displaces as the verb does, then spawns `program args…` exactly as stated in a process group of its own, stdin null and stdout and stderr on the run's driver log, and returns once the driver has claimed the run — and `render_adopted`; `agents(&RunPaths, AgentScope) -> Agents` and `project_agents(root, project) -> Agents` with `render_agents`, the read the run-history paragraph above states; and `drive_run(&RunPaths, Retained::Driving | Retained::Adopting) -> i32`, the public body of the hidden `drive-run` verb, so an embedding binary can carry a hidden driver verb of its own and be its own detached driver — whoever carries it calls `agentgraph::speaks_this_cli` first, as `run` does; the binary passes `current_exe` with `["drive-run", RUN, "--adopt"]`. Beside them, `views::liveness_of(&RunSummary) -> DriverLiveness` is the listing's own liveness reading over the bounded document, and `views::plan_of(&RunPaths) -> Plan` the loader over `RunPaths::plan()`. The `template` verbs (C8), which need no run, are `template_list(&TemplateOptions) -> Result<TemplateList>`, `template_resolve(&str, &TemplateOptions) -> Result<ResolvedTemplate>` and `template_check(&str, &TemplateOptions, &TemplateCheck) -> Result<TemplateChecked>`, rendered by `render_template_list(&TemplateList, bool) -> Result<String>`, `render_template_resolved(&ResolvedTemplate, bool) -> Result<String>` and `render_template_checked(&TemplateChecked) -> String`; a refusal is the `Error` they return, exiting `2`. Exit codes do not move: each result carries its outcome and answers the code through `exit_code`, and the binary prints that.

**Runs are grouped by their effective project group, and that is the default shape of a listing.** `RunSummary` carries `name` — the plan's name, `onepipeline.name` or else the project's own title, read off the run's `plan.json` — from summary schema 6, and `views::Projects { root, groups: Vec<ProjectGroup>, skipped }` with `ProjectGroup { project: Option<String>, name: Option<String>, last_write_at: Option<u64>, runs: Vec<RunSummary> }` is the bounded listing grouped by effective `RunSummary.group`, built by `Projects::of(&Listing)`: groups ordered by the group's newest `last_write_at` first, then by project id, so the order is total; runs inside a group in the `Listing`'s own order; and the runs whose effective group is null in one ordinary group with `project: None, name: None`, rendered `(no project)` and ordered by its own recency — never hidden, never last by rule. The group name is the name of the newest launched run from that project or a copy whose origin names it, else the group's native id. Explicitly grouped runs launched from unrelated projects cannot name it. `Projects::flat()` is the ungrouped list. `onepipeline runs` renders the grouped listing — a header line per group, opened by `views::GROUP_HEADER` and naming the project id and its name, with the run lines beneath it byte for byte as the flat listing renders them — and `runs --flat` the flat list by run id; `status` given no run and `goals` given no run render the same grouping.

**A run's first screen has a selective read, and the crate's own declarations state it.** `onepipeline::journal` publishes `merge_order` and `read_selected(&Path, &Selection) -> SelectedRecords`, which merges every line of a journal in that order and builds only what its `Selection` keeps, every line it does not keep read only for its merge fields, its node label and whether its artifacts are empty and never parsed, so each kept record is exactly the record a complete read returns for that line and sits at the place that read gives it wherever every discarded line is one the complete read holds; `RunView::over_selected(&RunPaths, Vec<Envelope>)` folds a view over those records whose node statuses, reasons, awaits, result and summary equal `RunView::open`'s and which `refresh` keeps current, resolving only cross-run edges a consumer that has not settled still waits on, as a status read's view does: a settled consumer's status no longer reads its edge. The field order every writer serializes an envelope in, which that read rests on, and what each selection keeps are stated by that rustdoc and nowhere else; `tests/contract.rs` holds the signatures and `tests/run_reads.rs` the answers.

**Every record's head, and whole records by handle, are two reads with no knob.** `onepipeline::journal` publishes `RecordHead` — one record without its payload: its `ts`, `stream`, `seq`, `source`, `kind`, `phase` and `labels` at `Envelope`'s types for those names, `evidence` (whether its `artifacts` are not empty), `place` (its place in the merged store, `None` for a repeated `(stream, seq)`) and `handle` — the opaque `RecordHandle` (its line's byte offset and length and the record's `(stream, seq)`, valid for as long as the journal is only appended to), and `fetch(&Path, &[RecordHandle]) -> Result<Vec<Envelope>>`, which returns in the order named each record equal to the complete read's at that place, payload and artifacts included, and answers `Error::RecordMoved` — never a record of another `(stream, seq)` — where the line at a handle is not a record of its `(stream, seq)`. `onepipeline::views` publishes `RunView::heads(&RunPaths) -> Result<RunHeads>`, whose `RunHeads { view, heads, store_len, last_seq }` holds a head for every record of the journal in merged order, repeats included, each equal to the complete read's record at its place in every field it carries, and a `view` whose `events` is empty and whose every node status, reason, awaits and result, summary, `last_seq` and per-node event tally, which counts every record, equal `RunView::open`'s; its `refresh` folds what is appended after the read and appends those records whole. A line that cannot be read as a head is parsed whole and then headed; a line the complete read holds as no record has no head, except a line in the writers' form whose middle a complete reader refuses, which is headed by its opening, as the selective read merges a line it discards, since knowing the complete reader refuses it would mean parsing the payload this read exists not to parse, so its place and the places after it can differ from the complete read's and `fetch` answers `RecordMoved` for it. Neither read takes a kind, a count or anything else that decides which payloads are parsed, and neither returns a record with its payload emptied: which kinds' payloads the heads read's fold leaves unparsed is stated by the rustdoc on `RunView::heads` and nowhere else; `tests/contract.rs` holds the signatures and `tests/run_reads.rs` the answers.

**Retention and resolution are one published promise**, so a consumer writes a report through the same path it reads one back from rather than restating a name it observed. `views::RunPaths` is the nameable type — the run id `run` and the run's own directory `dir`, minted by `RunPaths::new(RUN)` under the runs root this process reads or by `RunPaths::under(ROOT, RUN)` under an explicit one; `reports_dir()` is the run's own storage, and `report_for(STREAM, SEQ)` is where this run's copy of one relayed settlement's report is kept: `reports/<sanitised stream>-<seq>.json`. The **artifact id names the stream but not the seq**, so the file is derivable from the envelope the artifact was recorded on and never from the id alone. The stream is written as a single sanitised segment, and **the sanitiser is not public**: a report path is obtained by calling `report_for` and in no other way, so the writer and every reader share one implementation instead of two that happen to agree. Those six, and `oneharness_sessions()` — the run's pointer file, `oneharness-sessions.jsonl` under `dir`, as the run-history paragraph states it — are what the type promises; nothing else on it is contracted. `report::retain(&RunPaths, &Envelope)` is the **writer**, published with the precondition it has always been called under: **the caller holds the producing process's authority for the path the envelope names** — it is being ingested from the stdout of a process the caller started, before that line exists anywhere a stranger could have written it, which is the one moment the named path carries the producer's authority rather than the journal's. Publishing it does not widen that, and every refusal it makes it goes on making, out loud and without following: an envelope that is not `agentgraph` / `report::MEMBER_SETTLED`, a `report::REPORT_PATH` whose base name is not `report::ACCEPTED_REPORT_FILE`, anything that is not a plain file — a symlink is the case this exists for, naming one file and delivering another — and anything past `report::MAX_REPORT_BYTES`. `ACCEPTED_REPORT_FILE` is this crate's own re-export of the producing library's report file name, so a consumer proving this path needs no `oneagentgraph` dependency of its own. `onepipeline::VERSION` is this crate's own package version: a host that pins this engine and separately pins a reader of the run store it writes has nothing else to prove the two are the same release.

Shipped content: example personas — an observer (at `personas/orchestrator.yaml`, the shipped file the orchestrator persona was rewritten into), `check-in`, `pr-author`; the example dag-scope agent-graph config, `graphs/dag-scope.yaml`; a default node-scope config (worker+judge); an example plan store, `examples/plan-store/`, holding one project per example plan. The files under `graphs/` and `personas/` are **examples a host may copy**: the engine reads none of them at runtime and names no member or author they declare — a launch names its own observer graph by REF, and that graph's own `schedule` and the launch's bus configuration are what the engine acts on. The shipped observer persona reads the detailed stream, compares activity against the run's goal, each node's task prose, and the graph definition, surfaces issues, opportunities, and anomalies non-blocking, self-applies clearly intent-preserving fixes as attributed live edits within the grants its bus configuration gives it, escalates ambiguity rather than acting on it, and never authors target-project content. pr-author composition: the drafting dispatch runs under the shipped `pr-author` persona, and a plan node or step may not claim that name — the persona is what tells that dispatch from a node's own, which are composed differently, and a node claiming it would silently lose the overrides its dispatch carries. Where a lifecycle node carries no `body` and the launch named a `--pr-author-graph`, one post-verification dispatch runs that graph once — after the branch is verified and before the change request is published, in the node's **own** worktree, which is where the diff is, and carrying none of the node's own turn budget. Its task is the opening sentence, the node's rendered task, the change request the session already holds where it holds one — a draft the worker opened, or one an earlier attempt of the node opened — and how to read the worker's transcript. The body it drafted is `results[].structured.body` of the result that ran, read out of the copy **this run retained** and never by following the `report_path` a producer named. Where the session holds no change request, the change request opens with that body; where it holds one, the body is written onto it as its description under the node's `title`, and the same publication lifts the draft and lands under the resolved policy. A drafting dispatch that does not start, fails, is cancelled, or answers with nothing the schema accepted leaves the publication untouched: the change request opens with no body and the node settles on its publication as before — and a change request the session already held keeps the description the worker left, said on the settlement. Drafting is never on the publication path. **It is never silent either.** Where a drafting dispatch was configured and attempted and produced no body, the run records `body-not-drafted` against the node, carrying `ending` — `dispatch-failed` for one that could not be run or ran without succeeding (a failed turn and a cancelled one both land there, because they differ in nothing a publication carrying no body either way can act on), `schema-refused` for one whose every answer the schema it was validated against rejected, and `no-body` for one that answered inside that schema and put nothing in it — and `detail`, which the node's own settlement carries too — after the publication's own reason where that failed as well, because the publication is what settled the node — so `results` shows the ending without a reader opening the store. Nothing is emitted for the two endings that are not failures: a launch that named no pr-author graph, and a node that carried its own `body`, both spend no dispatch. The three are kept apart because they take three different fixes, and a run that had just wired a drafter could tell none of them from a launch that had wired none.


**Guards.** *Recorded as an amendment on the user's approval of the design document of plan `node-guard-not-needed-2026-11-17` — the `design-approval` attestation `just approve-design` records on that plan — whose design document is board issue `nickderobertis/ai-orchestrator#2594`, with the approved text above unedited; entry 160 of `docs/contract-divergences.md` records what this build decided beyond it.* A node may carry `guard: [argv...]` — a program and its arguments, run with **no shell** — and an optional `guard_timeout_seconds` (a positive whole number; absent is 300 seconds). Both are optional fields of `onepipeline::plan::Node` (`guard: Option<Vec<String>>`, `guard_timeout_seconds: Option<NonZeroU64>`), omitted when absent, so a node without them serialises byte for byte as before; in a store they are the reserved metadata keys `onepipeline.guard` (a JSON array of strings) and `onepipeline.guard_timeout_seconds`. A guard applies to an agent node, direct or lifecycle, to a `kind: command` node and to a `kind: human` node. The loader refuses, naming the node and the field, at `plan check`, at launch (`start` exits 2 and creates no run directory) and on every live edit (the whole reply refused, exit 2, nothing of it applied), through the one node check every plan and every edited graph crosses: an empty `guard` or one whose program is blank; `guard` on a step; `guard` beside `expects_no_diff: true`; and `guard_timeout_seconds` without a `guard`, or not a positive whole number (zero, negative or fractional). When a guarded node first becomes actionable — ready, or, for a human node, about to be recorded `waiting` — the engine starts its guard **instead of** whatever it would have started: from the launch directory, with exactly the environment a command node gets (the driver's environment plus `ONEPIPELINE_RUN_ID`, `ONEPIPELINE_NODE_ID`, `ONEPIPELINE_RUN_ROOT` and `ONEPIPELINE_PLAN`, and `ONEPIPELINE_FLOW` and `ONEPIPELINE_LAUNCHER_SESSION` where the run belongs to a flow), its stdout and stderr appended to `<run>/guards/<node>.log`. It runs asynchronously, as a command does: the driver keeps reconciling while it runs, it is counted against the plan's `concurrency`, and the node reads `running`; a `cancel`, `drop` or `retry` that reaches it stops its process tree exactly as one stops a command, and the node settles `cancelled`. Exit **0** is `needed`: the node proceeds exactly as an unguarded node would from that point — dispatched, run as a command, or recorded `waiting` with its human item raised — and the guard is not run again for that attempt. Exit **3** is `not-needed`: the node settles `done` with outcome `not-needed` and no landing, with no dispatch, session, worktree, branch, agent or human item, its detail at most the last 2048 bytes of the guard's stderr, trimmed, and absent where that is empty. Any other exit, a guard that cannot be started, or its deadline passing (its process tree stopped) is `failed`, with outcome `guard-failed`, its detail the exit status, `the guard could not be started: …` or `the guard timed out after N s`, followed by the stderr tail in the shape a failed command's detail takes; a broken guard is never read as not needed. It is journalled `guard-started` (`guard`, `log`, `timeout_seconds` — the record that makes the node `running`) and `guard-evaluated` (`verdict`: `needed`, `not-needed` or `failed`; `ending`: `exited`, `timed-out`, `cancelled` or `not-started`; `exit_code` where it exited with one; `duration_ms`), the latter before any settlement or dispatch its verdict leads to. **`adopt` never runs again a guard whose `guard-evaluated` is journalled for the node's current attempt; a guard that started and has no `guard-evaluated` — its driver died — is run again from the start**, so a guard must be safe to repeat, as a command is; `requeue` and `retry` start a new attempt, which evaluates the guard again. A `not-needed` node is `done` everywhere a run's state is decided: its dependents become eligible, a run whose other nodes are done settles `complete` and fires its success hook, a cross-DAG `run:<id>#<node>` reference to it is satisfied, and the store write-back writes it like any settlement. `results` and `status` print it as `done (not-needed): <detail>`, and as `done (not-needed)` where it has no detail; a `guard-failed` node is printed as any failed node is; `results --json` carries both outcomes and their `detail` at `schema_version` 4. Journal kinds `guard-started` and `guard-evaluated` are in `PIPELINE_KINDS`, and `schemas/events.json` is at bundle version `2.4.0`. A node without a guard, and every plan, launch record, journal, results document and checkpoint written before guards existed, reads and runs exactly as before; `Skipped` still means a failed dependency made execution unsafe, and `expects_no_diff` is unchanged.

The amendment, as a plan node and the run's records state it:

```json
{
  "guards": {
    "guarded_node": {"id": "finalize", "persona": "planner", "task": "## What\nFinalize the plan from its spikes.\n\n## Acceptance criteria\n- The plan carries every spike's answer.", "guard": ["./scripts/has-spikes.sh", "--plan", "release-notes"], "guard_timeout_seconds": 60, "deps": ["spikes"]},
    "metadata_keys": ["onepipeline.guard", "onepipeline.guard_timeout_seconds"],
    "default_timeout_seconds": 300,
    "kinds": ["agent", "command", "human"],
    "environment": ["ONEPIPELINE_RUN_ID", "ONEPIPELINE_NODE_ID", "ONEPIPELINE_RUN_ROOT", "ONEPIPELINE_PLAN", "ONEPIPELINE_FLOW", "ONEPIPELINE_LAUNCHER_SESSION"],
    "log": "<run>/guards/<node>.log",
    "exits": {"needed": 0, "not_needed": 3},
    "outcomes": {"not_needed": "not-needed", "failed": "guard-failed"},
    "verdicts": ["needed", "not-needed", "failed"],
    "endings": ["exited", "timed-out", "cancelled", "not-started"],
    "journal_kinds": ["guard-started", "guard-evaluated"],
    "detail_tail_bytes": 2048,
    "rendered": {"with_detail": "done (not-needed): <detail>", "without_detail": "done (not-needed)"},
    "results_schema_version": 4,
    "events_bundle_version": "2.4.0"
  }
}
```

**Refused edits are attributed events.** *Recorded as an amendment on the ruling of the manager of node `engine-refusal-summary`, whose task states this surface for the read API's `ui-cursor-focus-refusals` node to build against, with the approved text above unedited; entry 162 of `docs/contract-divergences.md` records what this build decided beyond it.* Every addition is optional on its payload, so a record written before it still validates and every reader reads it as before; `schemas/events.json` is at bundle version `2.6.0` and states all six fields. **The plan-edit hook's two streams:** exit 1 refuses; the first non-empty line it writes on **stdout** — read up to 4 KiB, as its stderr is read up to its 64 KiB — is the refusal's one-line summary; its **stderr** is the refusal's full reason. **`edit-rejected`** gains `summary`, a string, present, non-empty and on one line on every `edit-rejected` this build writes, at most 200 characters, cut on a character boundary with `…` where it is longer. A refusal the engine decides itself — an ungranted op, an unknown node, an invalid command and the like — takes its error's own text on one line, without the `refused: ` prefix `reason` carries. A hook that refuses gives `<op> of node '<id>': <line>`, `<line>` the first non-empty line of its stdout, or where it wrote none the first non-empty line of its stderr, or where it wrote nothing at all the existing words `it refused and said nothing on stderr`; a hook that could not judge gives `<op> of node '<id>': the plan-edit hook could not judge it`. `reason` is unchanged, the hook's stderr included, and keeps its bound. It gains `full_reason`, the id of an artifact among the record's own `artifacts` holding the complete refusal as a JSON string, every line kept: everything a refusing hook wrote on stderr up to that 64 KiB, and otherwise the refusal's error text; and `full_reason_truncated`, a boolean true only where the hook wrote more on stderr than that bound. Both are present on every `edit-rejected` this build writes. It gains `node`, the id of the node the refused command names, whether or not the run's graph holds it, and the record is labelled with that node as a node's own records are, so a node-scoped read of the journal returns it; it is absent where the command names no node. **`planner-surface-queued`** gains `rejection`, `{"stream": string, "seq": integer}`, present only on the record of the `edit-rejected` surface a refused edit raises and naming the `edit-rejected` record it was raised for; every other surface record omits it. The surface's text, kind, source and blocking, the channel's surface (`agent.planner-surface@1`) and every other record are unchanged.

The amendment, as a hook's refusal and the records it leaves state it:

```json
{
  "refusal_records": {
    "plan_edit_hook_streams": {"summary": "stdout", "full_reason": "stderr"},
    "read_bounds_bytes": {"stdout": 4096, "stderr": 65536},
    "summary_max_chars": 200,
    "summary_ellipsis": "…",
    "hook_summary": "<op> of node '<id>': <line>",
    "said_nothing": "it refused and said nothing on stderr",
    "unjudged_summary": "<op> of node '<id>': the plan-edit hook could not judge it",
    "edit_rejected_fields": ["summary", "full_reason", "full_reason_truncated", "node"],
    "surface_field": "rejection",
    "surface_rejection": {"stream": "host-4242", "seq": 17},
    "events_bundle_version": "2.6.0"
  }
}
```

**Continuing a project from its store, and `--redo`.** *Recorded as an amendment on the ruling of the planner who owns this contract, for the host task `spike-reruns`; entry 119 of `docs/contract-divergences.md` states the store keys continuation reads.* Without `--fresh`, `start` **continues** the project from its store: a lineage whose `onepipeline.settlement` is `done` is journalled as `continued` and not dispatched, and a node that left a branch — settled `failed`, `cancelled` or `parked`, or dispatched with no settlement since — is **pinned** to that branch, so its next dispatch continues it and the branch template renders nothing for it. `--fresh` runs the project afresh, refused while a lifecycle node's settlement holds a change request nothing has landed. `start --redo NODE`, repeatable, names a node id of the loaded plan to dispatch again although its lineage settled `done`: the launch does not journal that settlement as `continued`, and pins the node to the branch the settlement records exactly as it pins a node that settled `failed`, `cancelled` or `parked`, so its next dispatch continues that branch and the branch template renders nothing for it; its new settlement replaces the stored one through the ordinary write-back. It changes nothing for a node it does not name: a dependent of a named node that settled `done` is still continued, and one that has not waits on the named node as any dependent waits. A `--redo` is refused — exit 2, `--redo refused:`, naming the node, before any run directory exists — when the node is not a node of the plan; when its lineage holds no settlement, or one that is not `done`; when that settlement records no branch; when it records the work landed, since redoing landed work would be a new change rather than a continuation; and, naming `--fresh`, beside `--fresh`, which already dispatches every node. The launch record keeps the named nodes, sorted, as `redo` — omitted when empty — and `adopt` resumes the run from its journal, so a named node whose new settlement exists is not dispatched again. Any claim on the project refuses a launch, with or without `--redo`, unless it is told `--take-over`; a run releases its claim when it closes out or is stopped, so a project whose last run has ended is launched again without `--take-over`.

**What the write-back owns on the store.** `onepipeline plan writeback-keys [--json]` prints every plan-store metadata key the engine's write-back writes and no plan authors, so a host that digests or copies plan records can leave them out without restating the engine's vocabulary. With `--json` it prints one object, `{"task": [<key>...], "project": [<key>...]}`, each array sorted and duplicate-free: `task` is every projection-only task key — `onepipeline.settlement`, `onepipeline.projected_status`, `onepipeline.node`, `onepipeline.supersedes`, `onepipeline.rework`, `onepipeline.landing`, `onepipeline.landing_commit`, `onepipeline.change_url`, `onepipeline.landing_evidence`, `onepipeline.dispatch`, `onepipeline.inputs`, `onepipeline.withdrawal` — and `onepipeline.<field>` for each node field only a live edit sets, which the write-back renders onto a task: `amendment`, `context`, `parked`, `resume` and `branch`; `project` is `onepipeline.driver` and `onepipeline.publishing`. Without `--json` it prints one `<scope> <key>` line per key, the `task` keys first. It reads nothing and writes nothing, and exits 0.

**The plan-edit hook judges a stored record beside its plan, and reviews a plan before launch.** *Recorded as an amendment for the engine change request that moves plan review into the engine's hook; entry 172 of `docs/contract-divergences.md` records what this build decided beyond it.* Every document the plan-edit hook reads gains two fields, live edits' included, and every field it had keeps its meaning: `schema_version` stays `1`. **`record`** is the stored record under judgment, `{"kind": "task"|"project", "id": "<qualified record id>"}` — for a live edit, the task carrying the edited node, and `null` for a node the store holds no task for yet, as an `add`'s. **`context`** is the plan as loaded, `{"project": {"id", "title", "body", "metadata"}, "tasks": [{"id", "node", "repo", "title", "body", "status", "depends_on", "metadata", "amendment"}, ...], "edges": [{"from", "to"}, ...]}`: `body` is the record's stored content; `tasks` holds every task the plan's load keeps by its status category — `status: "open"`, or `"done"` for one in the done category — and leaves out every task in the cancelled category, a withdrawn one included; `node` is a task's `onepipeline.id`; `repo` is that task's node `repo` exactly as the plan composes it at rest — the value a document's `node.repo` holds when that task is the record under judgment: a hosted repository's normalized identity, `host/owner/name`, or the local checkout `onepipeline.repo` names — and `null` for a task naming no repository, a direct or `kind: human` node (*added additively for node `op-context-task-repo`, `schema_version` still `1`; entry 173 of `docs/contract-divergences.md` records it*); `depends_on` and `edges` are the store's own dependency edges between those tasks, an edge running from the dependency to its dependent; every `metadata` is the record's metadata less each key `onepipeline plan writeback-keys` names and less `onetaskgraph.attestations`; and `amendment` is the task's own `onepipeline.amendment` text, or `null`. For a live edit `context` is the plan as the store holds it at the moment of the edit, read from the store the launch directory configures, and a store read that fails leaves the edit not judged, as a hook that cannot judge does. **`replaces`** is written on a `retry`'s document alone: the id of the node the retry replaces, and that document's `context` leaves that node's task out — with every edge to or from it and every `depends_on` entry naming it, as a withdrawn task's are left out — so a hook judging the replacement beside the plan does not read the task it supersedes as another open task of the plan; every other task is listed as before, and an `add`'s, `requeue`'s, `amend`'s and `review`'s document carries no `replaces` and is unchanged (*added additively for node `op-retry-hook-names-replaced`, `schema_version` still `1`; entry 175 of `docs/contract-divergences.md` records it*). **`onepipeline plan review <SOURCE:PROJECT> --kind <KIND> --bar <LABEL> --by <LABEL> [--launch-config <FILE>] [--plan-edit-hook <PATH>] [--json]`** reads the plan with the loader `plan check` runs, resolves the hook as `start` does — `--plan-edit-hook` replacing the launch config's `plan_edit_hook` — and, naming none, exits 2 naming the missing key. It asks the linked `onetaskgraph` which open tasks — status category neither done nor cancelled — hold no `<KIND>` attestation that checks `valid` under the bar (the set `onetaskgraph project attestation check <PROJECT> --kind <KIND> --tasks --bar <LABEL> --not-status done --not-status cancelled --state void --state absent` names, in its order) and offers each in turn under `op: "review"`, with `run: null`, the task's node as the plan holds it at rest, and `task` the task's stored title and content — then the project, with `node: null` and the project's title and content, when no task was refused and the project's own attestation is not valid. Each is offered under the same timeout, streams and exit reading as a live edit. Exit 0 records the attestation through the linked engine's `attest` — kind `<KIND>`, by `--by`, bar `--bar` — leaving out of its digest every key `plan writeback-keys` names in either list, so a run's later write-back never voids it; exit 1 is a refusal, recording nothing, and the next task is offered; anything else leaves the record unjudged, and nothing more is offered. A refused or unjudged record leaves the project unoffered. It prints one line per record — `attested <id>`, `refused <id>: <summary>` with the hook's stderr under it on the verb's stderr, `unjudged <id>: the plan-edit hook could not judge it (<why>)`, `not offered <id>: <why>` — then `reviewed <N> records of <project>; <M> already held a valid <KIND> attestation under the bar` (`record` where `<N>` is 1), `<N>` counting the records offered; `--json` prints one object, `{"project", "kind", "bar", "records": [{"id", "record": "task"|"project", "outcome": "attested"|"refused"|"unjudged"|"not-offered", "summary", "full_reason"}], "already_valid", "accepted"}`. It exits **0** when every open record holds a valid attestation, **1** when a record was refused and none unjudged, and **2** when the plan could not be read, no hook is declared, a record was unjudged, or an attestation could not be recorded. In the library `onepipeline::filter` declares `PLAN_EDIT_HOOK_OPS`, `PLAN_EDIT_HOOK_REVIEW_OPS` and `plan_edit_hook_document_fields()`, every field a document can carry at every level, serialized from the types a hook is handed.

**A plan's outputs beyond its tasks are registered once, read once, and reviewed with the plan.** *Recorded as amendments to C4 and C8 above and to the plan review entry before this one, on manager ruling `a6` of the plan `plans:I_kwDOTXCWqs8AAAABnyFp8w`, whose node `plan-outputs` states them, and on that node's manager rulings `c3.0` and `a3`, which put an approval a hosted document holds as a comment in the read and made `--kind` repeatable; entry 187 of `docs/contract-divergences.md` records what this build decided beyond them.* A plan's non-task outputs — its design document, its spike brief and reports, and any document a host adds later — are documents the linked `onetaskgraph` files under the plan's project, each stamped by its rendering with `onetaskgraph.template.template = "onepipeline:<name>"`. Nothing stores a list of them, and the engine never learns what any one is: it treats every registered output alike, and the host decides how to judge one.

1. **Registration.** A `templates.yaml` entry takes one optional key, `plan_output: <bool>`, default `false`; `onepipeline_templates` stays `1`. It is admitted only on a role-`document` name: `plan_output: true` on a role-`task` or role-`project` name is refused when the registry loads, naming the template and saying `plan_output is only for role document`. `template list --json` entries gain `"plan_output": <bool>` for every name, and the human listing marks a plan-output name `(plan output)` after its role. `ListedTemplate` gains `plan_output` and is `#[non_exhaustive]`.
2. **What a plan's outputs are.** The outputs of project `P` are exactly the documents the linked `onetaskgraph` files under `P` whose `onetaskgraph.template.template` is `onepipeline:<name>` for a registered name carrying `plan_output: true`, ordered by ascending qualified document id. A document rendered from another template, or carrying no provenance, is not an output. A host naming no template root registers no outputs, and the store is not asked.
3. **The read.** `onepipeline plan outputs <SOURCE:PROJECT> [--template-root DIR] [--kind <KIND>... --bar <LABEL>] [--json]`, the root resolved by the rungs the `template` verbs use (`--template-root`, then `ONEPIPELINE_TEMPLATE_ROOT`). `--json` prints `{"project": "<qualified project id>", "outputs": [{"id": "<qualified document id>", "title": "<title>", "template": "<registered name>", "description": "<the registration's description>", "template_digest": "sha256:<hex>", "url": "<url>" | null, "path": "<path>" | null, "attestations": [{"kind": "<kind>", "by": "<label>", "at": "<RFC 3339>", "state": "valid" | "void", "reason": "<why void>" | null}]}]}`. `template_digest` is the digest `onepipeline template resolve <name> --json` states from the same root and working directory; `url` and `path` are the store's location of the document; `attestations` is every attestation recorded on the document, in kind order, each `state` as `onetaskgraph document attestation check <id> --kind <kind>` answers it with no bar — an approval a hosted document holds as a comment included, as that check reads it — `reason` `content-moved` when the document is no longer the content it cleared. A review attestation `plan review` recorded on an output (rule 6) whose plan digest is not the plan's current one answers `"state": "void"`, `"reason": "plan-changed"`, whatever the store's own check answers. `--kind <KIND> --bar <LABEL>`, given together or not at all and `--kind` repeatable, checks each named kind's attestation of every output under the bar — a review rule 6 recorded as the bar binds it to the plan's current digest, any other record under the bar as recorded — answering `void` with `bar-moved` when the bar differs and `plan-changed` when only the plan digest does. The project's documents are listed once per call, and each output is checked once per kind its metadata records or `--kind` names, through the store's own document check; the plan itself is read only when a state turns on its digest. The human form prints one line per output, `<id>  [<template>]  <title>`, then one indented line per attestation, `  <kind>: <state>` with ` (<reason>)` when void. Exit **0** when the listing was read, an empty one included; exit **2** when the project cannot be read or the registration is refused, naming why.
4. **The SDK.** `onepipeline::verbs::plan_outputs(project: &str, options: &TemplateOptions) -> Result<PlanOutputs>`, returning the `#[non_exhaustive]` types `PlanOutputs { project, outputs: Vec<PlanOutput> }`, `PlanOutput { id, title, template, description, template_digest, url, path, attestations: Vec<PlanOutputAttestation> }` and `PlanOutputAttestation { kind, by, at, state, reason }`, `state` a `PlanOutputState` and `reason` an `Option<PlanOutputVoidReason>`, every one in `onepipeline::templates` and serializing to exactly the JSON above. `onepipeline::verbs::plan_outputs_under(project: &str, options: &TemplateOptions, kinds: &[&str], bar: &str) -> Result<PlanOutputs>` is the same listing with the `--kind`/`--bar` check of rule 3, each of `kinds` one `--kind`. The verb prints what these functions return.
5. **The review.** `onepipeline plan review` gains `--without-outputs`, and reads the host root as `start` does short of a flag: `ONEPIPELINE_TEMPLATE_ROOT`, then `--launch-config`'s `template_root`. Without the flag, after the project's turn, each output of the plan whose `<KIND>` attestation does not check `valid` under `--bar` bound to the plan's current digest (rule 6) — the store's own document check, an approval comment included — is offered to the plan-edit hook in output order, under `op: "review"`, `run: null`, `node: null`, `record: {"kind": "document", "id": "<qualified document id>"}` and `task: {"title": "<the document's title>", "body": "<its stored content>"}`, with the same `context` a task turn carries. An output is offered only when no task and not the project was refused or left unjudged; otherwise it is reported `not-offered` with the reason the project carries in that case — `a task of the plan was refused`, `a record of the plan was not judged`, or, for a refused project, `the plan's project was refused`. Hook exit 0 records the attestation on the document through the linked engine's document attest, kind `<KIND>`, by `--by`, bar `<--bar>@plan:<plan digest>`, leaving out of its digest the keys a task's attestation leaves out, so `onepipeline plan outputs --kind <KIND> --bar <LABEL>` answers it `valid` until the plan changes, and a copy's later write of `onetaskgraph.copies` or `onetaskgraph.copy_locations` does not void it; exit 1 is a refusal, recording nothing, and the next output is offered; any other outcome leaves it unjudged and offers nothing more, every later output that needs review reported `not-offered` with `a record of the plan was not judged`. The human lines name outputs by id as they name tasks, the closing count includes them, `--json`'s `records[].record` admits `"document"` — `onepipeline::filter::PLAN_EDIT_HOOK_RECORD_KINDS` declares the three — `already_valid` counts outputs that already held a valid attestation under the bound bar, and the exits keep their meaning with outputs counted as records. A host root that cannot be read, a registration that is refused, or a project whose documents cannot be listed exits 2 before anything is offered. With `--without-outputs`, and for any plan with no registered outputs, every line printed, hook document handed, attestation recorded and exit is exactly what the release before this one produces.
6. **An output's review is valid only for the plan it was judged against.** The plan digest is `sha256:<hex>` over the plan's tasks, every one but those whose status category is cancelled, and its project, as the review reads them: each record's title, body, template answers, repositories, dependencies and caller-owned metadata — the content its own attestation digests — leaving out status, every attestation record and the keys `plan writeback-keys` names, each task named by its `onepipeline.id` and each dependency by the depended-on task's `onepipeline.id`, in ascending `onepipeline.id` order, so a board copy computes the digest its authoring copy did. `plan review` records an output's attestation under `<--bar>@plan:<plan digest>` and checks it under the same composition with the digest as the plan now stands, so a change to any task's or the project's content makes every output's review stale and the review offers it again, while a write-back, a copy, a status move or another record's attestation voids none. The composition is the engine's alone: no caller computes it, and the host reads an output's review state from `plan outputs --kind --bar`.

Not changed: live edits, `plan check`, `start` and every other verb offer no output to the hook.

The plan-output surface, as the registration, the verbs and the SDK name it:

```json
{
  "plan_outputs": {
    "registration_key": "plan_output",
    "registration_default": false,
    "admitted_role": "document",
    "refusal": "plan_output is only for role document",
    "reference_prefix": "onepipeline:",
    "verb": "onepipeline plan outputs <SOURCE:PROJECT> [--template-root DIR] [--kind <KIND>... --bar <LABEL>] [--json]",
    "flags": ["--template-root", "--kind", "--bar", "--json"],
    "keys": ["project", "outputs"],
    "output_keys": ["id", "title", "template", "description", "template_digest", "url", "path", "attestations"],
    "attestation_keys": ["kind", "by", "at", "state", "reason"],
    "states": ["valid", "void"],
    "reasons": ["content-moved", "bar-moved", "plan-changed"],
    "exits": {"listed": 0, "not_read": 2},
    "sdk": {"functions": ["plan_outputs", "plan_outputs_under"], "module": "onepipeline::templates", "types": ["PlanOutputs", "PlanOutput", "PlanOutputAttestation", "PlanOutputState", "PlanOutputVoidReason"]},
    "review_flag": "--without-outputs",
    "review_record_kinds": ["task", "project", "document"],
    "review_bar": "<--bar>@plan:<plan digest>",
    "not_offered": ["a task of the plan was refused", "a record of the plan was not judged", "the plan's project was refused"],
    "example": {"project": "plans:notes", "outputs": [{"id": "plans:notes-design", "title": "The design", "template": "design-doc", "description": "A design document a run writes before it builds.", "template_digest": "sha256:4e3678aff3178db2a64bf7b5c73f83da1f755d0f76d9fdb37beb49ab57429202", "url": null, "path": "/srv/plans/documents/notes-design.md", "attestations": [{"kind": "approval", "by": "a-reviewer", "at": "2026-12-12T21:47:12Z", "state": "valid", "reason": null}, {"kind": "plan-review", "by": "review-plan", "at": "2026-12-12T21:50:03Z", "state": "void", "reason": "plan-changed"}]}]}
  }
}
```

**A launch redoes changed work, and a redone node's done dependents with it.** *Recorded as an amendment for the engine change request that carries the four general engine features; entry 161 of `docs/contract-divergences.md` records what this build decided beyond it, and the change it makes to `--redo` above.* The settlement object the write-back stores at `onepipeline.settlement`, and the run journal's `node-settled` it is copied from, gain one optional field, **`"task_digest": "sha256:<64 lowercase hex>"`**: the content digest of the node's task as its settling dispatch began, computed as the linked `onetaskgraph` computes an attestation's `content_digest` — over the task's title, body, repositories, metadata and dependency edges — leaving out every key `onepipeline plan writeback-keys --json` lists for a task, so the write-back's own keys, a review attestation and a copy link on the task never count as a change. Every other field is unchanged, it is omitted where the launch read no task for the node — a node a live edit added — and a settlement without it reads exactly as before. The launch record keeps each node's digest as the launch read it, `task_digests` (by node id, omitted when empty). **The default:** when `start` continues a project, every node whose stored settlement is `done` and whose task's current digest differs from its settlement's `task_digest` is redone, exactly as `--redo <NODE>` redoes a node; a settlement recording no `task_digest` counts as unchanged, so no plan settled before this release is redone by it alone. **The opt-out:** `start --keep-changed`, or the launch config's `keep_changed: true` (schema version 15), continues every changed `done` node as before; it does not affect `--redo`, and it is refused beside `--fresh` (exit 2, `--keep-changed refused:`, before any run exists). **Dependents follow:** every node the launch redoes — named by `--redo` or changed — also redoes each transitive dependent whose settlement is `done`, so `--redo` no longer continues a named node's done dependents. **Eligibility:** a node the launch would redo that it did not name — changed, or a dependent — is never redone when its settlement records its work landed, nor when the branch it records is gone (nothing this host keeps, nor the origin, holds it, as the linked `onevcs` classifies the branch) or that cannot be asked; it stays settled, is continued, and is named on stderr with the reason, and the launch goes on. One whose settlement records no branch — a direct or command node — is redone afresh, with no branch to pin; a lifecycle node is pinned to its recorded branch. A node `--redo` names keeps its up-front refusals. **What the launch keeps:** the launch record's `redone` lists, in plan order, every node redone with why — `{"node": "<id>", "reason": "named"}`, `{"node": "<id>", "reason": "changed"}` or `{"node": "<id>", "reason": "dependent", "of": "<redone node>"}` — omitted when empty, beside `keep_changed: true` where it was given, and stderr says each one (`onepipeline: launch '<run>' redoes node '<id>', as …`). Changed work is detected when a project is started, not when a run is adopted: `adopt` resumes the run from its journal and the decision its launch recorded, and reads neither the store nor a launch config, so it has no `--keep-changed`.

**A changed draft is reworked in place, and a launch carries a plan's edits onto the work it already holds.** *Recorded as an amendment for the engine change request that carries a plan's edits onto the work it already holds, on the manager's rulings `a0` (correlation `c-23f45569f1cedd81085972a7697b0be3`) and `a13` and the user's ruling that a landed node's edit is a follow-on change; entry 171 of `docs/contract-divergences.md` records what this build decided beyond it.* The paragraph above holds, with these differences. **A changed draft is reworked in place.** A node the launch redoes with reason `changed` whose stored settlement is a lifecycle node's `done` unlanded review draft — outcome `change-draft` or `change-review-draft` — on a branch it records and this host still holds, and whose `publish` is not `preserve`, keeps its pin to that branch, and its dispatch takes the course a live `rework`'s replacement takes: its task is its current rendered task followed by a **`## Task change`** section (the heading is `onepipeline::plan::TASK_CHANGE_HEADING`), which says the node's change request is a draft in review that this dispatch reworks in place on a branch already carrying the earlier work, then gives the task as the dispatch that settled the node read it against the task now as a fenced unified `diff`, and the branch's net diff against its base, read and capped as a rework drafting's `## Net diff` is; the earlier task text is read from the settling run's own launch record and `plan.json` under this host's runs root — the run the stored settlement's `run` names — and where that run is not on this host or holds no task for the node, the section says the earlier task text is unavailable on this host and gives the net diff alone. Its publication adopts the change request open from its branch and stays a draft under the node's own draft policy, and is drafted as a rework's is, with `## Current title`, `## Net diff` and `## Title check`, so its title is held against the net diff: nothing states a title, so the drafter's valid `replaced` subject or its `keeps` decides. **Unchanged drafts stacked above are restacked, not redone.** A dependent that is a lifecycle node of the same repository whose stored settlement is an unlanded review draft stacked on a draft reworked in place — or on a draft restacked onto one — whose own task did not change, and that is redone only as a dependent, is continued `done` and restacked onto that draft's new head once it publishes, exactly as a live `rework` restacks the drafts above it, with no worker unless the merge needs one; its change request stays the same one. The launch record gains **`restacked`**, a list in plan order of `{"node": "<id>", "of": "<redone node>"}`, omitted when empty, beside `redone`, which does not name these nodes, and stderr says each one: `onepipeline: launch '<run>' restacks node '<id>' onto redone node '<of>'`. Every other dependent follows the paragraph above, a changed one included. **An edited node whose change landed is carried on as a follow-on change**, by its own rule: it is redone with reason `changed`, not pinned — its session cuts a fresh branch from the branch template, off its base, which already carries the landed work — and its publication opens a new change request under the node's current title through its ordinary publication policy; its `## Task change` says the earlier change landed, naming its landing commit, and gives the task diff with no net diff; its `redone` entry carries **`"follow_on": true`**, and stderr says `onepipeline: launch '<run>' redoes node '<id>' as a follow-on change, because its task changed after its change landed`. Its new settlement replaces the stored one through the ordinary write-back. `--redo` naming a landed node keeps its refusal. **An added node runs as new work**: a task added after the run ended has no settlement, so it is dispatched with its own session, a fresh branch from the branch template and its own change request; a dependency on a continued unlanded draft of the same repository stacks it on that draft, its session starting from the draft's recorded head and its change request based on the draft's branch. **A reworked draft's worker continues its earlier conversation, in the directory it was held in.** From the settling run's journal on this host, the launch reads the node's last worker dispatch: the `onevcs` session token its `session-opened` recorded and the `oneagentgraph` run its relayed envelopes name. The redone dispatch's `SessionRequest` names that token as **`worktree_of`**, and so does the capacity read made before the node comes forward: where the earlier directory is a pool slot another session holds, the read admits nothing and the node is held under `workspace` until the slot frees. Where the opened session's `worktree_reuse` reads `reused`, the dispatch's `oneagentgraph::run::Request.continues` is `Continues { run, compact_above_tokens }`, and the worker's first turn — its current task, `## Task change` included — is delivered into the continued conversation; a retry of the dispatch names the same earlier session and graph run. `compact_above_tokens` is the launch config's new optional **`resume_compact_above_tokens`** (schema version 17), a positive whole number of tokens refused before any run exists otherwise, retained in the launch record and replayed by `adopt`; unset, nothing is compacted. Where the settling run is not on this host, its journal names no worker dispatch, session token or graph run for the node, or `worktree_reuse` reads `declined`, no `continues` is passed and the worker gets a fresh conversation carrying `## Task change` and the net diff; the journal records that as a **`conversation-fresh`** event, `{"node": "<id>", "reason": "<why>"}`, whose reason quotes `onevcs`'s own for a declined directory, and relays the graph's own `conversation-continued` envelope — `continued`, `compacted` or `fresh` with its reason — as it relays the graph's other envelopes. A follow-on change, an added node, a restored node, a restacked node and every other dispatch name no `worktree_of` and pass no `continues`. A `publish: preserve` node keeps the redo the paragraph above gives it. Journal kind `conversation-fresh` is in `PIPELINE_KINDS`, and `schemas/events.json` is at bundle version `2.10.0`.

**A withdrawn node's draft is closed, and a withdrawn task put back is new work.** *Recorded as an amendment for the engine change request that carries a plan's edits onto the work it already holds, on the manager's ruling `a1` and the user's ruling that a closed draft's branch is deleted; entry 171 of `docs/contract-divergences.md` records what this build decided beyond it.* The refusal above names **each** remaining task that still depends on an excluded one — every `'<dependent>' depends on '<withdrawn>', which is withdrawn — the store reports it cancelled, as '<status>' — so no node is made of it` — and ends `To proceed, withdraw '<dependent>' too, or keep '<withdrawn>': moving a stacked draft off a removed parent is not supported`; it runs before anything else below. Then, before the first dispatch, a launch that continues the project — not `--fresh` — handles each excluded task whose stored settlement records a change request and that carries no `onepipeline.withdrawal`. An **unlanded** one is closed through `onevcs::close_change`, whose `reason` names the plan and says the node's task was withdrawn, and which also deletes its head branch from the origin and from this host; the work stays recoverable from the host's closed change request. A **landed** one is left alone: nothing is closed or reverted. The launch record gains **`withdrawn`**, a list in the order the store answered the tasks, omitted when empty, of `{"node": "<id>", "change_url": "<url>", "closed": "closed" | "already-closed" | "landed", "branch": "deleted" | "already-gone"}`, `branch` omitted for `landed` — whose entry names every landing reference its record holds, its `change_url` and its `landing_commit`, at least one of them (ruling `a13`) — and stderr says each one: `onepipeline: launch '<run>' closes the change request of withdrawn node '<id>' and deletes its branch`, or `onepipeline: launch '<run>' leaves withdrawn node '<id>', whose change landed`. The close is recorded on the task under the new projection-only key **`onepipeline.withdrawal`**: `{"run": "<run>", "change_url": "<url>", "closed": "closed" | "already-closed", "branch": "deleted" | "already-gone"}`, listed by `plan writeback-keys`, so it never counts toward a `task_digest`; a later launch reading it closes nothing again and names the node in no `withdrawn` entry. The task keeps its `Cancelled` status, and nothing the launch writes makes it a member of a later launch. Once the branch is deleted, `onepipeline unpublished` names no row for it. A close `onevcs` or its host refuses, or that is not answered, fails that node's close only: `onepipeline: launch '<run>' could not close the change request <url> of withdrawn node '<id>': <why>; the next launch tries again` on stderr and a non-blocking `check-in` surface naming the change request and the refusal; the launch goes on, writes no `onepipeline.withdrawal`, and the next launch tries again. **A task put back** — its status category no longer `Cancelled` — that still carries `onepipeline.withdrawal` is **restored** work: it is never continued `done` on its stale settlement, reworked in place, followed on or restacked, whether or not its task changed; its dispatch pins no branch and cuts one of its own from the branch template, opening a new change request under its publication policy while the closed one is never reopened, adopted or written to; it names no earlier directory and continues no conversation, and its task carries no `## Task change`; it stacks on a draft it depends on as an added node does. The launch record gains **`restored`**, a list in plan order, omitted when empty, of `{"node": "<id>", "withdrawn_change_url": "<url>"}`, and stderr says `onepipeline: launch '<run>' runs restored node '<id>' as new work; its withdrawn change request stays closed`. Once its dispatch settles, the write-back replaces the stale settlement and removes `onepipeline.withdrawal` from the task, so a later launch reads it as an ordinary node; a dispatch that does not settle leaves both, and the next launch treats it as restored again. A withdrawn task with no `onepipeline.withdrawal` — landed, or whose close failed — put back follows the ordinary continuation rules for its settlement.

**A node reads which of its dependencies changed since it last settled `done`.** *Recorded as an amendment for the engine change request that gives a redone node the dependencies it was redone for, so a host replacing its own per-task fingerprints with the engine's redo can rework only what changed; entry 165 of `docs/contract-divergences.md` records what this build decided beyond it.* **A settlement names its run and what it consumed.** The settlement object the write-back stores at `onepipeline.settlement`, and the run journal's `node-settled` it is copied from, gain two optional fields. **`"run": "<run>"`** names the run that wrote it, by that run's `public_id` — the run id itself wherever the linked `onevcs`'s public-output check passes it — and is what names the node's **result**: a launch continuing the settlement journals it verbatim and never restamps it, so only a run that settles the node again gives it a new one. **`"inputs": {"<dependency>": "<run>" | null, ...}`** records each of the node's dependencies but an export edge's private end — which a public task never names — keyed by the dependency's lineage root, as the `run` that dependency's standing settlement named when the node last settled `done` — `null` for one that named none; a `done` settlement records the run's dependencies as it holds them, and any other settlement carries the record of the node's last `done` one forward, omitting it where the node never settled `done`. A settlement without either reads exactly as before. **The record outlives a redo.** The write-back writes the same record on the node's task under the projection-only key **`onepipeline.inputs`** — listed by `plan writeback-keys`, so it never counts toward a `task_digest` — from the node's settlement in this run, or, while the node is redone and holds none, from what the launch read; a run that ends before the node settles `done` again so leaves the next launch the node's last `done` to compare against. A launch reads the record off that key, else off the stored settlement's `inputs`, and keeps it in the launch record as `inputs` (by node id, omitted when empty). **What a node reads.** `status <RUN> --json` lists on each node of `nodes`, beside the fields above: **`provenance`**, present on a node whose standing settlement exists and omitted on one with none, `{"settled": "run", "run": "<this run's id>"}` for a node this run settled — by a dispatch or by its engine — and `{"settled": "store", "run": "<run>"}` for one its launch continued from the store and has dispatched nothing for since, `run` the run the stored settlement names, or, for a settlement written before settlements named their run, the run whose claim the launch read, and omitted where neither names one; and **`changed_dependencies`**, the node's dependencies, in the order the node names them, whose result is not the one the node's last `done` settlement before this run consumed — a dependency's result being the `run` its standing settlement in this run names, so a dependency settled again by any run since, an earlier one that ended before the node settled `done` over it included, is named, and one continued unchanged from the store is not — and every dependency of a node the launch read no record for, which never settled `done`; omitted when none changed. It is read against the record the launch kept, so it says the same from the node's first dispatch to after the run has ended. A node's dispatch reads it, while it runs, as `onepipeline status "$ONEPIPELINE_RUN_ID" --json`, its own entry the one whose `id` is `$ONEPIPELINE_NODE_ID` — every dispatch already carries both, and the runs root beside them — so a `finalize` built on two spikes, redone because one spike changed, reads:

```json
[{"id": "spike-b", "status": "done", "outcome": "preserved", "detail": null, "provenance": {"settled": "store", "run": "plan-1"}},
 {"id": "finalize", "status": "running", "outcome": null, "detail": null, "changed_dependencies": ["spike-a"]}]
```

**A done node whose dependency changed since is redone.** When `start` continues a project, a node whose stored settlement is `done` and whose record names, for one of its dependencies, a result that dependency's stored settlement no longer names is redone as `--redo` redoes a node, under the eligibility above, and recorded in `redone` as `{"node": "<id>", "reason": "dependent", "of": "<the first such dependency>"}`, its dependents following; `of` so names a dependency an earlier run redid as well as one this launch redoes. Only the dependencies a record names are compared: one it does not name is an export edge's private end, or an edge added since, which changes the task's `task_digest` and redoes it as changed. The reading is the conservative one, and names a dependency the record does not name as changed. A settlement recording no `inputs`, on a task carrying no `onepipeline.inputs`, counts as unchanged, so no plan settled before this release is redone by it alone, and `--keep-changed` does not affect it.

**A launch leaves every value the plan authored as authored.** *Recorded as an amendment for the same change request.* A launch resolves a relative `agent_graph` — a node's, and each of its steps' — against its launch directory, and the run dispatches under the resolved value; the write-back writes the value the plan authored back on the task, byte for byte, wherever the run still holds the value the launch resolved it to, so a launch and its write-back change no task's content digest and store no path of one checkout. The launch record keeps each resolved value as `authored`: by node id, then by the JSON pointer into the node's plan form (`/agent_graph`, `/steps/<n>/agent_graph`), `{"authored": "<as the plan wrote it>", "resolved": "<as the launch resolved it>"}`, omitted when empty. It is read off the difference the resolution made to each node rather than off a list of keys, so a value the resolution comes to rewrite is kept as authored too. A live edit's value is the edit's, and is written as the run holds it.

**A run keeps moving after a decision.** *Recorded as an amendment for the engine change request that carries the four general engine features (a check document naming its project, redoing changed work, a run moving on after a decision, and discarding a project's preserved branches), and on the manager's ruling `a4` that a detached run's driver continues after a decision as an attached one's does; entry 161 of `docs/contract-divergences.md` records what this build decided beyond it.* **A retained driver waits on a decision rather than letting go of the run:** the driver `start --detach` and `adopt --detach` retain, once its run waits on a blocking surface or a `kind: human` action with nothing else able to move, journals no `driver-exited` and lets go of nothing; it waits, running no pass, until the run's channel moves, so a reply on the run's channel — one answering the question with a `retry` or an `add`, say — or an `attest` of the human action (from `onepipeline attest`, a reply, or `human-items complete`) is applied by it and the run is driven on with nobody running `adopt`. A `stop` reaches it as it reaches any driver. An attached `start`, and an attached `adopt`, still return when the run waits on its decision, printing `{"run_id": ..., "settlement": "awaiting-planner"}` and exiting 0 as before, and the driver in that process still journals `driver-exited` with that settlement; as it returns, it hands the run to the detached driver `--detach` would have retained — journalled as the run's next adoption, relaunching the observer graph the launch declared — which waits on the decision. A hand-off that cannot be made is said on stderr with the `adopt` that continues the run, and changes neither the line nor the status. **A run whose driver waits on its decision reads `PAUSED`**, with the human actions and blocking surface it waits on and how each is settled, exactly as a paused run nothing drives reads, though `driven` is `true`. **An `adopt` after a decision is refused** (exit 2, `still being driven`) while the driver that took the decision up is driving the run: the decision already continued it, so a script that adopted a run after deciding it no longer adopts it; one whose driver has gone — stopped, or killed with work left — is adopted as before. **A driver never exits while a node of its run is ready, running or queued for retry:** an edit its last claims on the command queue apply as it is letting go — a `retry`, or an `add` with a `retry` — sends it back to driving rather than journalling `driver-exited` with `unattended` over the node it readied. **`onepipeline watch RUN --until settled` armed on a run that has already ended** — nothing drives it and its last driver record is a `driver-exited` — returns that ending at once rather than waiting for the run to move: `settled` (exit 0) for `complete`, `surface-waiting` (exit 4, `blocking: true`) for `awaiting-planner`, and `nothing-driving` (exit 3) for `unattended` or `error`; armed on a run something drives — a retained driver waiting on a decision included — it waits for the ending as before. So `start --detach` followed by `watch --until settled` waits for any run without a loop. A watch naming any other condition, or none, keeps its reading of a run nothing drives.

**Discarding a project's preserved branches.** *Recorded as an amendment for the engine change request that carries the four general engine features; entry 161 of `docs/contract-divergences.md` records what this build decided beyond it.* `onepipeline unpublished --project <QUALIFIED-ID> --discard [--dry-run]` discards, through the linked `onevcs`'s `reclaim --discard`, every preserved branch `unpublished --host` lists for a run whose recorded group is that project — the run's effective group, as the grouped listing reads it. It prints one line per branch on stdout: `discarded <branch> [<identity>] (run <run>)`, or `kept <branch> [<identity>] (run <run>): <onevcs's refusal>; once that is resolved, `onevcs reclaim <branch> --repo <identity> --discard` discards it`. It refuses exactly what `reclaim --discard` refuses for that branch, and the others still proceed. With `--dry-run` it discards nothing and prints one line per listed branch — `would discard …`, or `would keep …` with the refusal onevcs's own dry check gives — and exits as the real run would. It exits `0` when every listed branch is discarded or none is listed — a project with no runs lists nothing — and `7` when any is kept; a host listing that could not be read is `1`, with what was not read on stderr. `--project` requires `--discard`, `--dry-run` requires `--discard`, and neither combines with `--session`, `--host`, `--token`, `--acknowledge`, `--disk` or `--format`.

**Acceptance criteria that name their verifier.** *Recorded as an amendment on the manager's rulings `a0` and `a1` of the first planning run of the plan that introduced it — `a1` admitting merge-path-verified criteria in an `amend` op and answering the planner's question on notes — on ruling `a0` of its revision, which put both verifiers in the one `acceptance_criteria` list, and on ruling `a2` of its second revision, which holds plan-time validation to `merge_path` alone; the approved text is unedited but for the two values of the `task_templates` block this amendment moves (`criteria_variable` and `criteria_type`), and entry 169 of `docs/contract-divergences.md` records what this build decided beyond it.* A criterion names its verifier. A **judge-verified** criterion is proof nothing committed will re-run — a measurement, a comparison against an external system, a hosted preview check, a manual journey or a claim in the report — and the judge holds it to the worker's own evidence. A **merge-path-verified** criterion is a property a committed check asserts, where the repository's merge path — its required checks where it publishes through a change request, its pre-push hook where it publishes locally — runs that check on the change after the dispatch settles. Both live in the one list. *The answers.* The built-in `plan-task` still declares exactly `acceptance_criteria`, `type: list` and `required`, now `items: any` with the `schema` the `task_templates` block states, admitting exactly two kinds of entry: a **string**, one judge-verified criterion, exactly as every answer written before; and an **object** with no keys beyond `criterion`, `verifier` (`judge` or `merge-path`) and, exactly when `verifier` is `merge-path`, `check` (the committed test, lint or other check that asserts it, as the repository names it) and `merge_path` (the merge-path check that runs `check` on this change: a required check name exactly as onevcs reports it for the repository's base, or the literal `pre-push` for the repository's pre-push hook), every value a non-empty string and neither `check` nor `merge_path` holding a backtick. onetaskgraph refuses an answer the schema refuses before anything renders. C6a holds a role-`task` template's `acceptance_criteria` to `items: any` with exactly the base's entry schema, spelled `acceptance_criteria not a list of criteria`; an override cannot redeclare `items`, so every override inherits the declaration. *The body.* A task whose list holds no `merge-path` entry renders byte-identical to the base before this amendment, whether its entries are strings or `judge` objects. Otherwise `## Acceptance criteria` holds `### Judge-verified`, each string and `judge` entry in list order, then the `more_criteria` block, then `### Merge-path-verified` and one item per `merge-path` entry in list order, its `Check:` line beneath it; `### Judge-verified` is omitted where that group renders no item, and `after_criteria` follows unchanged. *Reading a body.* Inside the one `## Acceptance criteria` section an item under `### Merge-path-verified` is merge-path-verified, and every other item is judge-verified — before any sub-heading, under `### Judge-verified`, or under any other `###` sub-heading, `### Merge resolution` included; under `### Amendment` an item following the amendment's `**Merge-path-verified**` label is merge-path-verified and every other one judge-verified. A merge-path-verified item carries the `Check:` line as its last line, with a non-empty `check` and `merge_path` holding no backtick, and the section, and its amendment, hold each group heading at most once. A breach is refused as `merge-path-verified criterion names no check` or `criteria group repeated`, rendered as C6b renders its rules, `node '<id>': <rule>` or `node '<id>': step '<step>': <rule>`, wherever C6b is checked — plan load (`start`, `plan check`, `adopt`) and the task text an `add`, `retry` or `requeue` states — after C6b's own three rules, which are unchanged. The reader is public in `onepipeline::plan`: `read_criteria(body)` and `task_criteria(task, amendment)` return each criterion as a `GroupedCriterion { criterion, verifier, origin }`, `Verifier::Judge` or `Verifier::MergePath { check, merge_path }`, from `CriterionOrigin::Task` or `CriterionOrigin::Amendment`, beside `check_task_groups`, `check_amendment_groups`, `check_line` and `CriteriaGroupRule` — `NoCheck` and `Repeated` through `as_str` and `Display` — and the plan check, the composition and the merge-path rule all read through them. *Amendments.* An amendment's stored text is still the amend op's `text`, in a task body's shape: optional `### Judge-verified` clauses, then an optional `### Merge-path-verified` heading whose items each carry their `Check:` line. Text with neither heading is all judge-verified and renders and reads exactly as before. Rendered under `### Amendment` after its precedence sentence, each group heading becomes the label line `**Judge-verified**` or `**Merge-path-verified**`, each merge-path-verified item keeps its `Check:` line as its own continuation line, and the amendment's precedence over the whole task is unchanged for both groups. An `amend` is held to the structural rules, refused as `amend: node '<id>': <rule>`, and to the merge-path rule, before anything is applied, and `plan check` and plan load hold a node's stored amendment to the same rules as its task. A `note`'s `criterion` is always judge-verified: one holding a `### Judge-verified` or `### Merge-path-verified` heading line is refused under `criteria groups are stated in a task or an amendment, not in a note`, with the run's notes unchanged. No other edit op carries criteria: a `rework` states an instruction and a title, never a task. *What the judge is told.* Where a dispatched task or its amendment carries a merge-path-verified group, the engine composes — for a direct node, a lifecycle step and the plan-edit hook alike — one published constant beside every group of the composed acceptance section — the trigger is the section as a whole, so a plain task with a merge-path-verified amendment, and a grouped task with a plain amendment, are each instructed throughout: `MERGE_PATH_VERIFIED_INSTRUCTION` under each merge-path-verified heading or label, and `JUDGE_VERIFIED_INSTRUCTION` under each judge-verified heading or label and ahead of the first item of every judge-verified group without one — the items opening the section, those under `### Amendment` before any label, and those under any other sub-heading or label, `### Merge resolution` included. The stored body is never changed, and a task and amendment with no merge-path-verified group compose byte-identical to before. *The merge-path rule.* `plan check`, and the compilation of every edit stating task text (`add`, `retry`, and a `requeue` whose `amend` states `task`, `steps` or `kind`) or an amendment (`amend`), hold every merge-path-verified criterion's `merge_path` — and only it, never reading, resolving or looking for its `check`, which the node's own worker usually writes and its judge verifies — to the checks the node's repository's merge path runs: the base's required checks where the identity's resolved publication opens a change request, plus `pre-push` where the publication checkout's coverage is a pre-push hook, read from the linked onevcs's `repositories(providers, GateAudit::Asked)` with a `Hosting` that answers only for the identities the criteria name, so GitHub is asked about no other repository and each repository once per check. A name the merge path does not run is refused naming the node, the criterion, the name and the names the merge path does run, and a merge-path-verified criterion on a node naming no repository is refused as having no merge path. Where the host's answer is unreadable, or incomplete without the name, `plan check` reports the node not answered — an `unrunnable` entry from `onevcs`, exit 2 — and a live edit is refused with the host's own reason, so it can be sent again. `start` and `adopt` do not run it. *A read verb.* `onepipeline plan task <PLAN> --node <ID> [--step <ID>] [--json]` prints the task a fresh dispatch of that node, or that step, would be composed with from the plan at rest — what the dispatch receives, the judge's instructions included, with no reference block, notes or stack, which exist only inside a run; with `--json` one object, `{"node": <id>, "step": <id>|null, "task": <text>}`.

The criteria groups, as the reader and the composition answer them:

```json
{
  "criteria_groups": {
    "variable": "acceptance_criteria",
    "verifiers": ["judge", "merge-path"],
    "entry_keys": {"judge": ["criterion", "verifier"], "merge-path": ["criterion", "verifier", "check", "merge_path"]},
    "headings": {"judge": "### Judge-verified", "merge_path": "### Merge-path-verified"},
    "amendment_labels": {"judge": "**Judge-verified**", "merge_path": "**Merge-path-verified**"},
    "check_line": "Check: `<check>`, run on the merge path by `<merge_path>`.",
    "pre_push": "pre-push",
    "rules": {
      "NoCheck": "merge-path-verified criterion names no check",
      "Repeated": "criteria group repeated"
    },
    "note_rule": "criteria groups are stated in a task or an amendment, not in a note",
    "refusal": "node '<id>': <rule>",
    "step_refusal": "node '<id>': step '<step>': <rule>",
    "amend_refusal": "amend: node '<id>': <rule>",
    "instructions": {
      "judge": "The engine added this instruction because this node's criteria name their verifiers. Each criterion below is judge-verified: it is proven by evidence this dispatch itself produces, which nothing committed re-runs, and is held to the worker's own evidence.",
      "merge_path": "The engine added this instruction because this node's criteria name their verifiers. Each criterion below is merge-path-verified: it is proven by the committed check it names, which the repository's merge path runs on this change after this dispatch settles, and a failure there comes back to this node as a retry onto the same branch. Hold a criterion below met when the check it names is committed on the branch, asserts the property stated, and is wired into the merge-path check named. Never require that the worker ran that check or show its output."
    },
    "read_verb": "onepipeline plan task <PLAN> --node <ID> [--step <ID>] [--json]",
    "read_verb_json_keys": ["node", "step", "task"],
    "examples": [
      {"task": "## Acceptance criteria\n\n- It builds.\n", "criteria": [{"criterion": "It builds.", "verifier": "judge"}]},
      {"task": "## Acceptance criteria\n\n### Judge-verified\n\n- The preview renders.\n\n### Merge-path-verified\n\n- A refused plan names its node.\n  Check: `tests/e2e/plan.rs`, run on the merge path by `test-linux`.\n", "criteria": [{"criterion": "The preview renders.", "verifier": "judge"}, {"criterion": "A refused plan names its node.", "verifier": "merge-path", "check": "tests/e2e/plan.rs", "merge_path": "test-linux"}]},
      {"task": "## Acceptance criteria\n\n### Merge-path-verified\n\n- It is linted.\n", "rule": "NoCheck"},
      {"task": "## Acceptance criteria\n\n### Judge-verified\n\n- a\n\n### Judge-verified\n\n- b\n", "rule": "Repeated"}
    ]
  }
}
```

**A `retitle` reaches a lifecycle node's subject before its work lands.** *Recorded as an amendment for the engine change request that delivers onepipeline#1166; entry 121 of `docs/contract-divergences.md` proposed `retitle` and `change-retitled`, and this states which nodes `retitle` admits in place of that entry's admission sentence.* `{op: retitle, id, title, reason}` keeps its fields and `change-retitled` `{node, from, to, by}` keeps its payload. `retitle` admits a lifecycle node — one naming a `repo` — whose landing the run has not recorded as `landed`, in two cases. **Its change request is on the run's record:** the title is written onto that change request through `onevcs`'s `describe_change` with the body the host holds, as before, and `from` is the title the host held. **No change request is on the run's record, and its publication is still ahead:** the node is not settled `done` and no replacement supersedes it — it is not yet dispatched, running, `failed`, `cancelled` or parked. Its title moves on the graph and is the subject the node's publication lands under: a `local-direct` squash commit's subject, or the title of the change request a hosted publication opens. Where the host already holds a change request open from the node's branch — a worker's draft, an earlier attempt's, or one a running publication opened that the run has not yet recorded — it is retitled there too, through the same session lookup and `describe_change`, and `from` is the title the host held; otherwise `from` is the node's title before the `retitle`. A running dispatch's publication **fixes** its subject once its body is drafted and before it writes anything under it. A `retitle` delivered after that, with no change request open on the host from the node's branch to carry it — a `local-direct` squash commit already made and its merge path running — is refused `retitle: node '<id>': its publication has already fixed its subject and no change request is open to carry a new one, so the title "<title>" could not reach what lands`, with nothing appended; with one open, it is written there. While that publication is itself writing the subject it fixed onto a change request the host already holds — the body it drafted going on with it — a `retitle` delivered then would be overwritten by that write, so it is refused `retitle: node '<id>': its publication is writing its change request's title now, which would overwrite the title "<title>"; send the retitle again once it has`, with nothing appended, whichever of the two cases above it falls under. A new attempt of the node, re-dispatched after a publication that did not land, opens its subject again. Every accepted `retitle` journals one `change-retitled` with `by: retitle`, and the node's title in the graph moves with it, so the write-back projects it. Every other refusal is as before, with nothing appended: an unknown node; one naming no repo (`is not a lifecycle node`); one whose landing is `landed`, or one with no change request on the run's record that is settled `done` or superseded (`has no open change request on the run's record to retitle`); a title the title rule refuses — a Conventional Commit subject within `onevcs`'s 120-character limit; a blank reason; a node whose change request is on the run's record but whose session is not, or which the host no longer holds open; a host that could not say which change request the node's branch holds; and a host that would not take the title.

**A retained launch hands its task over in a file.** *Recorded as an amendment for the engine change request that delivers onepipeline#774, whose task states it; entry 174 of `docs/contract-divergences.md` records it.* `onepipeline drive GRAPH (--task TEXT | --task-file PATH) --dir DIR ...` takes its task in either of two forms, and exactly one of them: both together, or neither, is refused by the argument parser. `--task-file` reads the file whole as UTF-8, and refuses one that cannot be read or is not UTF-8, naming its path. **The two forms present identical task text**: the graph's members receive, byte for byte, the same task whether it came inline or from a file. `onepipeline::cli::DriveArgs` is that grammar's one declaration — `task: Option<String>` beside `task_file: Option<PathBuf>`. **Every retained launch passes the file form**, and never the task inline: it writes its task to a file in a directory of the launch's own and passes `--task-file` to whichever binary it runs — this build's own `drive`, or the `run` of the binary `ONEPIPELINE_ONEAGENTGRAPH_BIN` names. The file outlives the child's read and is removed with that directory when the launch ends, never before, so a task larger than the host's single-argument limit (Linux's 128 KiB) starts like any other. A launch that runs its graph in this process passes no argv and is unchanged.

**A launch-recorded hook has a journalled migration.** *Recorded as an amendment for onepipeline#1656, with the approved text above unedited; entry 176 of `docs/contract-divergences.md` records it.* A run replays the hooks its launch recorded for as long as it lives, so once a host retires one of those executables every later reply review, adoption, dispatch and run-end hook of the run fails. `onepipeline hook migrate RUN --hook NAME --to COMMAND --reason TEXT` is the **recovery** for that run: it moves one launch-recorded hook onto a replacement, and is never a way to swap hooks in normal execution — a launch names the hooks its run runs. `NAME` is one of `node_validator`, `envelope_reviewer`, `success_hook`, `failure_hook`, `dispatch_env_hook` and `plan_edit_hook`, spelled as `launch.json` spells it. **It is validated before anything is written**: the run exists, `NAME` is a hook its launch recorded, `COMMAND` resolves to an executable — a command with a directory component read against the launch record's `dir`, where every hook is spawned, and a bare name looked up on `PATH` — and `TEXT` is not blank; a refusal names the problem, exits non-zero and appends nothing. **It is recorded** as exactly one `hook-migrated` journal record whose payload, registered as `agent.pipeline.hook-migrated@2`, carries `hook`, `from` (the command in force before: the launch's own, or the latest earlier migration's), `to`, `reason`, `at` (RFC 3339), `author` and `provenance` — always written — and, where a driver appended it, the command `envelope` that carried it. **There is one writer**: a run something drives is reached through its driver's own command queue, as the op `migrate-hook`, which only this verb sends and every other route is refused; a run nothing drives is written by the verb under the run's ownership lock. **It is replayed from the journal**: every later reply's envelope review and node validation, every live edit's plan-edit hook, every dispatch's dispatch-env hook, and every run-end hook — whichever process fires it, an adopting driver included — runs the latest migration's `to`, and a fresh driver folding the journal reads the same. A migrated `plan_edit_hook` keeps the launch's `timeout_seconds`, and every hook keeps its timeout. `launch.json` is never rewritten: it stays what the run was launched with, and the journal says why the run now runs something else. The verb prints the recorded migration as one JSON object on one line, or, where the driver had not answered before the reply timeout, that the request is on its command queue; `status RUN` prints `hook NAME: COMMAND — migrated AT: REASON` for each migrated hook.

**A plan-store request a backend did not answer is on the run's journal.** *Recorded as an amendment for node `op-link-idle-safe-plan-store`, with the approved text above unedited; entry 181 of `docs/contract-divergences.md` records it.* The plan store tells the program that links it what became of every HTTP request a source sends; [onetaskgraph's README, under **Every request's outcome: `RequestGate::request_reported`**](https://github.com/nickderobertis/onetaskgraph/blob/v0.18.3/README.md), is the one statement of that report and of what each of its fields means. A process driving a run journals exactly one `store-request-unanswered` for each such request whose `outcome` is not `answered`, whichever of the driver's store calls sent it — a write-back projection, a landing's closure, the home's status write, or a read the loop itself makes — and none for a request that was answered, so a run whose every request is answered gains no record. Its payload, registered as `agent.pipeline.store-request-unanswered@2`, is that report's twelve fields under the report's own names: `source`, `sent_at`, `operation`, `kind`, `attempt`, `request_bytes`, `response_bytes`, `idle_ms`, `elapsed_ms`, `outcome`, `http_status` and `error`, with `outcome` one of `rate-limited`, `refused` and `transport-error`. **Which profile shows which outcome:** a `rate-limited` record is stamped `significance: progress`, so the `planner` profile leaves it out and `detailed` shows it; a `refused` or a `transport-error` record carries no stamp, so both profiles show it. The record carries no state change and is written by the run's one journal writer, never by the thread whose call sent the request; whatever is held when a driver finishes its close-out is journalled before its `driver-exited`. `landing-closures` and `home-status` are unchanged and hold nothing of a report. A process driving no run — `plan review`, `plan check`, any verb run by hand — journals nothing and writes no file for this: its failure is the store's own error text, printed as before.

**A dispatch records the skill files its worker received.** *Recorded as an amendment for node `op-skill-links`, whose task states it; entry 186 of `docs/contract-divergences.md` records it.* A node's `skills` are names, and the text a name means moves with its repository, so every dispatch that requires at least one skill journals exactly one `skills-linked`, labelled with its node like every node record: after the dispatch check has located every skill in the worktree the worker is about to start in, and before that worker starts. Its payload, registered as `agent.pipeline.skills-linked@2`, is `onepipeline::skills::SkillsLinked` — `{attempt, skills}` — where `attempt` is the attempt that dispatch's `node-dispatched` records, so a second dispatch of the node records its own, and `skills` holds one `onepipeline::skills::LinkedSkill` `{name, link}` per required skill in the node's authored order. `link` is `onevcs::FileLink`, the answer `onevcs::file_link(worktree, skill_md)` gives for the `SKILL.md` the skill resolved to, serialized as onevcs serializes it: `{"state": "linked", url, commit, path}`, a permalink to exactly the bytes that worker received, or `{"state": "unlinked", reason, path?}` with `reason` one of `outside-repository`, `no-web-host`, `not-on-host` and `unreadable` — onevcs's contract `vcs-file-links` owns what each means. **No link outcome fails, refuses or delays a dispatch** beyond the onevcs calls themselves, and a journal that refuses the record is said on stderr while the worker still starts. **The record stays in the run's journal**: it is never a plan write-back key and never reaches a plan store or any other public place, because the repository it links may be private. A dispatch requiring no skill records none.

```json
{
  "kind": "skills-linked",
  "labels": {"run_id": "demo-1", "node": "service"},
  "payload": {
    "attempt": 2,
    "skills": [
      {"name": "run-e2e", "link": {"state": "linked", "url": "https://github.com/owner/service/blob/0123456789abcdef0123456789abcdef01234567/.agents/skills/run-e2e/SKILL.md", "commit": "0123456789abcdef0123456789abcdef01234567", "path": ".agents/skills/run-e2e/SKILL.md"}},
      {"name": "write-migration", "link": {"state": "unlinked", "reason": "not-on-host", "path": ".claude/skills/write-migration/SKILL.md"}}
    ]
  }
}
```

**A sealed node runs in a confidentiality domain, and leaves it only through its domain's export checks.** *Recorded as an amendment for node `engine-confidentiality-domains`, whose task states it, with the approved text above unedited; entry 182 of `docs/contract-divergences.md` records it.* A domain is a name and oneharness's policy for it; nothing here names what one protects. The public surface is `onepipeline::sealed`.

*Which domain a node is in.* A node's domain is what `oneagentgraph::sealed::validate` — the per-member reading `oneagentgraph::config::member_domain` gives, against the graph document's own directory — answers for every member of the graph the node is dispatched under, composed as a dispatch composes it (run node sets, persona, controls, then the node's own `sets`), each agent step of a stepped node held to the same answer. A plan puts a node in a domain with one `onepipeline.sets` entry, `members.<member>.domain=<name>`, which oneagentgraph applies to every harness side of that member; the plan gains no domain field. A node whose members, or whose agent steps, resolve to different domains is refused at load and by `plan check`, naming each member's (`worker=vault helper=none`). A `retry`, a `requeue`'s `amend`, a `set-node-sets` and a `set-run-node-sets` that would change any affected node's domain is refused in `edits::compile` as `edit-rejected`, the word `domain-change` (`sealed::DOMAIN_CHANGE`), with the reason `domain-change: <node> <old|none> -> <new|none>`, and changes nothing.

*Dispatching it.* Per dispatch the engine opens a live area of the domain, declared in the sealed member's own worker oneharness configuration, whose id is `sealed::live_id(<run>/<node>/<attempt>)` — the first 16 lowercase hex characters of that key's sha256, oneharness-core accepting one sealed path component of that length — and every later step of the same attempt runs in that area. `node-dispatched` records `domain` and `live_area: {key, id}`, the key `sealed::live_key(run, node, attempt)`. The dispatch's environment carries the area's `LiveArea::child_env()` and `ONEPIPELINE_RELAY_SPOOL` (`sealed::RELAY_SPOOL_ENV`) naming `<live area>/relay`; its onevcs session is opened with `Placement::Sealed { root: <live area work_dir> }`, from the sealed branch bundle an earlier attempt left held in the domain store when there is one; a redo starts a fresh conversation on the restored branch, never continuing an earlier one. The area is closed, its plaintext removed, whenever the attempt ends.

*Journal and views, shape only.* The engine relays the shaped events oneagentgraph emits and writes nothing of a sealed node's content outside its domain: its settlements carry outcome words and no `detail` prose, its member reports are never retained into the run's reports directory, a sealed record's history reference is never resolved, and the plan store's write-back projects only the outcome. Liveness works from the shape's timing. The read API: `views::ReadingNode.domain: Option<String>`, omitted when `None`, which moves `status <RUN> --json` to `schema_version` 5; `projection::NodeActivity.domain: Option<String>` and `NodeActivity.sealed: Option<SealedActivity { turns, tool_calls, messages, chars, last_at }>`, counted from each record's kind and `chars` alone, with `doing` never holding a sealed node's text; `views::transcript::Resolved::Sealed { domain, kind, category: Option<String>, chars: Option<u64> }` for every record of a sealed node; `agents::AgentSession.domain: Option<String>`; and `views::transcript::unseal(view, node, key: &DomainKey, reader: &str) -> Result<Vec<Resolved>>`, which resolves a sealed node's records in full from its sealed sessions with a key the caller supplies (never the configured key backend), audited under `reader`, and fails with a wrong key — called only by a view a person unlocks. `status` shows a sealed node's domain and activity counts (`sealed in <domain>: N turn(s), N tool call(s), N message(s), N char(s), <age> ago`), `transcript` prints one shape line per record, and `agents` lists a sealed session by domain and history id only.

*The export path, the only way out.* Every outbound item from a sealed node goes through `Domain::export` as an `ExportRequest { kind, content, history_ids }`, and only a `pass` leaves; a domain declaring no check for a kind fails it closed (`sealed::EXPORT_KINDS`: `branch`, `question`, `proposal`, `reply`). Each export's `history_ids` are the sealed sessions its content came from: the sender's `LiveArea::history_ids()` for a live send, and for a held branch's re-export the ids kept with its bundle. Every caller-controlled string the engine persists from a sealed process is checked content or engine-derived; a sealed send's asker, workstream, run and node come only from the engine's dispatch record, `ONEPIPELINE_CHANNEL_ASKER` ignored.

- `branch` (`sealed::BranchExport`), when the node's work settles: the engine builds the complete candidate inside the domain with onevcs's `prepare_release`, which commits the worktree's uncommitted work (tracked edits and untracked files, gitignored ones left out) in the session's own clone and answers `Candidate { tree, base }`, and exports the block below — `diff` the diff of `base` to the candidate tree, `paths` every path it touches, and `base` the absolute path of the shared execution checkout and the base commit, so a check can read the base tree (`git -C <checkout> show <commit>:<path>`). `paths` is read NUL-separated with renames split, so each is the path git holds. A candidate changing any path git classifies as binary (`git diff --numstat` reports `-`), or whose diff or paths are not UTF-8 text, fails closed before any check runs, reason `binary-unscreened` (`sealed::export::BINARY_UNSCREENED`), and fails the same way on re-export. On `pass` the session is released with `release_session(token, candidate.tree, { subject: <node title>, body: "" })`, so what crosses is one new commit on the base holding the screened tree and none of the domain's own commits, messages or intermediate objects; onevcs's `candidate-changed` prepares and screens the replacement and releases only on its pass. The session and the live area then close, and the released branch publishes through the normal closeout from a shared session on it, its change request body drafted out of band from the exported branch alone (`out_of_band_drafting_task`), never from the transcript. On `fail` the session closes unreleased, its bundle is kept in the domain store and the plaintext removed, the live area closes, and the node settles `waiting` with the outcome `export-held` (`sealed::EXPORT_HELD`), blocked and its run open, with the text-free item below; when that item is completed or answered the engine journals `node-requeued` with the reason `export-released`, and the node's next attempt dispatches no step: it restores the bundle from the domain store into a fresh live area, reopens the sealed session from it and exports again under the `history_ids` kept with the bundle and the domain's checks as they then stand, publishing on `pass` and holding the branch and raising the item again on `fail`. There is no override.
- `question` (`sealed::QuestionExport`): `onepipeline ask` from a process whose environment carries `ONEHARNESS_DOMAIN` exports `{ text, about? }` first, `about` being `--about` when given. On `pass` the planner-question surface is raised as for any ask, plus a `domain` field. On `fail` no surface or workstream carries the text or `about`: the text-free item is raised, the ask stays pending, and the item's answer is delivered to the asker.
- `proposal` (`sealed::ProposalExport`): every other surface or channel write such a process raises — a declined ruling's reason among them — exports `{ title?, text }`; its `--kind` must be an engine `SurfaceKind` constant, any other refused with exit 2, `surface-kind-unknown`, before anything is written. On `pass` it is raised as for any write, plus a `domain` field; on `fail` nothing carrying its text is appended anywhere, and the text-free item is raised, blocking the node.
- `reply` (`sealed::ReplyExport`): *Recorded as an amendment for node `engine-domain-reply-export`, whose task states it; entry 183 of `docs/contract-divergences.md` records it.* A process whose environment carries `ONEHARNESS_DOMAIN` that sends a reply (`onepipeline reply`: a verdict, a `note`, an `amend`, a `requeue` or `retry` with an amended task, an `add` with its node, a `set-node-sets` or `set-run-node-sets`, any command) or writes a human item (`human-items raise --input`, `answer`, `answer-batch`, `note`, `dismiss`, `complete`, `reopen`) exports, through `Domain::export` under kind `reply` and before anything is appended, the complete value the engine will append, as it parsed it: for a reply `{ "envelope": <the channel::Reply> }` — `version`, `author`, `provenance`, `completion`, `message`, `reason` and `commands`, each command with every key and value, nested nodes, tasks, criteria, amendments and set values included; for a human-item write `{ "action": <the human_items::HumanItemAction> }` — its `id`, `choice`, `text`, `actor`, `on_behalf_of`, `provenance`, reason or note text, a raise's whole input, every caller-supplied field; and for an `answer-batch` `{ "actions": [...] }`, each entry as the `answer` action it is, in one export, all or nothing. Its `history_ids` are the sender's `LiveArea::history_ids()` — for a relayed send, the relay's own live area's, a cleared manager's sessions — and none for a sender given no live area. **What is appended is what was checked**: on `pass` the engine appends that same parsed value, serialized again, and never re-reads the sender's bytes; a key neither type declares is refused where the value is parsed, so nothing the export did not carry is appended, and the only values added are the engine's own — sequences, timestamps, a correlation the bus minted, its stamps. A field added to either type later is exported because it is part of the value. On `fail`, or any error opening the domain or the sender's live area, the send is refused with exit 2 and `reply export <verdict>: nothing was appended` (`sealed::send::reply_refusal`), naming only the kind and the verdict — `fail`, `fail (no-check)` or `fail (domain-error)` — and nothing is appended to the run's journal, channel queues, human-items journal, or a node's stored task or amendment. Such a process replies only to a run, never a `--flow` — and, where it is a dispatch whose `ONEPIPELINE_RUN_ID` names a run, only to that run, as for every sealed send; a cleared manager, dispatched by nothing, replies to any run — and raises no phase item (`human-items raise --phase`), whose context is no value its export could carry; each of these is refused with exit 2. A relayed send takes exactly this path. Sends from a process without `ONEHARNESS_DOMAIN` are unchanged and unchecked. Information flowing into a sealed node from any other process is unrestricted.

```json sealed-reply-export
{"envelope": {"version": 4, "completion": false, "message": "hold the parser split", "commands": [{"op": "amend", "id": "parser", "text": "The split keeps every public name."}]}}
```

```json sealed-reply-export
{"action": {"action": "answer", "id": "hi-27e508a5ab860323e0dc", "text": "the fixtures table", "actor": "session:manager-1", "on_behalf_of": "user:operator"}}
```

```json sealed-branch-export
{
  "title": "feat: ship vaulted",
  "diff": "diff --git a/work.md b/work.md\nnew file mode 100644\n--- /dev/null\n+++ b/work.md\n@@ -0,0 +1 @@\n+public work\n",
  "paths": ["work.md"],
  "base": {"checkout": "/srv/onevcs/service", "commit": "3d66d82a0b8c4f8d2c6f0a1e9b7c5d3e1f2a4b6c"}
}
```

*The text-free item.* Kind `question` for a `question` and `task` otherwise, priority `high`, title `A sealed node is waiting on a cleared person` (`sealed::item::TITLE`), blocking that node's work, and a body (`sealed::item::body`) naming only the node, its domain, the outbound kind (`sealed::export::Kind`), the verdict (`sealed::export::Verdict`) — `pass`, `fail`, or `fail (<reason>)` for a reason the engine gave (`sealed::export::Refusal`) — and the node's sealed history ids:

```text sealed-item-body
node: vaulted
domain: vault
kind: branch
verdict: fail (binary-unscreened)
sealed history ids: 01a25de9-1cb9-7423-8124-a2a4d03fd21b

Read each in a cleared session with `oneharness history show --domain vault <id>`.
```

*The relay, a sandbox's one way out.* A sealed sandbox writes only its live area, so its submissions leave by spool. `onepipeline relay --spool <dir> -- <command...>` runs a command beside a spool, as the engine does for each sealed dispatch over `<live area>/relay`, setting `ONEPIPELINE_RELAY_SPOOL=<dir>` for the child. With it and `ONEHARNESS_DOMAIN` set, `ask`, `surface`, `decline-ruling`, `reply` and the human-item verbs write `<dir>/in/<id>.json` (`sealed::RelayRequest { verb, args, stdin }`) by rename, await `<dir>/out/<id>.json` (`sealed::RelayResponse { exit, stdout, stderr }`, also by rename) and exit as a direct call would. The relay, outside the sandbox, admits only those verbs and the `follow-up-draft` request below (`sealed::RELAY_VERBS`, the human-item verbs and `follow-up-draft`, together `sealed::RelayVerb`, so a request naming any other does not parse), takes the domain and the `history_ids` from its own live area, submits each through the direct path above, and appends nothing spooled after it exits. The spooling half reads any file the verb names inside the sandbox and carries its content as `stdin` in that argument's place — a human-item write's required `--input` naming `-`, which that verb reads as its standard input — refusing rather than sending part of an input it cannot read; the relay parses each request as this binary parses its own command line and refuses, with exit 2 and nothing appended, one that is no such document, names a verb it does not admit, does not parse, or would read a file or reach a `--flow`, so it reads no path and reaches no flow on a sandboxed process's behalf. It also refuses `human-items watch`, which would advance a manager session's delivery cursor. The relay holds the spool's `in/` and `out/` by descriptor from before the command it serves starts; it claims and answers refused any request entry that is not a single-link regular file (a symlink, hard link, FIFO or directory), is larger than `sealed::relay::MAX_REQUEST_BYTES` (4 MiB) or is not UTF-8, unlinking the entry and never what it points at; it writes each answer through a temporary file of its own created afresh and renamed into place; and it runs at most `sealed::relay::MAX_IN_FLIGHT` (8) requests at once, the rest waiting in the spool. A sealed send naming any run but the one its dispatch's `ONEPIPELINE_RUN_ID` names is refused, as is a sealed `ask` on a flow. No sandbox is given a shared directory.

```json sealed-relay-request
{"verb": "ask", "args": ["--about", "schema", "Which table holds the fixture?"], "stdin": ""}
```

```json sealed-relay-response
{"exit": 0, "stdout": "the fixtures table\n", "stderr": ""}
```

*A sealed process's follow-up draft.* *Recorded as an amendment for node `engine-domain-reply-export`; entry 183 of `docs/contract-divergences.md` records it.* The relay admits one more request in the same spool layout, `{"verb": "follow-up-draft", "args": [<string>...], "stdin": <string>}` (`sealed::RelayVerb::FollowUpDraft`), which no command line of this binary spools: a sealed process's draft filing writes it. The relay runs the command its own environment's `ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT` (`sealed::RELAY_FOLLOW_UP_DRAFT_ENV`) names — an absolute path the host launch sets; the request never names a program — with the request's `args` as its argv and no shell, its `stdin` on standard input, the run's launch checkout (its launch record's `dir`) as working directory, and the relay's environment with `ONEPIPELINE_RELAY_SPOOL` removed and these set from the engine's dispatch record, whatever the sandbox's environment held: `ONEHARNESS_DOMAIN` (the dispatch's domain), the live area's `LiveArea::child_env()` oneharness set for that sealed dispatch, `ONEPIPELINE_RUN_ID`, `ONEPIPELINE_NODE_ID` and `ONEPIPELINE_RELAYED=1` (`sealed::RELAYED_ENV`). It answers `{exit: <the command's exit>, stdout: "", stderr: <the command's stderr>}`, a command that cannot start, or is ended by a signal, answering exit 2; the engine parses neither `args` nor `stdin` and appends nothing of them to any journal, channel or human-items record. With `ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT` unset, or naming no absolute path, the request is answered exit 2 naming `follow-up-draft-unconfigured` (`sealed::FOLLOW_UP_DRAFT_UNCONFIGURED`) and nothing runs; one spooled after the dispatch ends runs nothing. `onepipeline relay`, which serves no dispatch, runs it under its own environment, in its own working directory. Which content a draft carries, its checks and its filing are onefollowup's and the host's; the engine owns only that the command runs with the dispatch record's run, node and domain, never the sandbox's.

```json sealed-relay-follow-up-draft
{"verb": "follow-up-draft", "args": ["--title", "Split the parser"], "stdin": "## What\nSplit the parser.\n"}
```

## Human items

`src/human_items.rs` declares the domain once. Its exported `schemas()` drives
`schemas/human-items.schema.json`, CLI fixtures and browser schema consumers;
`tests/contract.rs` reconciles this copy and the fixture below. Regenerate with
`cargo run --example human_items_schema`. HumanItem writes schema_version **1**.
The optional `onepipeline.human_item` metadata stays additive on plan schema 3:
`{kind, priority, title, body}`, all required; title and body must be nonempty.
Legacy human nodes load with human_item absent, unchanged.
*Amended for node `engine-reader-records`; entry 159 records it.* The metadata also
takes optional `choices`, a list of `HumanItemChoice {id,title,description}` held to a
raised item's rules below — at most 6, ids unique and matching
`^[a-z0-9][a-z0-9-]{0,63}$`, a title of one nonblank line of at most 80 characters, and
a nonblank `description` — admitted only when `kind` is `question`, default empty and
omitted when empty. The plan loader refuses a node breaking any of those, naming the
node and the field `human_item`. The raised item carries them; answering keeps its
rules, so a choice, free text alone, or both attests the node. Its `title`, `body` and
each choice's `description` may quote a step's published output, as *Step outputs and
the items that quote them* states. `HumanItemMetadata` gains the public field `choices`,
so a consumer building it with a struct literal adds `choices: Vec::new()`.
`derive_legacy(node_id,stored_title,action_body,store_priority)` derives one task:
stored title when nonblank, otherwise the first nonempty action-body line, otherwise
the node id; the body is preserved. Priority is the store's, Low only when absent
or none. This total helper does not impose explicit-metadata validation on legacy
plan loading. A human node's store priority rides its `task_record.priority`,
recorded only for a `kind: human` node that has one.

**Configuration.** `human_items::config::effective(dir)` is the one effective loader
the human-items verbs, an embedding SDK and every launch read, and `onepipeline
human-items config [--json]` prints what it answers and the files it read. Two
layers, the second overriding the first key by key: the repository-tracked shared
default `.onepipeline/config.yaml` (the nearest ancestor of the working directory
holding one, not past the repository root; a launch reads its launch directory's)
and the host-local override the file `ONEPIPELINE_CONFIG` names, else
`onepipeline/config.yaml` under `XDG_CONFIG_HOME` or `~/.config`. Each holds one
`human_items` mapping: `enabled: boolean` (default false), `task_source: string`
(optional), `hooks: [{phase, kind: task|question, title, body, priority, block:
{scope: nothing|work|plan|host}, approval: {adapter} | null, aggregate?:
ticket_review, expiry?: [HumanItemExpiryCondition]}]` and `approval_adapters: {NAME: {command: [program, args...], undo?:
[program, args...]}}`.
Hooks are validated once, at load; a malformed configuration is refused by the
verbs and the SDK, naming the files it was read from, and a launch over one says
so and runs with human items off. Disabled, every live verb refuses nonzero with
typed `{kind:"unavailable"}` and no run raises anything. `HumanItems::open(root, dir)` is the SDK's entry: it
loads `dir`'s effective configuration and refuses as unavailable when disabled.

**Store.** Every item event is one existing journal envelope on the host stream
`human-items`, in `human-items/events.ndjson` beneath the runs root, whose `seq`
is allocated under the journal's append lock; a mutation is acknowledged only
after its record is synced. The item id is a stable function of the dedup key,
so a raise retried after a crash finds its own item. A private, versioned,
checksummed read index beside it records the byte position it folded and digests
of the first and last records it folded, and caches each run's DAG under that
run journal's length and final bytes. An index that is absent, of another
version, failing its checksum, or behind a journal that was truncated or replaced
is rebuilt from the journals; a trailing record with no terminator waits; a whole
record that cannot be read, or that is not numbered above the record before it,
is refused out loud, never skipped. Readers serialize
on the index and replace it atomically, so an unchanged warm read replays nothing
and a tail is consumed once across readers. On a full disk the store releases a
preallocated reserve for the write, records one urgent host item for the
condition in that space, refuses — acknowledging nothing — a write that cannot be
made durable even then, and resolves the item automatically once a later command
can allocate the reserve again.

**Host incidents.** Explicit host holds are raised like any item. The engine raises
an urgent host item, one per condition and owned by the session whose work met it,
only for a definitive outage: the journal or a dispatch finding no space
(`ENOSPC`, quota, file-size), or every candidate of an exhausted identity chain
refused as quota, auth or an unavailable provider. A low-disk reading, one
refused identity, a transient or unclassified refusal and unrelated telemetry
raise nothing. Each is probed by the capability that failed and nothing else —
the journal's reserve allocated again, a file written in the directory a dispatch
could not write, the harness's zero-turn usage read of the refused identities —
never a dispatch, and a probe that finds it working resolves the item as
human-item-auto-resolved.

**Projection.** With `task_source` set, every task — never a question — is
projected through the linked store's `Engine::project_human` into that source
after its event is durable and outside the journal's lock: open, then completed or
dismissed with its reason, the open item recording its tracker `{task,url}`. The
store binds a projection to the content it was first written with, so a task
updated in place keeps that one tracker task, and every later state is projected
with the content it was first projected as. What was last projected is kept
beside the journal; a task whose projection is owed is
projected by the next write, and the store's intent, keyed by the item's id,
answers a replay without a second ticket. A reopened task projects open and a note
projects as the state it is on, by this same path. A refused projection is said on
standard error and leaves the item and its hold as they are.

The public support types are HumanItemKind, HumanItemState, HumanItemOwner,
HumanItemBlock, HumanItemResolution, HumanItemApproval, HumanItemTracker,
HumanItemMetadata, HumanItemNode, HumanItemBlockedPlan, HumanItemBlocked,
HumanItemReopen, HumanItemEventBy and HumanItemHistoryEntry, and the re-exported
Provenance.
HumanItems exposes query(filter), show(id), apply(action), raise_phase(phase,
context) and run_ended(run); HumanItemSample exposes query(filter) and
apply(action); HumanItemRefusal is Unavailable or Conflict{reason}.
HumanItemSampleApproval holds fixture authority records. HumanItemsArgs,
HumanItemsCommand and HumanItemsQuery declare the CLI; HumanItemFilter itself
declares its selectors, without a second filter schema. priority_label maps
imported Priority to display labels; HumanItem::is_blocking is the single derived
predicate. EVENT_KINDS and JOURNAL_PATH name the declared events and the journal.
`schemas()` exports the complete sample bundle too, with priority_labels mapping
wire priorities to the same display labels the CLI uses for browser consumers.

The human-item record has a stable host-unique opaque id and required dedup_key;
kind task/question; nonempty title/body; imported onetaskgraph priority; owner
`{session,run,plan}` (nullable run/plan); block tagged by scope nothing,
work `{run,node}`, plan `{plan}`, or host; state open/answered/completed/dismissed;
nullable resolution `{actor,on_behalf_of,text,reason,provenance?}`; nullable approval
`{board_copy,key}`; nullable tracker `{task,url}`; created_at and updated_at strings.
The input has immutable fields only: schema_version:1, dedup_key, kind, title, body, priority, owner,
block and approval. Open records have no resolution. Answered questions require
nonempty answer text; completed tasks and dismissed items carry a resolution, whose
text a completed task may hold as a nonblank comment and a dismissed item's reason.
Tasks cannot be answered; questions cannot be completed or carry approvals.
Raising an open item's dedup key again with new title, body or priority updates
that one item; raising it unchanged, or once resolved, answers the item as it is.

HumanItemAction is the one action vocabulary, tagged by `action`: raise with the
input fields, answer `{id,text,actor,on_behalf_of,provenance?}`, complete
`{id,actor,on_behalf_of,provenance?}`, dismiss `{id,reason?,actor,on_behalf_of,provenance?}`, reopen
`{id,actor,on_behalf_of,provenance?}`, note `{id,text,actor,on_behalf_of,provenance?}`. Absent, null
or blank dismissal reason means no reason. `provenance` is whose words the action is,
`manager` or `user`, defaulting to `manager` and written only for `user`; the resolution
and `by` an action writes record it the same way, and the `Actor` `apply_batch` takes
carries it for a batch. A raise takes none: a raised item is its asker's own. Complete is the only task action that
resolves through an approval;
there is no approve action or completion-time board-copy/key input.

Reopen moves a completed or dismissed item to open with a null resolution; the
item's holds return, because they derive from state. Note applies only to a completed
or dismissed item, with nonblank text: it sets `resolution.text` on a completed item
(a comment) and `resolution.reason` on a dismissed one (a reason). A later note
replaces the stored text, every note stays in the journal, and `resolution.actor`
remains who resolved it. A note of a human step's item releases nothing further.
 Conflicts
are typed refusals and never silently overwrite existing resolutions; an identical
repeat of a terminal action answers the recorded receipt. A verb run under
`ONEPIPELINE_LAUNCHER_SESSION` records actor `session:<id>` on behalf of
`user:<login>`; run directly it records actor `user:<login>` and no on_behalf_of.

HumanItemFilter has optional kind, blocking:boolean, priority, state, session,
run, plan, host:boolean. State defaults to open. Blocking is derived from open
state and block.scope, never a stored toggle: every open host item is blocking.
Order is blocking first, then urgent/high/medium/low, then created_at/id ascending.
HumanItemView is `{item,blocked:{total,plans:[{plan,count,preview:[{run,node,title}]}]},reopen}`;
counts are u64 and preview is the first three nodes per plan. HumanItemDetail
adds nodes containing every affected step, and `history`: one HumanItemHistoryEntry
`{action,at,actor,on_behalf_of,provenance}` per event the journal recorded for the
item, oldest first — the event's action, its RFC 3339 time, who took it (the resolver,
the actor `by` names, the owning session `session:<id>` for a raise, `engine` for an
auto-resolution) and whose words it was (`manager` for a raise, an auto-resolution
and every schema version 1 event). `show --json` and `HumanItems::show` return it,
read from the index rather than the journal; a reader never derives it again from
`events.ndjson`. No owner_ended field exists.

`reopen` is HumanItemReopen `{available:boolean,reason:string|null}`, null exactly when
available, computed by the engine so the CLI and a browser say the same. The reopen
action refuses as Conflict, with that same reason, for: an open item; an answered
question; the item of a `kind: human` node, because its completion attested the node
and its dismissal dropped it; a resolution by actor `engine` (a run's end, an
auto-resolved condition); and a completed item with an approval whose adapter declares
no `undo`. A dismissed design review reopens, since dismissal ran no script, and so
does a plain completed item with no approval.
Mutation receipts are `{item:HumanItemView,event_id:string}`.

**Choices and answers.** A question's `choices` are `HumanItemChoice
{id,title,description}`, all strings: `id` matches `^[a-z0-9][a-z0-9-]{0,63}$`, `title`
is one nonblank line of at most 80 characters and `description` nonblank markdown.
`HumanItemInput` and `HumanItem` carry at most 6, ids unique within the item, default
empty and omitted from the serialized record when empty; a task carrying any is
refused, and raising an open item's dedup key again with different choices updates that
item as its title, body and priority are. `HumanItemResolution.choice` is the picked
choice's `id`, omitted when null, and only an answered question carries one. An answered
question holds at least one of `choice` and nonblank `text`, and may hold both.
`HumanItemAction` `answer {id,choice?,text?,actor,on_behalf_of,provenance?}` names a choice, the
person's own words, or both; an answer naming neither, a blank text or a choice the item
does not offer is refused as Conflict naming why, and a question with no choices takes
text only. `list`, `report` and `show` print an answered question's choice by its title
and id, and its text.

**Batches.** `HumanItemAction` `answer-batch
{answers:[{id,choice?,text?}],actor,on_behalf_of,provenance?}` carries 1 to 50 entries with distinct
ids, each held to the rules of a single answer; the store applies it through
`HumanItems::apply_batch`, because its answer is a batch receipt. A malformed batch
(empty, more than 50, a repeated id) is refused whole as Conflict and nothing is written.
Otherwise each entry is judged on its own: the accepted ones are appended as
human-item-answered events under one hold of the journal's append lock, with consecutive
`seq`s, and each refused one is reported without being written. The receipt is
`HumanItemBatchReceipt {batch,answered:[HumanItemReceipt],refused:[{id,refusal:HumanItemRefusal}]}`,
in the batch's order; `batch` is an opaque id the engine assigns, null and absent when
nothing was accepted. An identical repeat of an entry already answered answers its
recorded receipt, as a single answer does, and writes nothing. `answer-batch --input FILE`
reads `{answers:[...]}`, prints the receipt and exits nonzero only when every entry was
refused or the batch was malformed.

An older engine reading a journal that holds a record with `choices`, `choice` or `batch` refuses it, as the store's rules state for any record it cannot read.

**Expiry.** *Amended for node `engine-expiry`; entry 163 records it.* An asker declares,
when it raises, the conditions under which an item stops mattering, and the engine
retires an open item as `expired` once one holds. Nothing here is specific to a host.

`HumanItemExpiryCondition` is a JSON object tagged by `when`; each variant takes an
optional nonblank `reason`, which is what an expiry by it records:

- `{"when":"time","at":"<RFC 3339>"}` or `{"when":"time","after_seconds":<positive integer>}`,
  exactly one of the two. A stored item always holds `at`: `after_seconds` is resolved at
  the raise as the raise time plus that many seconds — for a human node's metadata when
  the node's item is raised, and for a phase hook when the phase raises.
- `{"when":"run","run":"<run id>","on":"settled"|"ended"}` (`HumanItemRunEnding`).
  `settled` holds once every node of the run is done; `ended` once the run has reached any
  ending — settled, ended failed, ended unfinished or ended stopped.
- `{"when":"node","run":"<run id>","node":"<node id>"}` holds once that node has a
  settlement of any outcome (`done`, `failed` or `skipped`); the run may be other than the
  raiser's.
- `{"when":"check","command":["<program>", "<args>"...],"cwd":"<absolute path>","timeout_seconds":<1..=60>,"interval_seconds":<10..=86400>}`.
  `command` is non-empty and its program nonblank. `cwd`, `timeout_seconds` and
  `interval_seconds` are optional, defaulting to the raising process's working directory
  (stored absolute), 10 and 60.

Absent any `reason`, the engine records its own words naming the condition: the time
reached, the run and how it ended, the node and its outcome, or the check's program; a
check's own printed `reason` comes first.

`expiry: [HumanItemExpiryCondition]` — 1 to 8 conditions, default empty and omitted when
empty — is an optional field of `HumanItemInput` (what `raise --input` reads), `HumanItem`,
`HumanItemMetadata` (a plan's `onepipeline.human_item`, which the plan loader refuses
malformed naming the node and the field `human_item`, at `plan check`, at launch and on
live edits; plan schema stays 3) and each `human_items.hooks[]` entry, validated at load
like the rest of a hook. Any one condition holding expires the item. Raising an open
item's dedup key again with a different `expiry` updates that item as a changed title does.

`HumanItemState` gains `expired` and `HumanItemEventAction` gains `human-item-expired`, so
`EVENT_KINDS` holds eight. An expired item's resolution is `{actor:"engine",
on_behalf_of:null, text:null, reason, condition}`, `reason` the expiry's and `condition`
the condition that held, as stored. `HumanItemResolution` gains the optional field
`condition`, present only on an expired item and omitted otherwise. `HumanItemFilter.state`
and `--state` accept `expired`. An expired item is never `is_blocking`. Reopen is
available for an expired item, except the item of a `kind: human` node, whose reopen stays
refused; reopening returns it to open with a null resolution and its holds back, and
clears its `expiry` to empty — the journal keeps the conditions it held — so a later sweep
leaves it open, and a later raise of its dedup key with an `expiry` arms it again.

`HumanItemView` and `HumanItemDetail` gain `checks: [HumanItemCheckStatus]`, omitted when
empty: one `{condition, last_run_at, outcome, detail}` per check condition that has run,
`condition` its index into `expiry`, `last_run_at` RFC 3339, `outcome`
`HumanItemCheckOutcome` `holds`, `not-yet` or `failed`, and `detail` null except on
`failed`, where it is the exit status of a check that exited other than 0, the signal that
stopped it, `the check could not be started: …`, `its working directory <path> does not
exist`, `the check timed out after N s`, or `its output was not one JSON object with a
boolean "expired"`, followed by at most the last 2048 bytes of its stderr.

`HumanItems::expire_due(&self) -> Result<HumanItemExpirySweep, HumanItemRefusal>` is the
one sweep. `HumanItemExpirySweep {expired: Vec<String>, checks_run: u32, checks_failed:
u32}` lists the ids it expired and the checks it ran. `query` and `show` sweep before they
answer — so every `list`, `report`, `show` and `watch`, and every consumer of those calls,
does — and so does each live run driver's pass, the earliest pending time condition and
the next due check waking its loop; a consumer may call it on its own cadence. Time, run and
node conditions are read in process, from the snapshot and the run states the store
already folds, with no subprocess.

A check is due once `interval_seconds` have passed since it last ran, and at once when it
never has. A due check is claimed in a private record beside the journal, `checks.json`,
written under the store's index lock; a check a live claim holds is run by no other
process, so each runs at most once per interval on the host however many readers sweep,
and a claim older than the check's timeout plus a 5-second grace is stale and claimed
again. The claimant runs it as argv with **no shell**, from its `cwd`, in that process's
environment plus `ONEPIPELINE_HUMAN_ITEM_ID`, the item's id. Exit codes alone never decide
the outcome: a check reports by exiting 0 and printing on standard output exactly one JSON
object, surrounding whitespace allowed — `{"expired": true, "reason"?: string}` holds and
expires the item, its printed `reason` recorded as printed unless it is blank or
whitespace only, which reads as absent; `{"expired": false}` is not yet; other keys are
ignored. Everything else is `failed` and leaves the item open with its failure on its
`checks`: any other exit, exit 1 included; a signal; a program that cannot be started; a
`cwd` that does not exist; its timeout, at which its process tree is stopped; and an exit 0
whose stdout is missing, is not exactly one JSON object, lacks a boolean `expired`, carries
a `reason` that is not a string, or runs past the 64 KiB the engine reads. A sweep runs the
checks it claimed concurrently and waits at most for the longest of their timeouts. Check
runs and outcomes live in that record and never in the journal: only an expiry is
journalled.

An expiry is one `human-item-expired` event written under the journal's append lock against
the item's open state. The item's work, plan or host hold is released, since holds derive
from the open state. The item of a `kind: human` node releases its step as a person's
dismissal does: a `drop` with `dependents: detach` carrying the expiry reason — never an
`attest`, so the node never settles done. The event reaches the owning session's
`human-items watch`, and each tied run as a `human-item` surface, exactly as a dismissal
does. With a `task_source`, an expired **task** is projected through `Engine::project_human`
as `dismissed` with the expiry reason, which the store closes as Cancelled (`NOT_PLANNED` on
GitHub Projects), never completed; questions are never projected.

`show` prints an item's conditions, each check's last outcome in the protocol's words —
expired (it printed `"expired": true`), not yet (it printed `"expired": false`) or failed
with its detail — and an expired item's condition and reason; `list` and `report` print an
open item's failed check under it. The `--sample` bundle takes expired items, `expiry` and
`checks` as data, and a sample does not sweep.

Records keep their versions: `HumanItem`, `HumanItemInput` and the sample bundle stay at
schema version 1 and `HumanItemEventPayload` at 2, because the store's rules refuse a field
or variant a reader does not know rather than reading past it. An item, journal, index or
sample bundle written before expiry reads unchanged, with no expiry, and an item with no
`expiry` serializes byte for byte as before; an older engine reading a record with
`expiry`, `condition`, `checks`, state `expired` or action `human-item-expired` refuses it,
as it refuses `choices`. The private read index moves to its version 3, which keeps each
run's node settlements and ending, so one an earlier build wrote is rebuilt from the journal
once. `run_ended`, the auto-resolution of an item whose step settled outside it, and the
host-condition probes are unchanged, and no item the engine raises carries an expiry of
its own.

```human-items-expiry-json
{
  "conditions": [
    {"when": "time", "at": "2026-11-20T12:00:00Z", "reason": "The release window has passed"},
    {"when": "time", "after_seconds": 3600},
    {"when": "run", "run": "nightly-7", "on": "settled"},
    {"when": "run", "run": "nightly-7", "on": "ended"},
    {"when": "node", "run": "nightly-7", "node": "migrate"},
    {"when": "check", "command": ["/usr/local/bin/disk-free", "--above", "20G"], "cwd": "/srv/build", "timeout_seconds": 10, "interval_seconds": 60, "reason": "The disk has space again"}
  ],
  "view": {
    "item": {
      "schema_version": 1,
      "id": "hi-disk",
      "dedup_key": "disk-space",
      "kind": "question",
      "title": "Free disk space on the build host?",
      "body": "The build volume is nearly full.",
      "priority": "high",
      "owner": {"session": "manager-1", "run": null, "plan": null},
      "block": {"scope": "nothing"},
      "approval": null,
      "state": "expired",
      "resolution": {
        "actor": "engine",
        "on_behalf_of": null,
        "text": null,
        "reason": "/srv/build has 40G free",
        "condition": {"when": "check", "command": ["/usr/local/bin/disk-free", "--above", "20G"], "cwd": "/srv/build"}
      },
      "tracker": null,
      "expiry": [
        {"when": "time", "at": "2026-11-21T12:00:00Z"},
        {"when": "check", "command": ["/usr/local/bin/disk-free", "--above", "20G"], "cwd": "/srv/build"}
      ],
      "created_at": "2026-11-20T09:00:00.000Z",
      "updated_at": "2026-11-20T09:05:00.000Z"
    },
    "blocked": {"total": 0, "plans": []},
    "reopen": {"available": true, "reason": null},
    "checks": [
      {"condition": 1, "last_run_at": "2026-11-20T09:05:00.000Z", "outcome": "holds", "detail": null}
    ]
  },
  "failed": {"condition": 1, "last_run_at": "2026-11-20T09:04:00.000Z", "outcome": "failed", "detail": "the check exited with status 1"},
  "sweep": {"expired": ["hi-disk"], "checks_run": 1, "checks_failed": 0}
}
```

Every question a manager asks a person is a question item, offering choices where a few answers cover it, and a person may always answer in their own words. An asker that must block on its harness's own question tool, because it can do nothing useful until the answer arrives, raises the question as an item first and records the answer that tool returns on that item, acting for the person, so the item store stays the record of every question.

CLI (sample switch may precede or follow the subcommand; without it every verb
acts on the live store):

```text
onepipeline human-items --sample FILE raise --input FILE
onepipeline human-items --sample FILE list [--kind task|question] [--blocking yes|no] [--priority Critical|High|Medium|Low] [--state open|answered|completed|dismissed] [--session ID] [--run ID] [--plan ID] [--host] [--json]
onepipeline human-items --sample FILE show ID [--json]
onepipeline human-items --sample FILE answer ID [--choice CHOICE_ID] [--text TEXT] [--as manager|user]
onepipeline human-items --sample FILE answer-batch --input FILE [--as manager|user]
onepipeline human-items --sample FILE complete ID [--as manager|user]
onepipeline human-items --sample FILE dismiss ID [--reason TEXT] [--as manager|user]
onepipeline human-items --sample FILE reopen ID [--as manager|user]
onepipeline human-items --sample FILE note ID --text TEXT [--as manager|user]
onepipeline human-items --sample FILE report [same filters and --json as list]
```

`human-items --sample FILE` explicitly reads/writes a version-one fixture bundle
`{schema_version:1,items:[HumanItemDetail],approval_keys:{board_copy:key},approvals?:[...]}`.
The sample authority records `{approval:{board_copy,key},actor,on_behalf_of}` in
approvals before completing a design-review task, using its stored reference.
This evidence is fixture-only; it never invokes live approve-design. If its key
changed, completion refuses with “Re-read the current document”, dismisses the
obsolete task, and raises one replacement with the current key; stale approval is
never recorded. Repeating completion on the obsolete task creates no replacement.
Reopening a design-review task the fixture completed takes its record back out of
approvals: the fixture authority is the undo of whatever it recorded, and refuses a
version it no longer holds.
Sample bundles reject duplicate item ids/dedup keys and inconsistent impact counts,
node lists, previews or reopen; previews contain at most the first three nodes.
detail.nodes is grouped by blocked.plans in that order: each group has that
plan's count nodes, and each plan's preview is the first three nodes of its group.
This deterministic ordering applies to the contract and to sample bundles alike.
Resolution clears stored current impact. Sample mutation receipts and event ids
are sample-only.

**Phases.** `raise --phase PHASE --context FILE` expands the configured hook for
PHASE once, at the engine boundary, against a context `{owner, dedup_key, node?,
vars?, approval?, tickets?}` that is data only: the item's dedup key is
`phase:PHASE:<dedup_key>`, `{{ name }}` in the title and body expands a context
variable, and an expansion that is not a valid item is refused before anything is
written. A plain `raise --input` carrying an approval reference is refused: only a
configured phase raises a task that completes through an approval authority. A
`ticket_review` hook raises one task over `tickets: [{id, url, priority}]`,
deduplicated by id with the final priority, every link grouped under Critical,
High, Medium, Low or a separate “No priority”; no task when there are none (an
open one is retired). Its priority is exactly: any urgent ticket, urgent;
otherwise three or more high, high; otherwise only low tickets plus at most one
medium, low; otherwise medium — a ticket with no usable priority counting as
medium, and raising one non-blocking finding to the owner naming every such
ticket. Running a phase again updates its one task.

**Approval.** Completing a task whose phase names an adapter runs that configured
command — never one an item or a caller names — with
`{board_copy,key,actor,on_behalf_of}` from the stored approval on standard input.
The adapter revalidates and answers `{board_copy,key}`: the stored key means it
recorded exactly approve-design's record and the task completes; another key
means the document changed and it recorded nothing, so completion refuses with
“Re-read the current document”, dismisses the obsolete task and raises one
replacement for the reported version; any other answer or a nonzero exit leaves
the task open. A manager completes on a user's behalf only after approval in that
manager's chat, and the receipt records both.

Reopening a completed task that carries an approval runs its phase's adapter's `undo`
with the same standard input as completion, `{board_copy,key,actor,on_behalf_of}`. Exit
0 with `{board_copy,key}` naming the stored version means undone, and the item reopens.
A nonzero exit or any other answer refuses the reopen as Conflict, with the script's
standard error as the reason; the item stays completed and no event is written. A
script must be idempotent, since a crash after it succeeds leaves the item completed
and a retry runs it again.

**Plan-owned approvals.** *Recorded as an amendment on the ruling of the planner who owns
this contract, with the approved text above unedited; manager ruling `a0` fixes its reopen
and replacement rules, and entry 180 of `docs/contract-divergences.md` records what this
build decided beyond that text.* A plan's `onepipeline.human_item` takes optional
`approval`, `{adapter, board_copy, key, choice?}`, all strings, default absent and omitted
when absent. `adapter` names an entry of the host's `human_items.approval_adapters` and is
never a command: the command a resolution runs always comes from host configuration.
`board_copy` and `key` are an opaque reference, each nonblank, and each may quote a step's
published output as `${steps.<node>.<output>}` under the rules *Step outputs and the items
that quote them* states; `adapter` and `choice` are read as written. A `question` states
`choice`, the id of one of its own `choices`; a `task` states none, and its completion is
its approval. The plan loader refuses, naming the node and the field `human_item`, a blank
`adapter`, `board_copy` or `key`, a question with no `choice` or one it does not offer, a
task with a `choice`, a quoted step that is not one of the node's `deps`, and any other
field. `HumanItemMetadata` gains the public field `approval:
Option<HumanItemMetadataApproval>`, so a consumer building it with a struct literal adds
`approval: None`.

The engine raises the node's item with the reference substituted, as `approval:
{board_copy, key}`, and with the binding beside it as `approval_action: {adapter,
choice?}` — `HumanItemApprovalAction`, optional on `HumanItem` and `HumanItemInput`,
omitted when absent, so every record written before it reads unchanged and an item without
it serializes byte for byte as before. A question carries an `approval` only with an
`approval_action` whose `choice` is one of its `choices`; a task's `approval_action` has no
`choice`; and an `approval_action` requires the `approval` it acts on. A raise naming
one from outside the engine is refused, since it names the `approval` such a raise may
not. No item
is raised, the step waits, and the planner is told once through the `human-item-unraised`
surface, when a quoted output was not published, when `board_copy` or `key` is blank once
substituted, or when the host configures no adapter of that name. An item with no
`approval_action` keeps the adapter its phase's hook names.

Only the approval asks the adapter: completing the task, or answering the question with
the bound `choice`, with or without text beside it. The adapter runs before anything
records the answer or completion and before the step is attested, on the standard input
and output **Approval** states, unchanged: the stored key back means it recorded the
approval, and the resolution is recorded and the step attested; another key means the
reference moved on and nothing was approved; a nonzero exit or any other answer leaves the
item open. An entry of an `answer-batch` that approves asks the adapter as a single answer
does, and one the adapter refuses is refused alone. Any other answer to such a question —
another choice, or free text alone — is a request for revision: it is recorded as
answered, asks no adapter, and does not attest the step.

*A changed key replaces the item and keeps the step waiting.* The resolution is refused
with “Re-read the current document”, the obsolete item is dismissed with that reason, and
one replacement is raised under the obsolete item's dedup key followed by `:` and the
reported key, carrying the reported `{board_copy, key}` and the obsolete item's kind,
title, body, choices, priority, owner, block, `approval_action` and expiry. The
replacement stands for the step from then on, across a driver's restart: the obsolete
item's dismissal neither attests nor drops the step, and the replacement holds what the
obsolete item held.

*A direct `attest` cannot stand in for the adapter.* An `attest` of a node whose
`human_item` states an `approval` — from `onepipeline attest`, a `reply`, or the engine's
own release — is refused unless the item standing for the node records that approval: a
completed task, or a question answered with its bound `choice`. It is refused when nothing
was asked of the adapter, when the adapter refused, after a request for revision, and in a
run whose configuration enables no human items.

*Reopen.* *Amended on a later manager ruling `a0`, which replaces the earlier rule that
such an item reopens only while its step is unattested; entry 180 of
`docs/contract-divergences.md` records the amendment.* Where the rule above refuses every
answered question and every human node's item, the item of such a node reopens as follows.
A recorded approval — an `answered` or `completed` item carrying `approval` and an
`approval_action`, whose resolution is that approval — reopens through its adapter's
`undo`, run with the stored `{board_copy, key, actor, on_behalf_of}`, **whether or not its
step is attested**. On success the item returns to `open` with a null resolution and
`human-item-reopened` is journalled; the attestation stays, and the engine takes none back:
no node state, dependent or run settlement changes. An `undo` that refuses or fails, or an
adapter declaring none, leaves the item resolved and says why. A request for revision on a
step not yet attested reopens with no script run, since the adapter recorded nothing. A
reopened item keeps its `approval` and `approval_action`; while its step is unattested, the
step is again refused an `attest`.

*Approving again.* A reopened item is approved as it was the first time: answering it with
its bound `choice`, or completing the task, runs the adapter's `command`, where the stored
key back records the approval and another key refuses, dismisses the item and raises a
replacement. Where the step is already attested, the recorded approval attests nothing
more: no command reaches the run and no second `human-attested` is journalled for the node.
Dismissing such a reopened item likewise drops nothing: the attested step stays as it is.
A reopened approval, or its replacement, standing for an attested step is not resolved by
a driver as a step settled outside its item.

*After the run ends.* A run's end dismisses no `answered` or `completed` approval item, nor
a reopened one standing for an attested step. Reopen and the later approval both work after
the run that raised the item has ended, through `human-items reopen`, `human-items answer`
and `complete`, and `HumanItems::apply`. Every view's and receipt's `reopen` says what a
`reopen` would then do. An item with no `approval_action` keeps the reopen rules above,
among them that an answered question cannot be reopened.

A reopen and an `attest` of the same step are decided in one order: the `attest` is judged
again where it is recorded, under the lock the reopen judges the step and runs its `undo`
under, so an `attest` accepted while the approval stood and overtaken by that reopen is
refused and journalled `edit-rejected`, and one recorded first stands, the reopen then
withdrawing the approval and leaving the attestation in place.

Records keep their versions, as they did for `choices` and `expiry`: `HumanItem` and
`HumanItemInput` stay at schema version 1 and the plan schema at 3, an item, journal,
index or plan written before this reads unchanged, and an older engine reading a record
with `approval_action`, or a plan with `approval`, refuses it rather than reading past it.

The fenced block shows a question's and a task's metadata, the item the question's node
raises, the replacement a changed key raises for it, and the adapter's standard input and
output.

```human-items-plan-approval-json
{
  "question": {
    "kind": "question",
    "priority": "high",
    "title": "Approve the document?",
    "body": "Read ${steps.copy.board} and decide.",
    "choices": [
      {"id": "approve", "title": "Approve", "description": "It is right as written."},
      {"id": "revise", "title": "Revise", "description": "It needs another pass."}
    ],
    "approval": {"adapter": "authority", "board_copy": "${steps.copy.board}", "key": "${steps.copy.version}", "choice": "approve"}
  },
  "task": {
    "kind": "task",
    "priority": "high",
    "title": "Sign the document",
    "body": "Read it and sign it.",
    "approval": {"adapter": "authority", "board_copy": "board:doc", "key": "v1"}
  },
  "item": {
    "schema_version": 1,
    "id": "hi-approve",
    "dedup_key": "run:nightly-7#approve",
    "kind": "question",
    "title": "Approve the document?",
    "body": "Read board:doc and decide.",
    "choices": [
      {"id": "approve", "title": "Approve", "description": "It is right as written."},
      {"id": "revise", "title": "Revise", "description": "It needs another pass."}
    ],
    "priority": "high",
    "owner": {"session": "manager-1", "run": "nightly-7", "plan": "plans:nightly"},
    "block": {"scope": "work", "run": "nightly-7", "node": "approve"},
    "approval": {"board_copy": "board:doc", "key": "v1"},
    "approval_action": {"adapter": "authority", "choice": "approve"},
    "state": "open",
    "resolution": null,
    "tracker": null,
    "created_at": "2026-11-20T09:00:00.000Z",
    "updated_at": "2026-11-20T09:00:00.000Z"
  },
  "replacement": {
    "schema_version": 1,
    "id": "hi-approve-v2",
    "dedup_key": "run:nightly-7#approve:v2",
    "kind": "question",
    "title": "Approve the document?",
    "body": "Read board:doc and decide.",
    "choices": [
      {"id": "approve", "title": "Approve", "description": "It is right as written."},
      {"id": "revise", "title": "Revise", "description": "It needs another pass."}
    ],
    "priority": "high",
    "owner": {"session": "manager-1", "run": "nightly-7", "plan": "plans:nightly"},
    "block": {"scope": "work", "run": "nightly-7", "node": "approve"},
    "approval": {"board_copy": "board:doc", "key": "v2"},
    "approval_action": {"adapter": "authority", "choice": "approve"},
    "state": "open",
    "resolution": null,
    "tracker": null,
    "created_at": "2026-11-20T09:05:00.000Z",
    "updated_at": "2026-11-20T09:05:00.000Z"
  },
  "adapter_input": {"board_copy": "board:doc", "key": "v1", "actor": "session:desk", "on_behalf_of": "user:ada"},
  "adapter_output": {"board_copy": "board:doc", "key": "v1"}
}
```

**Runs.** Every `kind: human` node that becomes eligible gets exactly one item,
dedup key `run:<run>#<node>`, blocking `work {run,node}`, owned by the launch's
session, run and plan (the launched project). Only open blocks hold dispatch, and
only dispatch: nothing holds none; work holds the bound node (unless it is the
human step itself) and everything downstream, leaving unrelated branches running;
plan holds every undispatched node of that plan; host holds every undispatched
node on the host. Running work is never stopped; overlapping holds compose. An
answer or completion attests the human step once; a dismissal drops it with
dependents detached, carrying the reason when one was given — never a skip or an
attestation. When a run settles, is ended by its planner dropping its remaining
work, or is stopped, every open item holding that run's work or plan is dismissed
with reason “the run ended” by actor `engine`;
host holds and items holding nothing survive. A run waiting on a person has not
ended. Ending a session creates no display state. No run takes the id
`human-items`, the store's own directory beside the runs.

**Delivery.** Each journal record is carried, as the same envelope, onto one
`onemessagebus` queue per owning session; `onepipeline human-items watch
[--session ID] [--timeout SECONDS]` prints what that session has not printed and
commits its cursor only after printing, exiting 5 when nothing was pending. Every
event of one batch is printed in the same invocation, in `seq` order, because a carry
moves a batch's records onto the owner queue together: a watch that finds one finds
all, and never returns having printed part of one. A record not yet carried is carried by the next writer or watch, so a resolution
made while its owner is disconnected reaches the owner's next watch exactly once.

`owner.session` is refused blank at raise, so an item "with no owner" is one whose
owning session has no watcher: its event stays queued for that session, and reaches a
manager through a tied run as below.

**Reaching a manager watching a run.** Each human-item-answered, -completed, -dismissed,
-reopened and -noted event not written by actor `engine` is also carried as a non-blocking planner
surface of kind `human-item`, naming the item's id and title, the action, the actor and
any text or reason, onto the channel of every run that has not ended and is tied to it:
`owner.run`; `block.work.run`; for `block.plan`, the runs of that plan; for `block: host`,
every such run. Its `source` is the event's id, and where a run's publication boundary
refuses that text the surface names only the id, the action and the actor. Each event is
carried to each run once, across retried carries and an adopted driver, by the same
carry that fills the owner queues, so the writer may be a browser server or a CLI with
no driver of its own; a run's driver also carries what it finds its journal holds and
delivery has not reached. A batch is one surface per tied run, listing every answer of
that batch whose item is tied to that run, each naming the item's id and title, its
choice's title and id, and its text; its `source` is the batch id, and where the run's
publication boundary refuses that text the surface names only the ids, the action and
the actor. A channel that refuses its surface is said on standard error,
keeps it owed for the next carry, and holds nobody else's events back.

Event kinds: human-item-raised, human-item-answered, human-item-completed,
human-item-dismissed, human-item-auto-resolved, human-item-reopened, human-item-noted.
Each generic onemessagebus
Envelope kind/payload transports HumanItemEventPayload
`{schema_version:2,item_id,owner:{session,run,plan},action,item,resolution,by?,batch?}`,
written at schema version 2 and read at 1 too, every version 1 event reading as the
manager's;
action is HumanItemEventAction, a closed string enum with those same seven event
kind spellings; unknown action ids are refused. The action matches the item's
state, and item_id, owner and resolution match their copies in the item;
no new bus domain types. Engine resolutions are human-item-auto-resolved. `by` is
HumanItemEventBy `{actor,on_behalf_of,provenance?}`, set only on human-item-reopened and
human-item-noted and absent from every other kind's serialized record, because neither
`resolution.actor` nor a null resolution says who took that action. `batch` is
HumanItemEventBatch `{id,size}`, set on every human-item-answered event of a batch,
`size` the number of answers it recorded, and absent otherwise.

Text and browser priorities are Critical, High, Medium, Low; Critical serializes
as urgent. Wire priorities remain urgent/high/medium/low; none and P1/P2/P3 are
refused. Critical means drop everything for complete development disruption or
critical production journeys down with only a human able to fix. High means
substantial development outage, less significant journeys impaired or partial
critical-journey outage needing a human. Medium means significant lifecycle or
experience decisions; Low means everything else. Bodies are pithy and contain
only needed input; question titles ask at high level, task titles say what to do.
Plans state `onepipeline.human_item` with an explicit priority on every human node.

User-facing filters are kind, blocking, priority, state and Source (session/run/
plan identifiers or host). Scope stays in the engine record and is never a
filter or column. Source is plan/run, manager session for a question outside a
run, or host. No owner-ended label/filter/fixture is provided. List and report
print every full body beneath compact metadata, including questions; report is
the one printable manager report, counting and grouping blocking items first.
Blocking items say “blocks N steps in <plan>”, “blocks all of <plan>” or “blocks
all work on this host”; detail enumerates every blocked step.

```human-items-json
{
  "schema_version": 1,
  "items": [
    {
      "item": {
        "schema_version": 1,
        "id": "item-1",
        "dedup_key": "sample-1",
        "kind": "task",
        "title": "Restore the build service",
        "body": "Restart the unavailable build service.",
        "priority": "urgent",
        "owner": {
          "session": "manager",
          "run": null,
          "plan": null
        },
        "block": {
          "scope": "host"
        },
        "state": "open",
        "resolution": null,
        "approval": null,
        "tracker": null,
        "created_at": "2026-10-29T00:00:00Z",
        "updated_at": "2026-10-29T00:00:00Z"
      },
      "blocked": {
        "total": 5,
        "plans": [
          {
            "plan": "plan-1",
            "count": 5,
            "preview": [
              {
                "run": "run-1",
                "node": "step-0",
                "title": "Step 0"
              },
              {
                "run": "run-1",
                "node": "step-1",
                "title": "Step 1"
              },
              {
                "run": "run-1",
                "node": "step-2",
                "title": "Step 2"
              }
            ]
          }
        ]
      },
      "nodes": [
        {
          "run": "run-1",
          "node": "step-0",
          "title": "Step 0"
        },
        {
          "run": "run-1",
          "node": "step-1",
          "title": "Step 1"
        },
        {
          "run": "run-1",
          "node": "step-2",
          "title": "Step 2"
        },
        {
          "run": "run-1",
          "node": "step-3",
          "title": "Step 3"
        },
        {
          "run": "run-1",
          "node": "step-4",
          "title": "Step 4"
        }
      ],
      "reopen": {
        "available": false,
        "reason": "the item is open, so there is nothing to reopen"
      }
    },
    {
      "item": {
        "schema_version": 1,
        "id": "item-2",
        "dedup_key": "sample-2",
        "kind": "question",
        "title": "Which rollout should we use?",
        "body": "Choose the gradual or immediate rollout.",
        "choices": [
          {
            "id": "gradual",
            "title": "Gradual rollout",
            "description": "Ten percent first, then **everyone**."
          },
          {
            "id": "all-at-once",
            "title": "All at once",
            "description": "Everyone at the same moment."
          }
        ],
        "priority": "high",
        "owner": {
          "session": "manager",
          "run": "run-1",
          "plan": "plan-1"
        },
        "block": {
          "scope": "work",
          "run": "run-1",
          "node": "build"
        },
        "state": "open",
        "resolution": null,
        "approval": null,
        "tracker": null,
        "created_at": "2026-10-29T00:00:01Z",
        "updated_at": "2026-10-29T00:00:01Z"
      },
      "blocked": {
        "total": 5,
        "plans": [
          {
            "plan": "plan-1",
            "count": 5,
            "preview": [
              {
                "run": "run-1",
                "node": "step-0",
                "title": "Step 0"
              },
              {
                "run": "run-1",
                "node": "step-1",
                "title": "Step 1"
              },
              {
                "run": "run-1",
                "node": "step-2",
                "title": "Step 2"
              }
            ]
          }
        ]
      },
      "nodes": [
        {
          "run": "run-1",
          "node": "step-0",
          "title": "Step 0"
        },
        {
          "run": "run-1",
          "node": "step-1",
          "title": "Step 1"
        },
        {
          "run": "run-1",
          "node": "step-2",
          "title": "Step 2"
        },
        {
          "run": "run-1",
          "node": "step-3",
          "title": "Step 3"
        },
        {
          "run": "run-1",
          "node": "step-4",
          "title": "Step 4"
        }
      ],
      "reopen": {
        "available": false,
        "reason": "the item is open, so there is nothing to reopen"
      }
    },
    {
      "item": {
        "schema_version": 1,
        "id": "item-3",
        "dedup_key": "sample-3",
        "kind": "task",
        "title": "Review the design",
        "body": "Read the design and confirm it in chat.",
        "priority": "medium",
        "owner": {
          "session": "manager",
          "run": "run-1",
          "plan": "plan-1"
        },
        "block": {
          "scope": "plan",
          "plan": "plan-1"
        },
        "state": "open",
        "resolution": null,
        "approval": {
          "board_copy": "design.md",
          "key": "v1"
        },
        "tracker": null,
        "created_at": "2026-10-29T00:00:02Z",
        "updated_at": "2026-10-29T00:00:02Z"
      },
      "blocked": {
        "total": 5,
        "plans": [
          {
            "plan": "plan-1",
            "count": 5,
            "preview": [
              {
                "run": "run-1",
                "node": "step-0",
                "title": "Step 0"
              },
              {
                "run": "run-1",
                "node": "step-1",
                "title": "Step 1"
              },
              {
                "run": "run-1",
                "node": "step-2",
                "title": "Step 2"
              }
            ]
          }
        ]
      },
      "nodes": [
        {
          "run": "run-1",
          "node": "step-0",
          "title": "Step 0"
        },
        {
          "run": "run-1",
          "node": "step-1",
          "title": "Step 1"
        },
        {
          "run": "run-1",
          "node": "step-2",
          "title": "Step 2"
        },
        {
          "run": "run-1",
          "node": "step-3",
          "title": "Step 3"
        },
        {
          "run": "run-1",
          "node": "step-4",
          "title": "Step 4"
        }
      ],
      "reopen": {
        "available": false,
        "reason": "the item is open, so there is nothing to reopen"
      }
    },
    {
      "item": {
        "schema_version": 1,
        "id": "item-4",
        "dedup_key": "sample-4",
        "kind": "question",
        "title": "Which name fits?",
        "body": "Choose a name for the release.",
        "priority": "low",
        "owner": {
          "session": "manager",
          "run": null,
          "plan": null
        },
        "block": {
          "scope": "nothing"
        },
        "state": "open",
        "resolution": null,
        "approval": null,
        "tracker": null,
        "created_at": "2026-10-29T00:00:03Z",
        "updated_at": "2026-10-29T00:00:03Z"
      },
      "blocked": {
        "total": 0,
        "plans": []
      },
      "nodes": [],
      "reopen": {
        "available": false,
        "reason": "the item is open, so there is nothing to reopen"
      }
    }
  ],
  "approval_keys": {
    "design.md": "v1"
  }
}
```
