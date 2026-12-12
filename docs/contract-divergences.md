# Where the code and the contract diverge

The contract is committed **verbatim as approved** and is never edited to match
the code. Where it cannot be compiled exactly as written, the
code takes the nearest thing that does exist, and the divergence is recorded
here as a proposal for the planner who owns the contract. Nothing on this list is
resolved unilaterally.

Entries **1–9, 23–32, 34, 74, 75, 77, 78, 79, 81, 82, 83, 89, 91, 94, 96, 97, 99, 100, 102, 106, 107, 117, 135 and 139** have since been **ruled on by the planner who
owns the contract**, and `docs/contract.md` was amended to carry each ruling. They stay
for the record: each states what diverged, what was ruled, and where the amended
contract now says it.

Entry **155** is **accepted** by that planner with `docs/contract.md` left unedited: it
records the ruling and names, by line, each approved passage it supersedes.

Entries **10–22, 33, 35–40, 46–73, 76, 80, 84–88, 92, 93, 95, 98, 111, 113–115, 117, 119–127 are open**, except **52**, which entry 60
supersedes: that proposal added a second manager-note op beside `context`, and 60
collapses the two into one, so the shape lives in 60 and 52 keeps only the
history that produced it. Each open entry states what the code does today and the
proposal it is waiting on. Most are questions for a *producer* rather than for
this crate, because `oneagentgraph` and `onevcs` are independent tools that expose
general integration hooks only and nothing in them may know about this one; the
rest — 36 to 40, 46 to 73, 80, 84 to 88, 92, 93, 95, 98, 111, 113 to 115, 117, 119–127 — are for the planner who owns the contract, and
name the sentence in it they would change. Entry 40 is for both: its plan-schema and event-kind
halves are the contract owner's, and the two things it could not compile are
`onevcs`'s. Entry 76 is for `onemessagebus` and for a node of this crate's own. An
open entry is recorded here and never resolved from this repository.

## 1. `ResolvedGraphRef` is not a type `oneagentgraph` exports — RESOLVED

**Ruling: accept `ConfigRef`; the contract names it. No new type in
`oneagentgraph`.**

The contract's `DispatchRequest` declared:

```rust
pub graph: ResolvedGraphRef,   // content-addressed node-scope agent-graph config (oneagentgraph type)
```

`oneagentgraph` exports no `ResolvedGraphRef`. The type matching the comment is
[`oneagentgraph::config::ConfigRef`](https://github.com/nickderobertis/oneagentgraph/blob/main/src/config.rs)
— "a filesystem path, or an `https` URL that is fetched, checksummed, and
recorded content-addressed in the run record so replay never depends on the URL
staying stable." `ConfigRef` is what the code uses, in `DispatchRequest::graph`
and in a plan node's `agent_graph`.

The proposal asked whether a `ResolvedGraphRef` — the fetched content plus its
digest, as distinct from the *reference* a config is written as — was intended
as a second type. It was not: the contract's seam sketch now declares
`pub graph: ConfigRef`, and neither repository grows another type for it.

## 2. `SessionSpec` is not a type `onevcs` exports — RESOLVED

**Ruling: accept `SessionRequest`; the caller asks, the executing machine
opens.**

The contract's `WorkspaceSpec` declared:

```rust
pub workspace: WorkspaceSpec,  // Path(PathBuf) | VcsSession(SessionSpec: onevcs type)
```

`onevcs` exports no `SessionSpec`. Its type for *asking* for a session is
[`onevcs::SessionRequest`](https://github.com/nickderobertis/onevcs/blob/main/crates/onevcs/src/session.rs)
— repo, branch, base, execution checkout — which is exactly what
`WorkspaceSpec::VcsSession` carries, since the contract says the machine running
the dispatch is the one that opens the session. (`onevcs::Session` is the *opened*
session, which the dispatching machine never holds.) `SessionRequest` is what the
code uses, and what the amended contract names; the surrounding sentence now says
the request carries the ask and never an opened session.

## 3. `DispatchOutcome` has no specified fields — RESOLVED

**Ruling: accept the four fields and state them; keep the struct
`#[non_exhaustive]`, and keep `tests/contract.rs` gating the prose.**

The contract named `DispatchOutcome` as `DispatchHandle::wait`'s success value
but said nothing about what it carries.

It carries four fields, each one a thing a caller **cannot** recover from the
relayed event stream:

```rust
pub struct DispatchOutcome {
    pub succeeded: bool,
    pub detail: String,
    pub session: Option<String>,
    pub branch: Option<String>,
}
```

`succeeded` and `detail` are the settlement itself — a stream of turns does not
say whether the dispatch ended well, and a node has to settle `done` or
`failed`. `session` and `branch` follow from the contract's own statement that
`WorkspaceSpec::VcsSession` means *the machine running the dispatch opens the
session there*: the caller never opened it, so publication has no token unless
the outcome hands one back.

The contract's seam sketch now declares all four under `#[non_exhaustive]`, so
naming more later stays additive. `tests/contract.rs` reads the struct's
declaration and gates it against both documents, so neither can drift from what
`DispatchOutcome` actually carries.

## 4. The rules grammar spells one predicate but describes two families — RESOLVED

**Ruling: state both predicate families explicitly, and what each matches on.**

The contract called the rules "ordered predicates over capacity **and node
labels**", and its example spelled exactly one:

```yaml
rules:
  - when: {executor_has_capacity: local}
    use: local
```

`when` is a *mapping*, so `Predicate` is compiled as a struct rather than a
one-variant enum — which also makes a second condition a second field, read as
"all of these hold". The label family's key name and matching semantics were the
contract's to settle, and it has settled them: `node_label: {KEY: VALUE, ...}`
matches the node's own reserved labels (`run_id`, `round`, `node`, `persona`) by
exact string equality, never a glob or a pattern; several conditions in one
`when` conjoin; and a `when` naming neither family — or naming `step`, which no
executor choice can see, because the choice is made once per node before any step
runs — is refused at load rather than left as a rule that silently never fires. `Predicate` carries both fields,
and the shipped default rules are unchanged — the capacity family alone is what
a single-executor host needs.

## 5. `min_free_mem: 2GiB` is carried as its string — RESOLVED

**Ruling: accept `String` plus a validated unit list; the contract states the
units. Refusing an unknown unit at load is correct.**

`ExecutorEntry::min_free_mem` is a `String`, holding `2GiB` as the contract's
example writes it, and `rules::bytes_of` reads it as a byte count where the
evaluator needs one.

The field stays a `String` on the type rather than becoming a `u64`, because the
contract fixes the *wire* syntax and a parsed field would make the type unable to
round-trip what a rules file wrote. `bytes_of` accepts exactly the units the
contract now spells — `B`, `KiB`, `MiB`, `GiB`, `TiB`, and a bare byte count.

A unit outside that list is **refused when the rules file loads**, naming the
executor and the list. Read leniently it would mean *no limit at all*, so the one
file written to keep dispatches off an exhausted host would be the file that
removed the bound — and a rules file is external input, which this crate
validates at its boundary rather than at the first dispatch. The contract now
states both the unit list and the refusal, so a rules file naming `2GB` is
refused against a documented vocabulary rather than against this
implementation's reading of the one example.

## 6. `onepipeline`'s own event kinds are not enumerated — RESOLVED

**Ruling: enumerate them, and narrow the type to an enum. Cross-source kinds stay
strings.**

The contract fixed the merged stream as "envelope NDJSON" and named the three
sources it merges, but enumerated no event kinds for this library — unlike the
sibling contracts, which each enumerate their own. `EventKind` was therefore the
wire string for everything this crate wrote as well as everything it relayed.

The contract now lists this library's nineteen kinds, and
[`event::PipelineKind`](../src/event.rs) is the enum of exactly those:
`Journal::emit` takes one, so a kind this crate emits cannot be a typo, and every
reader folds through `PipelineKind::from_wire`. A **relayed** envelope keeps its
producer's kind as `EventKind`'s wire string, because an enum there would reject
a kind a newer sibling already produces.

## 7. `resume` cannot say how much of a preserved branch survives — RESOLVED

**Ruling: accept the proposal. `resume` names the completed steps a preserved
branch carries, and a checkpoint must be a commit reachable on the remote.**

The plan schema is "v7 node shapes unchanged", and `resume` is one of them. The
shape originally compiled here was the two fields a continuation cannot do
without:

```rust
pub struct Resume {
    pub branch: String,
    pub checkpoint: Option<String>,
}
```

`ai-orchestrator`'s own `Resume` carries four more — `completed_steps`, `mode`,
`base_branch`, and `pr_base` — and one of them decides real behaviour. Its
lifecycle splits the preserved branch by *what the merge path refused*
(`orchestrator/lifecycle.py`, `REJECTED_CONTENT_OUTCOMES`): a gate that rejected
the **content** clears `completed_steps`, because republishing the identical tree
would be refused identically, while a publication that failed for any other
reason keeps them and re-runs only what is left.

`Resume` now carries `completed_steps`, and a continuation skips exactly the
steps it names. An absent or empty list re-runs the whole workstream, which is
the safe direction: work is repeated, never skipped or lost. The contract also
now states what a `checkpoint` is — a commit reachable on the remote, because the
machine that continues a node is not the machine that made it. The
content/non-content split that decides *when* `completed_steps` is cleared stays
with the library that knows what its merge path refused, which is `onevcs`; this
crate carries forward what the round it folded actually finished.

## 8. Cross-DAG edges are named by the schema and nowhere else — RESOLVED

**Ruling: adopt `ai-orchestrator`'s semantics and state them, including
blocked-not-failed and reported-not-rerun.**

The contract named the feature once, in the plan-schema sentence: "cross-DAG
`run:<id>#<node>` refs". That fixed the *syntax* and nothing else. It did not
say what resolves an edge, what an unresolvable one does, or what either records
— and an edge that is only syntax is inert, because a reference nothing resolves
blocks its consumer for ever.

The semantics implemented are `ai-orchestrator`'s, which
`docs/orchestration.md` states and which this crate's task named as the source
being preserved. The contract now states all four:

- An edge resolves by reading the referenced run's ledger. Only a `node-settled`
  of `done` satisfies it; an unknown run, a node that has not settled, and one
  that settled `failed` or `skipped` all leave the consumer **blocked**, never
  failed, because the upstream may still arrive.
- Resolution is re-read on every reconcile pass and afresh in every later round,
  so an upstream that arrives after a consumer was blocked starts it in the next
  round rather than parking the run.
- On first resolution the consumer records how far the upstream had got
  (`cross-dag-satisfied`, `{dependency, last_seq}`). If the upstream passes that
  point afterwards the consumer reports it once per consumer
  (`upstream-modified`, `{dependency, captured_last_seq, observed_last_seq}`)
  and **does not re-run**: the work was correct when it was done, and repeating
  it is the planner's judgement.
- `last_seq` is the count of records in the upstream's merged store. A run is
  written by several processes, so no single stream's `seq` describes it.

Both kinds are `onepipeline`'s own, and divergence 6 now enumerates them.

## 9. The views were not the 1:1 port the contract claimed — RESOLVED

**Ruling: state what the views actually report. The buckets are the eight
`ai-orchestrator` carries, and `usage` exists.**

The contract said "Views (CLI, semantics ported 1:1) … WALL buckets that sum
exactly", and they were not ported 1:1:

- `BucketName` had four variants — `dispatching`, `awaiting-planner`,
  `awaiting-human`, `orchestrating` — where the wire and `ai-orchestrator` both
  carry eight, and the reduction was not recorded anywhere.
- `RunTelemetry` carried **no usage field at all**, while the module's own doc
  comment and the CLI's help both promised "session timing and usage".
- `status` said a node had been in flight for thirty-four minutes and nothing
  else, though `oneagentgraph` emits a bounded tool summary from both member
  kinds and this crate already relayed it into the journal unread.
- A lifecycle node's session stream was read once, immediately before `close`,
  so the whole publication — the longest wall-clock segment the node has —
  appeared in one batch when it was already over.
- There was no transcript verb, though the evidence a turn leaves behind is
  retained and named on every `member-settled`.

The contract now states each of these: the eight bucket names, the four usage
parties and their fields, the per-node activity readout, the followed session
stream, and `transcript`. `awaiting-planner` and `awaiting-human` are **not**
among the eight; the time they named lands in `scheduling`, whose definition now
says so. The telemetry document's `schema_version` went from `1` to `2`, because
a consumer filtering on `dispatching` finds no such bucket under `2`.

## 10. The merged stream does not say which side of a turn ran — OPEN

**Proposal (for `oneagentgraph`): stamp the conversation side on a turn, the way
`fallback-advanced` already carries `role: agent | judge`.**

The contract's eight buckets and four usage parties both distinguish the agent
side of a dispatch from the judge side supervising it. The *usage* split is
answerable — the onejudge report a member settles with carries
`telemetry.agent.usage` and `telemetry.judge.usage`, and this crate reads it
from the `report_path` the settlement names. The *timing* split is not: only the
agent side's tool events are streamed, and no `turn-started`, `turn-activity`, or
`turn-completed` says which side it belongs to.

So the `judge` **bucket** is served absent rather than as a zero, and the judge's
wall time is inside `agent` until a producer says otherwise.
`telemetry::of_run` already reads `payload.role` where one is stamped, so a
producer that adds it needs no change here. The `judge` **party** of `usage` is
populated today.

## 11. Nothing in this stack runs an LLM-lint pass — OPEN

**Proposal: leave `llmlint` absent until something produces it, or drop it from
the contract's party and bucket lists.**

The contract names `llmlint` as one of the four usage parties and one of the
eight buckets, because `ai-orchestrator` accounts for one. No member of the
shipped graphs runs an LLM-lint pass and no library in the stack reports one, so
both are served **absent**. That is deliberate and is the rule the contract
states — an unmeasured bucket must not read as a measured zero — but it means
two named slots are permanently empty until a producer fills them.

## 12. `turn-completed` spells its usage two ways — OPEN

**Proposal (for `oneagentgraph`): make the emitted payload and the declared type
agree.**

`oneagentgraph::event::TurnCompleted` declares `usage` as a struct spelling the
numbers `tokens_in`, `tokens_out`, `cache_read`, `cache_write`, `cost`,
`duration`. What the library actually emits is the onejudge report's own usage
object, which spells them `input_tokens`, `output_tokens`, `cache_read_tokens`,
`cache_write_tokens`, `cost_usd` — and that is what its own text renderer reads.

This crate reads **both** spellings. Picking one would leave a run whose
producer used the other reporting no usage at all, and on a host whose routine
failure mode is quota exhaustion a silently unaccounted run is worse than a
verbose reader.

For the same reason the retained report is read **structurally**, by field name,
rather than through the producing libraries' own types: it is a sibling's
artifact, and a stricter read would refuse a whole report over one field it did
not recognise and report nothing at all.

The report is also read out of **this run's own copy** rather than from the path
`report_path` names. `oneagentgraph` mints that path under a state root this
crate neither chooses nor can recompute: the constant naming the environment
variable lives in that library's `src/main.rs`, private to its binary, its
library exposes no accessor, an operator moves the root with a variable this
crate does not set, and a future executor stores the report on another machine
entirely. So there is no root to pin it to, and one pinned here would be this
crate re-declaring a sibling's config — refusing legitimate reports the moment
it was wrong, which for evidence is the wrong direction to fail in.

What there *is* instead is a moment when the path carries the producer's
authority: the envelope arriving on the stdout of a process this crate started.
The copy is taken there — refusing a name that is not the producing library's
own `REPORT_FILE`, a symlink, anything that is not a plain file, and anything
past a size bound — and every reader afterwards opens only that copy, at a name
derived from the settlement. A line forged into a journal afterwards reaches
nothing at all.

**Proposal (for `oneagentgraph`): expose the state root its binary resolves.**
A `pub fn state_dir(env) -> PathBuf` on the library, or the `STATE_DIR_ENV`
constant made public, would let this crate confine the ingest to a
producer-owned root as well — a second lock on the same door. It is a general
accessor for a location that library already computes, so nothing in it would
need to know this crate exists.

## 13. The contract names a command where the code makes a library call — OPEN

**Proposal: restate the merged-stream sentence in terms of the operation rather
than the CLI. What it promises is unchanged.**

The contract fixes how a lifecycle node's session reaches the merged stream:

> A lifecycle node's `onevcs` session is **followed** — `onevcs events TOKEN
> --follow` — from the moment there is a token until the session closes …

Every promise around that clause still holds exactly: the session is followed
from the moment there is a token until it closes, each envelope is stamped with
the node it belongs to, an enricher never rewrites a key the producer stamped,
and a follow that never started or that relayed nothing falls back to reading
the stream once. What is no longer true is the **mechanism named in the dash**:
`onevcs 0.2.1` publishes [`EventStream`], a cursor over one session's stream that
hands back typed envelopes attributed to the session that wrote them, so this
crate calls it rather than spawning `onevcs events` and parsing its stdout.

Nothing else in the contract names a `onevcs` command, and the same release made
`publish`, `session close`, and the session record library calls too — so the
four operations this crate performs are now four function calls and no
subprocess. The clause is the last place the composition is described as a
process boundary.

## 14. A second session on one repository destroys the first's workspace — OPEN

**Proposal (for `onevcs`): do not reclaim a run root whose session record is
`Open`.**

`Vcs::open_session` releases the occupancy lease it took before it returns, and
the next `open_session` on the same identity reclaims every run root whose lease
is free and whose clone holds no commit the origin lacks. A session that has been
opened and is *being worked in* — its worker has written files and committed
nothing yet — matches both, so opening a second session deletes the first's clone
and worktree outright. The first publication then fails with `cannot run git: No
such file or directory`, which is git refusing a working directory that is no
longer there.

The session record already says `Lifecycle::Open`, so the fact needed to skip it
is recorded; `reclaim` does not consult it. Nothing here can hold the lease
instead: `open_session` hands back a [`Session`], not a lease, and `adopt_session`
— the one call that claims one — commits whatever the worktree holds behind an
incomplete-step marker, which is not what a caller re-entering its own live
session means.

**What this crate does today.** A lifecycle node opens **one** session, and every
dispatch after the first runs in the worktree it handed back
(`WorkspaceSpec::Path`), so no second session is opened for one node. That is
also the only correct reading of the composition: a second session is a fresh
clone cut from the base, so a later step would see none of the earlier steps'
work and the `pr-author` dispatch — asked to *read this branch's diff* — would
read an empty one. Both were invisible while a scripted `onevcs` double answered
the same worktree for the same branch.

**Still reachable, and not fixable here:** two lifecycle nodes on one repository,
in flight at once, still reclaim each other. Their sessions are opened
independently and neither can hold a lease.

**Since `onevcs` 0.15.6 and 0.26.0, both halves are the sibling's.** 0.15.6 keeps
a run root a session record in state `open` names, which is the record-based
proof this entry asked for; 0.26.0's pool places a session on a warm slot that
is **never reclaimed** — a slot is idle iff no open record names it and its
maintenance claim is void, by that same proof — so two lifecycle nodes on one
pooled identity take two slots, or the second is refused (`PoolExhausted`) and
held by this crate under `workspace` (entry 82) rather than dispatched over the
first. That closes the destruction this entry records; resolving the entry is
its owner's.

## 15. A publication's typed outcome drops the change request's identity — OPEN

**Proposal (for `onevcs`): carry the change request on `PublishOutcome::Merged`,
and its host id alongside the URL.**

`PublishOutcome` is the value this crate settles a node on, and two facts a caller
needs are not on it:

- **The host's id.** `ChangeOpen` and `Queued` carry a `Url` and nothing else,
  while the `ChangeRequest` the publication actually opened carries
  `id: ChangeId` as well — the handle every later command addresses the change
  by. It is on the session's own `change-opened` event, so this crate reads it
  from there; a caller that only holds the `Publication` cannot.
- **Where a merged change is read.** `Merged(Sha)` names the commit and not the
  change request, so a `change-auto` or `change-direct` publication that *landed*
  answers with no URL at all — the one ending where a person is most likely to
  want the link.

`Settlement::change_url` is therefore populated for `change-open` and `queued`
and empty for `merged`, and the change id is journalled by the sibling rather
than by this crate.

## 16. `lock-wait` is emitted after the wait, so its bucket measures nothing — OPEN

**Proposal (for `onevcs`): bracket the wait — emit `lock-wait` before waiting for
the identity's turn, or keep the marker and make the elapsed the reported
duration.**

The contract's eight-way breakdown separates the time a publication spends
waiting for an identity's merge queue from the rest of that publication and from
the agent's. `onevcs` emits `lock-wait` **after** `queue::turn` has returned,
with the seconds it waited in the payload, and emits `lock-acquired` immediately
after — so the interval between the two markers is the cost of writing two
records however long the wait was, and `telemetry`'s `lock_wait` bucket reads
0ms or 1ms on every real run. The wall time lands in whichever bucket precedes
it.

The `onevcs` double this repository used to carry emitted the marker and *then*
blocked, which is a shape no release of that library has produced; that is what
kept the bucket looking measured.

**Follow-up for this crate, not done here:** charge the bucket from the marker's
own `elapsed` payload rather than from the interval between two markers. It
changes how `telemetry::of_run` folds phases and the sums the checked-in golden
holds, which is a change of its own.
`telemetry_separates_publication_and_lock_time_from_agent_time` holds the other
half to a real held stretch — the publishing push, held at the repository's own
`pre-push` hook — asserts the elapsed is on the record, and bounds the bucket
below what it calls a measurable stretch — so it fails, naming the wait, if the
bucket ever spans one again. It does **not** assert an exact number: the two
markers carry real millisecond timestamps, so under coverage instrumentation
they reliably differ by one, and an exact assertion was measuring the host's
clock rather than this crate. The double emitted the marker and then blocked,
which is what made an exact number look like a fact.

## 17. A stream line this build cannot read loses the batch around it — OPEN

**Proposal (for `onevcs`): hand back the envelopes that parsed, and report the
line that did not, rather than refusing the read.**

`EventStream::read` returns `Err` on the first line it cannot parse, and the
cursor behind it has already advanced past every line in that batch — so the
whole envelopes read alongside a bad one are discarded with it and are never
handed back on a later read. One unreadable line therefore hides a whole
publication rather than itself.

Exercised rather than assumed, in
`a_session_stream_that_is_not_whole_is_read_for_what_it_holds`: a stream whose
last record is truncated mid-line hands back **nothing**, including the whole
record before it.

The same test settles the related worry that came in with the typed reader — that
`Reader::lines` might tear a final line written without its newline. It does not
lose one: `onevcs` writes a record as two calls, the line then its terminator, and
a reader that arrives between them reads the whole line, relays it once, and does
not hand it back when the terminator lands. That half is sound.

`tests/e2e/lifecycle.rs` holds the part that is this crate's: a line it cannot
read does not fail the node, and the loss is said out loud rather than folded
into an empty stream.

Half of it is answered by `onevcs` 0.24.0, which reads its stream through the bus
reader and hands back the whole records before a torn line. The other half — the
line is not reported — is what entry 75 proposes it expose.

## 18. No lifecycle journey runs on Windows — OPEN

**Proposal (for `onevcs`): store, or hand git, a path git will clone from on
Windows.**

`onevcs register` records what `std::fs::canonicalize` answers, which on Windows
is the verbatim form `\\?\C:\…`, and `session open` gives that path to `git clone`
as the repository to clone from. Git reads a leading `\\?\` as a UNC URL and
refuses it, so no session opens on Windows for this crate or for anybody else
calling that library.

While `onevcs` was reached as a subprocess only two journeys here drove the real
one, and only those two were `cfg(not(windows))`. Now that every lifecycle
journey drives the real repository side, all of them are — `tests/e2e/lifecycle.rs`
whole, and the lifecycle journeys in `views.rs` and `live_edit.rs`. The Windows
leg of CI runs the rest of the suite and this crate's own units, and
`the_real_onevcs_opens_no_session_on_windows_which_is_why_the_journeys_above_are_not_run_here`
is what fails when the sibling stops doing it — which is the signal to drop every
one of those attributes.

## 19. A graph's `env:` block is written into the calling process — OPEN

**Proposal (for `oneagentgraph`): give a member's launch its own environment
rather than the process's, so two graphs running in one process are isolated.**

`run::run` calls a private `export` before anything launches, and that function
does `std::env::remove_var` / `std::env::set_var` on the **running process**:
`ONEHARNESS_HARNESSES` is cleared, and every pair of the graph's `env:` block is
set. It is deliberate upstream and load-bearing — a two-party member is a thread
there, so the `oneharness run` it spawns can only inherit what the contract
promises it if the pairs are on this process — and it was safe while one graph
run was one process.

It is no longer safe here. This crate dispatches several nodes at once, and each
is now a `run::start` in this process rather than a child, so two concurrent
runs each write the other's members' environment and either can clear
`ONEHARNESS_HARNESSES` out from under the other. `set_var` in a multithreaded
process is also the operation Rust 2024 made `unsafe`; this crate is edition
2021, so it compiles, and the race is real either way.

Observed rather than argued, in
`a_graphs_env_block_is_exported_into_this_process_and_not_into_the_run_alone`:
after a launch of a graph declaring one variable, this process is carrying it.
The shipped graphs declare no `env:` block, so nothing in this repository trips
it today — which is why the test is a characterisation rather than a failure,
and why it is the thing that will say so when upstream confines it.

**It widened at `oneagentgraph 0.2.18`, and this crate now writes into its own
process too.** A single-sided member's turn became an `oneharness_core` library
call there, so the harness oneharness spawns inherits *the hosting process's*
environment rather than one composed per member — and the map a caller hands
`run::start` reaches only the `${VAR}` expansion of the graph's own `env:` block.
The pairs `agentgraph::Launch::env` promises to export therefore reached nothing
on the library backend while the subprocess backend still set them on its child:
one launch, two answers, silently. `agentgraph::export` closes that split by
setting them on this process, which is the same process-wide write this entry is
about — so the proposal above is unchanged and would close this half with it.
What makes it tolerable meanwhile is which pairs they are: a launch carries the
run's own id and where its ledger lives, both constant for the life of a driver,
and one driver drives one run.

What would close it: the member launch already builds a `member_env` map beside
the export. Handing that to the spawn — and to the in-process side — instead of
mutating the process would need nothing from this crate.

## 20. The sibling's environment keys have no library spelling — OPEN

**Proposal (for `oneagentgraph`): publish `STATE_DIR_ENV` and
`ONEHARNESS_BIN_ENV` from the library, beside the entry points that need them.**

`run::start`, `run::signal`, and `control::interrupt` all take their environment
as a parameter rather than reading the process's — which is right, and is what
lets a consumer hold two runs on two installs. But the *names* a caller must
resolve out of that environment — `ONEAGENTGRAPH_STATE_DIR` and
`ONEAGENTGRAPH_ONEHARNESS_BIN` — and the fallbacks the CLI applies to them are
private `const`s and private functions in the sibling's **binary**. So every
library caller restates them, as `src/agentgraph.rs` does, and a rename or a
changed fallback lands on the CLI alone while the library callers keep resolving
the old thing without a compile error.

The same shape one step along: `run::run` returns `Result<i32, Error>` and the
CLI maps that `Error` to an exit code in a private `exit_for`. This crate's
`exit_for` is a copy of it, kept so a run settles with the code the process path
carried. A `pub fn exit_for(&Error) -> i32` — or an `Error::exit_code` — would
make it one rule rather than two.

## 21. There is no upstream double for a member that must run a command — OPEN

**Proposal (for `oneagentgraph`): a sentinel in
`oneagentgraph-fake-harness` that runs a command and settles on its exit code.**

`crates/testfakes`'s `fake-claude` is the one hand-written double this
repository still needs, and it needs it for exactly one behaviour that no
upstream double has: the dag-scope graph's `orchestrator` member is an agent
whose whole job is to run this crate's own engine verbs, so a double standing in
for that turn has to *run a command*. `oneagentgraph-fake-harness`'s sentinel
table — `fake:complete-now`, `fake:hold`, `fake:park`, `fake:did-work`, and the
`FAKE_HARNESS_*` variables — steers what a turn answers and never what it
executes.

Of the other two candidate seams, one is still unreachable and the other stopped
being a cost:

* **`oneharness run --mock-harness ID`** is unreachable. onejudge 0.3.8 has no
  passthrough for it, and `oneagentgraph`'s own `src/bin/fake_harness.rs`
  records the rest of the reason at length: the `MOCK_*` contract fixes one
  response per process environment, and a member needs several from one binary.
* **`ONEHARNESS_BIN_<ID>` is now what the double is reached at.** It was
  rejected here while it meant substituting the provider below a real
  `oneharness` binary this repository had none of. `oneagentgraph 0.2.18` runs a
  single-sided member's turn through `oneharness_core` as a **library**, so there
  is no `oneharness` binary in the picture on any platform, that crate is already
  in this repository's dependency graph through the sibling, and the process
  oneharness spawns is the harness the member's chain selected — which is what
  `fake-claude` is. No second `oneharness-core` major, and no provisioning step
  on any CI leg. What the move did not give is a double that needs no writing:
  the seam names an executable, and what stands at it is still this
  repository's own.

Until an upstream one exists, the double stays and is reached at
`ONEHARNESS_BIN_CLAUDE_CODE`.

## 22. `onevcs-testing`'s providers cannot reach a consumer's subprocess — OPEN

**Proposal (for `onevcs`): a documented way to select a supplied `Hosting` from
outside the process — or an accepted answer that `ONEVCS_GH` is that way.**

`onevcs-testing`'s own doc names this repository's case: drive a real `onevcs`
through a real journey "without a real GitHub — and without the scripted fake
binary that substituting the whole CLI amounts to". `MemoryHost` and `FileHost`
are supplied through `Providers`, which is a **compile-time** injection, and
`src/vcs.rs` calls `Providers::real()` because anything else would put a test
implementation on a path a release binary can reach — which is the invariant
`onevcs-testing` exists as a separate crate to protect.

Every e2e journey here drives the compiled `onepipeline` as a subprocess, which
is this repository's own non-negotiable. The two rules do not meet: there is no
way for a journey to hand `FileHost` to a binary it spawns. `tests/onevcs_seam.rs`
is where those providers *can* be used, and does.

So the host side of a subprocess journey is still stood in for at `onevcs`'s own
`ONEVCS_GH` override — that library's documented seam for the `gh` executable —
by `crates/testfakes`'s `fake-gh`. `tests/smoke/` runs the same publication
against the real `gh` and is what holds it honest.

## 23. The retained driver a detached launch spawns is a verb the contract does not name — RESOLVED

**Ruling: name both retained-driver verbs in the driver contract as the
documented mechanism a detached launch keeps driving with. They stay
`hide = true` in the CLI, and the smoke coverage requirement stands.**

Ruled together with entry 25, which raised the same question about the second
verb. The driver contract now names `drive GRAPH` and `drive-run RUN`, says what
each retains and why, and states that both are hidden, absent from the surface
list, and reached by `scripts/smoke-published.sh` — which `tests/contract.rs`
requires of every hidden verb, because a published artifact that cannot reach
them cannot launch a detached run at all.

The contract's driver contract declares `start ... [--attach|--detach]` and says
the launch "launches the dag-scope agent graph ... via oneagentgraph". It does
not say *how* a detached launch keeps driving after its launcher exits, and the
two answers are not equivalent.

An attached launch composes `oneagentgraph` as a **library**, in this process.
A detached one cannot: a library scheduler thread does not outlive the launcher
that is about to exit, so something has to be retained. Retaining
`oneagentgraph` **by name** is what this replaced, and it made the launcher two
parsers rather than one — it validated with the sibling this crate is compiled
against and ran with whichever the host had installed, so a graph document the
runner accepted was refused by the default attached launch, one flag apart:

```text
unknown field `task`, expected one of `oneharness_config`, `persona`, `schedule`, `deps`
```

So the retained process is now *this executable*, at `onepipeline drive GRAPH
--task ... --dir ... [--label ...] [--set ...]` — the same arguments
`oneagentgraph run` takes, composed by this build's own copy of that library. One
build decides what a graph document may contain, whichever launch mode asked.
`ONEPIPELINE_ONEAGENTGRAPH_BIN` remains the explicit, all-or-nothing override and
is now the only way an installed sibling is composed instead.

The verb is `hide = true`, so it is absent from `--help` and from every list the
contract's surface is checked against; `scripts/smoke-published.sh` reaches it
directly, and `tests/contract.rs` requires that of every hidden verb, because a
published artifact without it cannot launch a detached run at all.

What was open was only whether the contract should *say* this: a launcher that
spawns itself is a fact about the driver contract, and it was recorded here
rather than there. It is now recorded in both.

## 24. A node's judge controls never left this crate — RESOLVED

**Ruling: forward `max_turns` as a node-scope override, delete `done_when` from
the plan schema, and refuse any control this build cannot apply. No `done_when`
field in `oneagentgraph`, and no config-merge layer here.**

Schema v7's node shapes included a judge-only `done_when`, and the contract
carried it. Nothing transmitted it. A dispatch's entire per-node override set was
one line — the persona — so `done_when` and `max_turns` were parsed from the
plan, copied into a step, and dropped. Nothing in the launch record, the journal,
or any view said so.

The cost was not the wrong default but the silence. One node was failed twice —
after three hours and after fifteen minutes — against the base config's default
criterion, with its `max_turns: 45` collapsed to the base default of 12, while
the repository's own gate was green both times. Its retry carried a corrected
`done_when` and a corrected budget and failed on the identical sentence, because
neither control was ever transmitted. The work was complete both times and had to
be recovered by hand.

`max_turns` is now `members.worker.max_turns=N` beside the persona, applied after
the run-wide `--node-set`s because a control written against one node is the more
specific of the two. `OnejudgeMember::max_turns` is the sibling's existing
mechanism, so nothing new was needed there.

The planner accepted per-node and mid-run graph overrides as an extension of
this entry's surface.

`done_when` is **gone from `Node` and `Step`** rather than forwarded. onejudge
hands that field to the judge verbatim as its criterion, and the judge is given
the transcript whose first message is the task with its acceptance criteria — so
the per-node bar is already written, in the task, and a second place to write it
is a second place for it to disagree with itself. A bar broader than one node
belongs in the onejudge base config the node-scope graph's worker points at,
written once; onejudge's own default when none is supplied is already "the
original task is complete". Both alternatives — a `done_when` on
`OnejudgeMember`, and a config-merge layer in this crate — were considered and
rejected.

`#[serde(deny_unknown_fields)]` would have refused a plan still carrying the
field with a bare `unknown field` message. Every plan written before this change
carries one, so it is refused **by name** instead, with where the bar goes:

```text
invalid: plan.json: 'contract': `done_when` is no longer a plan field. A node's
review bar is the `## Acceptance criteria` section of its own task, which the
judge is handed verbatim; a bar broader than one node belongs in the onejudge
base config the node-scope graph's worker already points at, under
`user.done_when`
```

The same refusal answers a reply envelope's `add` and a `requeue`'s amendment,
which is where a planner writes a corrected bar.

What keeps the next control honest is structural rather than remembered.
`DispatchRequest` carries a `controls: NodeControls`, and `src/controls.rs` is
the one place a control becomes an override: it destructures `NodeControls` with
no `..` rest pattern, so a field added there does not compile until it is given
an override — and one whose honest answer is "nothing this build can apply" is
written `set: None` and refuses the plan at validation and the launch at
composition. Silently defaulting is no longer reachable.

The dispatch's own view of a control is valid by construction. `NodeControls`
holds `max_turns` as a `NonZeroU32`, so a budget of zero — which no dispatch can
run under, and which `oneagentgraph` refuses when it validates the graph — cannot
be built, carried, or launched with. The plan schema keeps `Option<u32>`, because
that is the shape a v7 plan file is written in and a live edit merges submitted
JSON into; `NodeControls::of_node` and `of_step` are the checked conversion
between the two, and they run at the trust boundary every plan and every edit
crosses. A graph that reached a dispatch without crossing it — one folded from a
journal a stale build wrote — settles the node `invalid-node` with the same
sentence rather than launching.

The plan schema was **version 2** for it, and the amended contract listed
`max_turns` among the node shapes and no `done_when` at all, stated what a
control is and what becomes of one that cannot be applied, and named
`pub controls: NodeControls` in its seam sketch.

**Superseded on the version, not on the controls.** That change refused a
version-1 plan deliberately; the schema is at 3 now and this build reads 1, 2,
and 3, because what each version added is keyed to the version the *document*
declares and a plan already written on a host is a document this engine can
execute. What survives unchanged is the field: a plan carrying `done_when` is
answered with that field's own refusal at every version, because the review bar
its author wrote is the thing they have to move.

## 25. The retained driver of a detached launch is now a *second* hidden verb — RESOLVED

**Ruling: as entry 23 — name both retained-driver verbs in the driver contract.
Both stay `hide = true`, and both stay under the smoke coverage requirement.**

Entry 23 records `onepipeline drive`, the hidden verb a detached launch retains
to compose *this build's* `oneagentgraph`. Roundless execution adds a second one
for the same structural reason and at a different layer. The engine is no longer
an agent running `round run|next`: `start` runs the reconcile loop itself, and an
attached launch runs it in-process. A **detached** launch cannot — the loop is a
thread, and a thread does not outlive the launcher that is about to return — so
it retains this executable at `onepipeline drive-run RUN`, which takes the
ownership lock, launches the observer graph if the run has one, and runs the same
loop the attached launch would have run in this process.

Both verbs are `hide = true` and both are reached directly by
`scripts/smoke-published.sh`, which `tests/contract.rs` requires of every hidden
verb. `drive-run` is also what makes `stop` whole: the observer is launched *by*
the retained driver, so it is inside the process tree a stop reaps rather than a
sibling process reparented to init.

The driver contract now names both, and says of each what it retains and why.

## 26. `attach` returns when the loop concludes, not the moment a surface blocks — RESOLVED

**Ruling: confirmed. `awaiting-planner` means an outstanding decision **and**
nothing else able to move; an attached launch waits out every decision it can
make progress beside and returns only when the run cannot advance without
something arriving over the channel.**

The contract says attach "returns when the run settles ... a blocking surface
waits". Under rounds that was unambiguous: the driver was a separate process, so
the attaching launcher could return the moment a blocking surface appeared and
leave the run advancing behind it.

It cannot now, and the two halves of the delta pull against each other. A
decision point "pauses only its dependent subtree; independent branches proceed",
so returning the moment one appears would abandon branches that are still
running — in-process, returning ends the loop. And clearing a decision
"auto-resumes the paused subtree within the running loop", which requires the
loop to still be running when the clear arrives.

So the loop waits out every decision it can still make progress beside, and
returns only when nothing can move without something arriving over the channel.
`settlement_of` then reads `awaiting-planner` off that state: an outstanding
`kind: human` action, or an unanswered blocking surface. A decision cleared while
other work is in flight resumes inside the loop, exactly as the delta says; one
cleared after the launch returned is picked up by `adopt`. That is what the
ruling confirmed, and the driver contract now states the conjunction outright.

## 27. `adopt` now ends the parked driver it is taking the run over from — RESOLVED

*Narrowed by entry 107: a `PARKED` run is a live driver and is refused; the taking-over
below stands only for a run the verdict calls undriven.*

**Ruling: confirmed. `adopt` may politely end a driver the liveness verdict has
already called PARKED or otherwise undriven, wait for it to go, and then take the
lock. The stderr disclosure stands, and there is still no `--force`.**

The contract makes `PARKED` — a live pid that has written nothing for a whole
interval — an *undriven* verdict, and `adopt` the way back from it. Under rounds
that cost nothing: the ownership lock was taken and released per engine verb, so
a parked driver was not holding it.

The loop now holds that lock for as long as it drives, and a reclaim only happens
for a holder this host can prove is gone. An adoption that started its loop
beside a parked driver would lose the race and refuse — closing the one documented
way back from `PARKED`. So `adopt`, having already refused a run that is genuinely
being driven, ends the parked driver politely, waits for it to go, and then takes
the lock. It says so on stderr, and it still has no `--force`: what it may end is
only a driver the liveness verdict has already called undriven. The driver
contract now says all of that.

## 28. A retried dispatch is journalled as a dispatch, not as its own kind — RESOLVED

**Ruling: confirmed. `node-dispatched` carrying an `attempt` is the record for a
re-asked dispatch, and only a dispatch that produced nothing and failed is
re-asked. The contract's event section states the `attempt` payload.**

The approved event delta removes `boundary-retried`, whose name was the round
boundary's. The behaviour it reported is not round-shaped and is retained: a
dispatch that produced *nothing* and failed is asked again, because that failure
carries no work to lose, and only that one — an attempt that answered has already
answered.

With the kind gone the retry had nowhere to be recorded, and an unreported retry
is a run whose evidence says one dispatch where three happened. So each attempt
emits `node-dispatched`, which is what it is, carrying `attempt`, `attempts`, and
the bounded reason the last attempt gave. A reader counts dispatches per node to
see a retry; the settlement still distinguishes `no-agent-progress` from
`task-failed`.

The alternative — silence — was rejected as removing evidence the delta did not
ask to remove.

## 29. Continuing preserved work moved from the round transition into `retry` — RESOLVED

**Ruling: confirmed, both halves. A `retry` naming neither `branch` nor `resume`
inherits both from the node it supersedes — an explicitly named one wins — and
`retry` removes the superseded node in the same edit, emitting `node-dropped`.
The run's record keeps that node's settlement and the edit that replaced it.**

Two behaviours lived in the round transition, and rounds are gone.

**Continuing a preserved branch.** A node that ran, committed, and stopped —
failed, cancelled, parked — leaves work on a branch. The transition pinned the
carried node to it, so the next round's attempt continued that branch rather than
cutting a fresh one beside committed work nothing points at. Roundless, nothing
carries a node forward on its own: what re-runs the work is the planner's
`retry`. So the pin is folded onto the node when its settlement records the
branch (`projection::pin_preserved_branch`), and a replacement that names neither
`branch` nor `resume` inherits both from the node it supersedes. A planner who
named either is answered with what they named, which is the agreement
`validate_retry_pin` already holds.

**Removing the superseded node.** The contract's own words were that the
superseded node "stays in the executed graph, cancelled, so the round's own
record still names it, and the transition then removes it exactly as a `drop`
would". There is no transition to do the removing, and a cancelled node left in
the graph holds the whole run in `waiting` forever — a graph that can never
settle because something was retried. So `retry` now removes it in the same
edit, emitting the `node-dropped` operation the transition would have. What
became of it is still in the run's record: its own `node-settled`, and the
`edit-committed` that replaced it.

## 30. There was no launch config for the `filters:` block to live in — RESOLVED

**Ruling: ship the launch config. `start --launch-config FILE` reads a versioned
document whose `filters:` block is the approved one, and the flags stay, as
overrides of the part of it they name.**

The approved contract names a launch-level `filters:` block "in the launch config
and equivalent `start` flags". This crate had no launch *config*: `start` took a
plan and flags, and the only launch-level document was `launch.json`, which the
launcher **writes** and `adopt` replays — nothing an operator hands to `start`.
The block reached a run as three flags only.

Both halves now exist and they are one block.
[`filter::LaunchConfig`](../src/filter.rs) is the document — a `schema_version`,
an optional `filters:`, and what a later version added beside it, read as YAML or
JSON by `LaunchConfig::load` — and `cli::StartArgs::launch_config` is the
`--launch-config FILE` that names it. `driver::declared_filters` reads that
config as the **base** and applies each flag over it: `--filter-agentgraph` and
`--filter-vcs` replace their source filter wholesale, and each
`--filter-profile NAME=SPEC` replaces one profile *by name*, leaving the rest of
a config's profiles standing. A launch naming no config is the same code path
with an empty base, which is what keeps the two surfaces one block rather than
two that have to agree.

The config is external input and is refused at its own boundary — unknown key by
name, `schema_version` by its number, and a filter by the grammar's own rules —
before a run is minted. It is versioned and pinned: `LAUNCH_CONFIG_SCHEMA_VERSION`
beside a checked-in golden **per version**, gated the way the run result and the
telemetry document already are, so the shape cannot move without someone deciding
to move it.

**Version 2 is `pr_author_graph`**, the launch's second decision, and the bump was
made deliberately with the golden that pins it —
`tests/golden/launch-config-v2.json`, beside the version-1 one that stays checked
in for what a single golden cannot pin: that a config written before the key is
still a document this build reads. `LAUNCH_CONFIG_SCHEMA_VERSIONS_READ` is that
set, and naming the key at version 1 is refused by the key's own name rather than
by the number — the same rule the plan schema reads `body` by.

## 31. `next` had no event view for a profile to shape, so it grew one — RESOLVED

**Ruling: confirmed. `next` answers `{status, surface, events}`, with `events`
the whole merged store shaped by the profile — the same view `monitor` renders —
and no cursor. A profile is a view over events; the channel is never filtered.**

The approved contract says a read-time profile "shapes the event view" of both
`next` and `monitor`, and adds that a profile "must not change which surfaces
exist or the unread-surface accounting" and that "blocking surfaces are always
delivered". `monitor` renders the merged store, so it has an event view. `next`
did not: it answered `{status, surface}` and nothing else, so `--filter` on it
would have had nothing to act on unless it filtered the *channel* — which is the
one thing the same sentence forbids.

So `next` now answers `{status, surface, events}`, where `events` is the run's
merged store shaped by the profile, exactly as `monitor` shapes what it renders.
The three clauses above then become one guarantee, held by `tests/e2e/filter.rs`:
a profile is a view over **events**, and the channel — which surfaces exist, which
one `next` claims, and the unread accounting over them — is never filtered.

The corner this leaves is cost rather than correctness: the view is the whole
store each time, as `monitor`'s already is, so a planner polling `next` re-reads
the pipeline spine on every call. A cursor — "since the `planner-surfaced` this
reader last recorded" — is derivable from the store with no new state, and was
put to the planner as the alternative. It was **not** taken: the approved text
says a profile shapes a view and says nothing about a cursor, and a `next` that
answered with a window while `monitor` answered with the whole store would make
the two verbs disagree about what "the event view" means.

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] this entry
*describes* a duplication rather than introducing one: it records how the filter grammar
was held while each producer kept its own copy, and entry 75 records the ruling that ended
that — the filter and the envelope are `onemessagebus-agent`'s, re-exported, with
`onemessagebus`'s `docs/contract.md` the one source and `tests/contract.rs` driving this
repository's marked copy through the re-exported types. What remains here is history, and
rewriting it to read as though the copies never existed would lose why the corners below
were settled the way they were. -->

## 32. Corners of the shared filter grammar, resolved as the other two producers resolve them — RESOLVED

**Ruling: confirmed, all three, as `oneagentgraph`'s `docs/event-filter-notes.md`
records them. The glob dialect is now stated in the contract itself, so it is no
longer a corner; the other two are implementation agreements it names.**

**The grammar has one source and a drift gate, and this entry is not about
that.** The source is the committed grammar text, which the approved contract
fixes as authoritative for all three producers; the gate is `tests/contract.rs`,
which drives that text's own example through `src/filter.rs`'s types and fails
this repository's `just check` the moment its copy stops matching. `oneagentgraph`
and `onevcs` each carry the same text and the same gate. That this grammar had no
shared crate is superseded by entry 75: the filter and the envelope are now
`onemessagebus-agent`'s, re-exported by all three producers.

What this entry is about is narrower. Three corners of that text do not settle a question
an implementation has to answer anyway, so each producer answers it — and two
producers answering it differently is a spec that filters differently depending
on who read it, which no contract test can catch because each copy would still
match the text. They are resolved here to match what `oneagentgraph`'s
`docs/event-filter-notes.md` records, and listed for the planner because the
agreement is between repositories rather than inside one.

**The glob dialect is `*` and nothing else.** `*` stands for any run of
characters including none; every other character is itself, so `?` and `[a-z]`
are literals. Stated in the contract rather than left to each implementation.

**A label matcher reads the key as the envelope carries it.** This crate's
`event::Labels` has typed slots for `run_id`, `node`, `step`, and `persona`, and
flattens everything else into `extra` — so `member`, which the grammar reserves
and this crate never stamps itself, arrives among the extras on a relayed
sibling envelope. `filter::stamped` consults the typed slot *and* the extras;
consulting only the typed slot would refuse to see a label the same consumer can
plainly read.

**`round` is not matchable.** It is a reserved label the approved matcher list
does not name, and this crate no longer stamps it at all — so it is refused by
the matcher reader like any other non-field, rather than quietly accepted as a
key nothing can satisfy.

<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 78. Channel serving retired; kinds and authors opened — RESOLVED

**Ruling:** The engine no longer serves a member protocol. Surface kinds and
channel authors are open words, with author grants supplied by the launch's bus
configuration as stated in the contract.

The former `onemessagebus serve` command and its member-protocol implementation are
removed. The host's message-bus process owns codec bindings and schema links;
onepipeline loads those configuration fields but neither resolves nor interprets
them. `SurfaceKind` now carries every word matching
`^[a-z][a-z0-9-]{0,63}$`, while the engine acts only on `check-in` and `finding`
and relays all others unchanged. Reply authors likewise carry open words, with
the launch configuration's `planner-channel` allowlist enforced at offer and
apply time; replay remains configuration-independent.

## 79. The engine names no member of the observer graph: `monitor-edit` is `edit-applied`, the reset follows `resettable`, and the profile is `detailed` — RESOLVED

**Ruling: the engine stays agnostic to the structure of the agent graphs a host
runs. Ruled by the planner over the ask seam, on the user's constraint that
`onepipeline` may not know what a monitor, a pacemaker, or a judge seat is: the
engine-raised kind is `edit-applied`, with `source` the applying author's word
and no new stored field; the check-in reset follows the recorded observer graph's
own `resettable` flag, with no new configuration key anywhere and no member named
by the engine; the shipped read-time profile is `detailed`, with no alias.
`docs/contract.md` carries each ruling.**

What moved, and what a recorded run still reads:

- **`monitor-edit` is `edit-applied`.** An edit applied by any author other than
  the planner is surfaced once, non-blocking, as `edit-applied`, with `source`
  that author's word and the message `<author> applied an edit: <command>`; a
  `finding` still raises none. The stored surface shape gained no field. A
  journal recorded under the earlier kind still reads: its `monitor-edit`
  surfaces fold and render under the kind and source they were written with,
  which `tests/golden/journal-before-edit-applied.jsonl` holds through the
  compiled binary.
- **The member-named reset is gone.** Consuming a surface through `next` used to
  run `oneagentgraph reset-timer RUN check-in`, naming one host's member. It now
  restarts the clock of every member the run's recorded observer graph declares
  `resettable` in its `schedule` — `reset-timer` to each member the graph run's
  record declares, which the sibling honours only on a schedule that declared
  itself `resettable` and ignores on every other, so a non-resettable member
  keeps its cadence. A launch with no observer graph resets nothing and reports
  nothing; a launch whose record names an observer graph but no graph run still
  says why the clock was not reset. A launch record's `heartbeat_interval` keeps
  its spelling.
- **The shipped profile `monitor` is `detailed`.** `next --filter detailed` and
  `monitor --filter detailed` read the whole merged stream, and
  `filters.profiles.detailed` overrides it by that name. `--filter monitor` now
  names no shipped profile and is refused naming the ones the run has — unless
  the launch configuration declares a profile of that name, which it may under
  any name: a launch configuration already on disk declaring a `monitor` profile
  still loads as the profile it declared, and `--filter monitor` then reads it.
  The launch-config schema is unchanged — a profile's name is the operator's —
  so its version is not bumped, and the recorded goldens
  `tests/golden/launch-config-v1.json` to `v7.json` keep the `monitor` override
  they were written with, byte for byte: `src/filter.rs` holds each to loading
  as the document it is, and `tests/contract.rs` holds the contract's example to
  the schema-2 golden in every respect but that recorded name.
- **The refusal examples name an author nothing built in knows.** The contract's
  refusal block reads `observer` where it read the retired built-in author, and
  its reasons are the words the linked bus answers an author granted nothing
  with — `nothing grants it to this author` — rather than the per-op reasons the
  retired author carried, which no linked release states any more; a launch's
  bus configuration states its own under an author's `refusals`. The block is
  driven through the channel's own `allows` and `allows_completion` by
  `tests/contract.rs`, so it cannot drift again.
- **The words.** The shipped example graph and personas under `graphs/` and
  `personas/` keep their member and author names as examples a host may copy,
  and the engine reads none of them at runtime. The `onepipeline monitor` view
  verb keeps its name: it means "watch a run" and names no member.

## 33. A view reports a node's landing from a read taken when it renders, and the contract does not say so — OPEN

**Proposal (for the contract's planner): say that the views report a landing from
a read taken **when they render** — `landed`, `not landed`, or `undecided`, each
carrying the evidence tier that decided it — rather than from the observation the
run made when the node settled. The read `onevcs` publishes to answer it now
exists; what the contract still describes is the settlement's snapshot.**

A node's `landing` is an observation made at settlement: `onevcs publish`
answers `ChangeOpen` or `Queued`, this crate records `unlanded`, and the run
neither blocks nor polls for a merge somebody else owns. That is deliberate. What
was not deliberate is that the snapshot was all any later reader had — a node that
settled `done (queued)` was still rendering `NOT landed` hours after its change
had merged and released, `just runs` counted it against the run, and one run
reported four of eleven nodes done while nine of the eleven had landed. An
adoption node was dispatched three times against work that was already on its
base.

Re-reading it needed one of two answers, and this crate could reach neither:

* **The host's.** `RemoteHost::find_changes(head, base)` is exactly the read —
  but a `RemoteHost` comes from `Hosting::for_repo(slug)`, and the `owner/name`
  slug is derived from an identity key by `onevcs`'s own private `gh::slug`.
  Deriving it here would be a second copy of a sibling's rule, and this crate
  never re-declares a sibling's vocabulary — and it would fail in the direction
  that matters: a copy that drifted, or an identity on a host that is not GitHub, would address
  *some other repository* and answer confidently about it.
* **Git's.** `Vcs::recoverable` makes precisely the comparison —
  `git diff --quiet <base> <branch>`, "whether the base already carries this
  branch's content" — but only for branches `unpublished_branches` returns
  first, which is those with commits on no `origin` remote-tracking ref. A change
  request's branch was pushed to open it, so it is excluded whether it merged or
  not, and its absence from that list says nothing. The comparison is there; it
  was not reachable for the branches that need it.

While neither existed, **no view claimed to know where a change was now.** Every
line carrying an unlanded node dated its answer to the settlement, said no later
read had said otherwise, and named the change to open. That was the honest half:
the stale fact was not asserted, and it could not be corrected from here.

**Since: `onevcs` publishes the read, and the views take it.**
`onevcs::landing_status(reference, repo)` is that library's landing decision on
its own — it answers the `Landed` enum with the tier that decided it *inside* the
answer, takes the four-spelling reference this crate already resolves work by,
and takes no release target at all. That last part is what closes the half an
earlier attempt could not: `release_status` selected a release target before it
returned the landing it had already decided, so a repository declaring no targets
was **refused** — and a refusal is *undecided* rather than "not landed", so on the
consuming host, whose own repository declares none, nothing ever corrected a
settlement's answer.

`vcs::LandingPass` is this crate's one call site: it asks
`onevcs::landing_statuses` once per repository for every question of a pass, and
`onevcs::landing_status` only for a question naming no repository. The driver's
close-out (`engine::landings_after_asking_again`) and its re-read of a merge path
nothing could read (`vcs::UnreadMergePaths::read_again`) each ask through a pass
of their own. And `views::reported_landing` is
what puts it on the three places a landing is reported — `views::landed_phrase`
on the node line, `RunView::summary`'s count, and the `status` line — asked when
the view renders, for each node whose line that render prints and for no other.
Two rules bound it:

* **Never for a node the run recorded as landed.** A base does not stop carrying
  work it has taken, so that is the one answer a later read cannot overturn.
* **On every render for the other two.** A node recorded `unlanded`, and a node
  whose landing an earlier read could not decide, are exactly the two answers a
  later merge changes.

That second rule has **one exception, and it is this crate's behaviour rather
than a resolution of this proposal: an attach stream.** `start --attach` and the
other attached commands render after every batch of records for as long as the
run goes, and on a busy run that is back to back — each render taking every
unlanded node's landing from scratch, about forty `git` processes a node, was
nearly half of what a ten-draft review round started, and on a host where
starting a process is slow that round ran past its journey's bound. So within
one attach stream a node's read is carried across the stream's consecutive
renders for at most a short, fixed window (`views::STREAM_READ_REUSE`), and is
taken again at once after the stream records a settlement or restack of that
node, or its change merging. The rest of a session's records — a fetch, a
push, the publication itself — are steps whose outcome the run records as that
settlement or restack; letting go at each of them read a restacked node again
on every render of its publication, half of what was left of a busy attached
command's reads. The stream's final render — the one reporting the run as it
settled, made once the run's loop has finished or, where the driver's exit was
printed before that, the render printing it — carries nothing from the renders
before it. What it reports was read once the run's loop had settled: the
driver's close-out (`engine::landings_after_asking_again`) reads every
unlanded node a moment earlier in the same process, and the final render takes
those answers up (`views::closed_out`) rather than asking each branch a second
time — inside the same window, only where the sibling answered, and only where
the stream recorded nothing that moved the node since — and reads the rest.
The hand-off runs the other way too: the stream reads a node again just after
the run records it settling or restacking, so the close-out a moment later
takes up the stream's read of each node rather than asking its branch again
(`views::streamed_for_close_out`) — inside the same window of when the stream
asked it, only where the sibling answered, and only where the driver recorded
nothing moving the node after it was asked — and reads the rest. The close-out
reads a branch two nodes name, a rework and the node it replaced, once.
`status`, `results` and `watch` carry nothing and read on every render.
Whichever view it is, the summary takes the reads it needs side by side rather
than one after another, as the driver's own close-out does, and each is still
counted against the render and the node it was taken for. Each render asks the
nodes it reports on together, in one pass, as the close-out does.

A read that cannot decide is reported as **undecided**, distinctly from landed and
from not landed, with the settlement's own dated claim behind it — the property
the dated phrasing was protecting, kept. `tests/e2e/landing.rs` drives all of it
over real repositories it creates on disk, and holds what a render costs as *work*
rather than as elapsed time: at most one landing read per node it reports on, none
for a node already recorded landed, one repository ask per repository, and no
other per-node work at all.

**A pass reads each repository once, and that half of this proposal is closed on
this side.** A pass is one render of a view, or one reconcile pass of the driver.
`landing_status` loads the registry and resolves the repository itself on every
call, so five nodes of one repository read one at a time paid for it five times.
`onevcs` 0.56.9 published the batch read this entry proposed,
`landing_statuses(references, repo)`. It answers every reference of one repository
from one load of the registry and one resolution of the repository, its base and
its session records. `vcs::LandingPass` groups a pass's distinct questions by
repository and asks that read once per repository.

Each branch keeps its own answer. A refusal of one reference is that reference's
answer, and it is undecided, never "not landed". Answers are shared within the pass
only, and only until this process publishes or moves a branch. Every seam here that
publishes, pushes, preserves, assembles a stack base, retires, maintains a pool,
opens or closes a session goes through `vcs::moving_branches`. After one, the next
question in the pass reads its repository again. `rendercost` records the
repository ask once per repository per pass, naming how many references it
answered and against no node, and still attributes each landing read to its node.
`tests/e2e/landing.rs` holds one ask per repository per render and per close-out
pass, over a run on two repositories that both hold one branch name in different
landing states.

**What is still open on this side is the contract's wording.** It describes a
landing as what the settlement observed; nothing in it says a view reads again, or
that `undecided` is one of the three answers a reader can meet. That is the
planner's to rule on, not this repository's.

## 34. A drafting dispatch that produced no body was reported nowhere — RESOLVED

**Ruling: a new event kind, `body-not-drafted`, carrying which of the three
endings it was — plus the same words on the node's own settlement. A
succeeded/failed boolean, and folding the outcome into `published`'s payload,
were both put up and both refused.**

The approved contract already said what a drafting dispatch that ends badly does
to the publication: nothing. "A drafting dispatch that does not start, fails, is
cancelled, or answers with nothing the schema accepted leaves the publication
untouched." What it did not say is that the run should be able to *tell*, and the
code took that literally: `lifecycle::drafted` answered `Option<String>` and the
caller published `body.as_deref()`, so four situations produced an identical
bodyless change request — the planner supplied no body, the launch named no
pr-author graph, the dispatch failed, and the schema refused the answer. No kind
in this library named drafting at all, and `published` was the only publication
event, so the first remote lifecycle change request a newly wired drafter opened
was its own only evidence — and a bodyless one cannot say whether the drafter ran
and failed or was never wired.

The three failure endings are kept apart because they take three different fixes:
a graph that will not start or will not finish, a graph whose answers the schema
refuses, and a graph that answers inside the schema with nothing in it. Collapsing
them costs the diagnosis as well as the signal, which is why the boolean was
refused. Folding them into `published` was refused for a second reason: drafting
is not on the publication path, and a field on the publication's own record is
exactly the reading — "the publication carries what the drafter did" — that
"never on the publication path" exists to deny.

Two endings are deliberately **not** emitted, and the contract now says so: a
launch that named no pr-author graph, and a node that carried its own `body`.
Neither spends a dispatch and neither is a failure, and a kind that fired for
them would report the shipped default as a fault.

The contract carries the ruling in its shipped-content paragraph, and
`body-not-drafted` is in the closed set of this library's own kinds beside it.

## 35. A pinned branch cannot be compared against its base before a dispatch is spent — OPEN

**Proposal (for `onevcs`): a read that answers "does this branch carry anything
its base does not?" for a branch named *before* a session exists — the comparison
`Vcs::open_session` and `publish` already make internally, answering for a branch
that does not exist as well as for one that does.**

A branch-pinned lifecycle node whose content has already landed costs a whole
dispatch — provider time, a worktree, a gate run — to discover it at publication,
where `onevcs` answers `PublishOutcome::NothingToPublish` and this crate settles
`no-changes`. Twice in one run a planner had to notice that by hand and park the
node, once after a full dispatch had run to completion. The comparison that would
have answered before anything started is a single `git diff`, and this crate can
reach none of the four places it is already made:

* **The repository the comparison runs in is not nameable here.** A node's `repo`
  is an identity key, a registered alias, an origin URL, or a path, and its
  `execution_checkout` is a *registered alias*; both resolve to a checkout path
  through the registry document, which `onevcs` reads behind its own private
  `store::load` and `home::registry_path`. `resolve_identity` is the only public
  resolution and it answers an `Identity` — origin, workflow, repo type, gate —
  with no path in it. Deriving the path here would be a second copy of a
  sibling's rule, which `src/AGENTS.md` forbids.
* **Inside a session it is a different question.** `open_session` cuts a pinned
  branch nothing carries yet **fresh from the base** — `git worktree add -b
  <branch> <path> origin/<base>` — so in the session the branch and the base are
  identical by construction, which is every node this comparison is wanted for: a
  node whose content already landed is one whose branch is the base's own tree.
  A comparison made after opening answers "no diff" for all of them, which is the
  wrong answer given confidently.
* **`Vcs::recoverable` makes the comparison and cannot be asked this.** It runs
  `trees_differ` against the base *now*, which is exactly the judgement wanted —
  but only over the branches `git::unpublished_branches` returns first, which is
  those carrying commits on no `origin` remote-tracking ref. A branch whose
  content landed, one that was pushed to open a change request, and one that
  never existed are all equally absent from that list, so its silence cannot
  separate "already landed" from "no such branch" — and the second must still
  dispatch. Divergence 33 records the same limit met from the other side.
* **`open_session` looks the branch up and answers nothing about it.** It reads a
  pinned branch across every checkout of the identity and against origin's copy,
  at exactly the moment wanted, and — from `onevcs` 0.8.0 — continues the branch
  it finds instead of refusing it. Every pin now passes silently, the one whose
  content already landed included, so what used to be one silent case is the only
  case. `Session` reports the branch and its base and no comparison of the two.

**What this crate does today.** Nothing new *before* a dispatch: a branch-pinned
node dispatches as it always has, and a branch whose base already carries its
content is discovered at publication and settles `no-changes`. A comparison
written against a checkout this crate had to guess at would fail in the direction
that matters, settling a node as already-landed because it looked at the wrong
repository, so none is made outside a session.

*Inside* a session, where the second point above says the question is a different
one, this crate now does read the branch against its base — `vcs::level_with_base`,
asked of the worktree and the base the session's own record names, after the
steps have run and before a drafting dispatch or a publication is spent. That is
not the comparison this entry asks for: it answers nothing about a pinned branch
before a dispatch, and it exists because the sibling's own `NothingToPublish` is
reached only after a change-request body has been drafted for a branch with
nothing on it. What it decides is recorded with `EMPTY_BRANCH` in `src/engine.rs`.

## 36. `attest` now also takes a node that settled `failed` — OPEN

**Proposal (for the planner who owns the contract): state that `attest RUN REF`
accepts two references — a ready `kind: human` node's action, and a node that
settled `failed` whose work a person is vouching has landed — and that the
second releases every node the failure had skipped.**

The contract names `attest` in one shape only: a decision point is "a ready
`kind: human` node's attestation", and clearing it "auto-resumes the paused
subtree". That leaves a failed node's dependents with no way back at all. A skip
is *derived* — re-computed from the dependency's status on every reconcile pass —
so a node whose dependency failed is skipped for the whole life of the run, and
nothing in the edit vocabulary says the thing that would release it. `retry`
re-runs work that is already done, `drop` detaches the dependents from the
dependency they actually had, and a `context` note reaches a node that will never
be dispatched again. Measured: a 27-node run permanently skipped a node over a
dependency whose change was already merged on `main` as a pull request, and the
run had no answer to type.

**What this crate does today is the block below, and the block is the source.**
`tests/e2e/channel.rs` parses it out of this file and answers it with a run
holding a node in every settlement it can reach — each one this list names is
attested, and each one it does not is asserted refused. So the list and the
build fail `just check` the moment either gains a settlement without the other.
A divergence nothing gates is one that quietly stops being true, and while this
is open there is nowhere else the second reference may be written down.

```json
{
  "op": "attest",
  "settlements": ["waiting", "failed"]
}
```

They are node settlements, spelled as `results` prints them, and the refusal
every other settlement gets names both of these.

The proposal is whether this belongs on `attest` at all, or whether the second
statement — "this failure's work is in the base; stop gating on it" — deserves an
op of its own. This crate is built against `attest` and will move if the ruling
says otherwise.

## 37. A plan cannot say "continue the work already on this branch" — OPEN

**Proposal (for the planner who owns the contract): state what a plan node writes
to continue a branch a previous attempt preserved — either that a node's `resume`
pins the session's branch as a `retry`'s does, or that `branch` alone is the way
and `resume` is only ever written by an edit.**

The contract says `resume` "continues a node on the branch its previous attempt
preserved: `{branch, checkpoint?, completed_steps?}`". In this build that is true
of a `retry` edit and not of a plan file: `edits::pin_retry_branch` turns a
replacement's `resume` into its branch pin, and nothing does the same for a node
read out of a plan. A plan node stating `resume` therefore skips the steps the
branch already carries — the `completed_steps` half — and then opens a session on
a **fresh** branch, so the steps that were skipped are missing from the branch
that gets published.

What a planner has left is `branch`, and `onevcs` 0.8.0 is where that became
enough. Below it a pin onto a branch carrying commits its base does not was
honoured in one case only — where an open session already held that branch, the
reuse `onevcs` 0.4.2 added — and a preserved branch nobody still held a session
for was refused with `already carries N commit(s) that main does not`. The *only*
spelling that got past that was `base_branch` equal to `branch`, because the
comparison the refusal is made on is then empty by construction; that spelling was
folklore, it was undocumented, and it cost the run its report: the publication
compared the branch against itself, answered `PublishOutcome::NothingToPublish`,
and the node settled `no-changes` with its integration target never told about any
of it. Measured, before the adoption: four nodes across three runs, every one of
them carrying the work it reported it had not written. From 0.8.0 a pinned branch
that already exists is **continued** from its own tip whatever left it there — a
session still open, a session its owner closed, or a branch somebody landed by
hand — and `base_branch` equal to `branch` is refused when the session opens,
naming the pin in its place.

That answers the capability the proposal was blocked on. It does not answer the
proposal, which is about what a *plan node writes*: `resume` still means one thing
in a `retry` edit and another in a plan file, and which of the two spellings the
contract intends is the planner's to say.

**What this crate does today.** `src/plan.rs` documents both fields — `branch` is
where the work goes and a name that already exists is continued from its own tip,
`base_branch` is the integration target, and setting the second equal to the first
is not a supported way to continue a branch and is refused by `onevcs` before the
dispatch is spent, so the node settles `infrastructure-failure` carrying the
sibling's own sentence rather than a `no-changes` nobody can act on. The statement
is held to the code from both sides: a drift test over the fields' own
documentation in `src/plan.rs`, a journey in `tests/e2e/lifecycle.rs` that drives
the refused spelling through the real repository side, and one in
`tests/e2e/session_reuse.rs` that drives the spelling it points a planner at.
Nothing about the plan schema is widened here — what a node may say is the
contract's, and the semantics the pin runs into are `onevcs`'s.

## 38. `surface` can only be handed its message on the command line — OPEN

**Proposal (for the planner who owns the contract): state the surface verb as
`surface RUN --kind check-in [FILE]`, with the message read from `FILE`, or from
stdin when none is named — the shape `reply RUN [FILE]` already has one line
earlier in the same paragraph — and keep `--message TEXT` as the inline form.**

The contract spells one way in: `surface RUN --kind check-in --message TEXT`.
That puts arbitrary agent-authored prose in a command-line argument, and a
command line is read by a shell before this process sees a byte of it. An agent
composing such a call with its message in double quotes had its own prose
executed — backticks inside double quotes are command substitution, so bash ran
the quoted command and spliced its stdout into the message. It cost about 25
minutes of CPU on a shared host for work nobody asked for, and left no audit
trail at all: the only trace was the message text mutating into command output.

Quoting discipline is not the fix. A rule an agent has to apply to prose it wrote
itself fails silently the first time it is broken, and the failure is invisible
in exactly the record that would show it. The class goes away when the body
arrives as bytes, which is what the sibling verb in the same file already does:
`reply RUN [FILE]`, "omitted, it is read from stdin".

**What this crate does today.** `surface` takes its message from whichever of the
three carried it — `--message TEXT`, a `FILE` positional, or stdin when neither
names one — and `--message` and `FILE` are refused together, so nobody has to
guess which was used. The body is trimmed at its ends exactly as `reply` trims
the envelope it reads, and everything inside it, metacharacters included, reaches
the queued surface unchanged. An empty body is refused, naming where the command
looked, so the argument that used to be required is still impossible to forget by
accident. `tests/e2e/channel.rs` drives a message full of backticks, `$(...)`,
semicolons and pipes through the stdin and file forms and asserts the queue holds
it byte for byte.

## 39. A watcher has no op for saying something, and no kind to say it under — OPEN

**Proposal (for the planner who owns the contract): add `finding` to the reply
envelope's op list and to the `monitor` allowlist, and add `finding` to the
surface kinds `surface --kind` accepts.**

The contract gives an observing member a structured envelope for *edits* and
nothing for *observations*, so a monitor emits what it saw as raw turn text — and
every turn it takes therefore produces a surface, including a turn that only
states an intent to look. Measured: one run queued **28 planner surfaces, of
which 24 were content-free preambles**, fourteen of them variants of a single
sentence. Buried among them was a blocking question from a worker that had
finished every measurement it could and needed three contract rulings; it sat
unread for 15 minutes with the whole frontier stopped behind it. The degradation
is not only the reading: "N planner update(s) waiting" is the one line this
host's operating rules say may never be filtered, and it carries no information
when 86% of N is throat-clearing.

A member-level response schema would fix the shape and cost the streaming — and
the monitor is the one member with no per-turn deadline, because it watches for
the life of the run. So the fix is an op in the envelope the member already
writes: raising a surface becomes a deliberate act, and a turn with nothing to
report emits nothing at all.

The op goes **inside `commands`**, beside the existing operations, and not beside
them as a new top-level field. The reader on the other side of this seam accepts
exactly `version`, `author`, `completion`, `message`, `reason`, and `commands`
and is closed to unknown fields, so a findings operation spelled as a tenth
top-level key would be refused whole — taking the verdict and the graph edits in
the same envelope down with it.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and holds it against the types:
every op named here must be one this build accepts and the contract's own list
does not, must round-trip as written, and must be allowed for exactly the authors
named; every surface kind named here must be one `SurfaceKind` carries and the
contract does not. Both directions, so a build that grows an op or a kind this
entry does not name fails as loudly as one that drops one it does.

```json
{
  "ops": [
    {
      "op": "finding",
      "message": "`build` is verifying against a base that moved under it",
      "blocking": true,
      "id": "build"
    }
  ],
  "monitor_may_issue": ["finding"],
  "surface_kinds": ["finding"]
}
```

`message` is required and an empty one is refused; `blocking` defaults to `false`,
so an observation holds nothing back unless it says otherwise; `id` is optional
and, given, must name a node the graph has — a blocking finding about work nobody
is doing would hold no subtree while still reading, in every planner view, as a
decision the run is waiting on. An accepted `finding` compiles to no graph
mutation, and the surface it raises is the only thing the planner sees for it:
the "monitor applied an edit" surface every other monitor op additionally raises
is suppressed for this one, because reporting it twice is the multiplication the
op exists to end.

Adding to `SurfaceKind` is the schema change it looks like. The set is
`#[non_exhaustive]`, so no consumer matches it exhaustively and the addition
cannot break one at compile time; what a consumer *can* pin is a release, so the
kind arrives with a **minor** version bump, cut by `release-plz` from the `feat`
commit that introduces it. Nothing in this repository writes a version by hand.

**Beside it, and not a divergence: the order surfaces are read in.** The contract
fixes which surfaces exist and that a blocking one is delivered under every
profile; it says nothing about the order a reader takes them in, and this build
now hands out **a blocking surface first**, arrival order within each class. A
blocking surface holds back the subtree that depends on it and produces no other
signal until somebody reads it, and nothing else in the queue does either of
those things — so narration loses nothing by being read second, while a question
behind it is a stopped frontier. Reading narration while a blocking surface is
pending no longer clears that pending state either: a report is not an answer,
and only a reply releases the subtree a decision is holding.

**Beside it, and not a divergence: a finding that asks for an edit is answered by
that edit.** The reconciler raises one finding of its own under this kind — the
session conflict, whose text asks the manager to answer it "with a `retry`
of '<node>'" (raised at a session open when this was written, and since once a
node's dispatches were handed the conflict and did not conclude it) — and a
commands-only envelope answers no question, so the manager
committed exactly the retry the finding named and the finding stayed pending for
the life of the run: `status` reported a planner decision while the replacement
worked, `watch --until surface` returned on it every time it was asked, and the
Stop hook's watch invariant failed against a run whose next move was already on
the graph. The contract's Channel paragraph now states the rule, and this is what
it means for this kind: a finding whose text asks for a graph edit is raised under
a **stable correlation** derived from its kind and the node it concerns — and
from the attempt as well, for a kind that can recur per attempt, which this one
is not: the `retry` that answers it takes its node out of the graph, so the
finding and the node go together. The op and target node it asked for are
recorded against that correlation in the run's own directory, and the commit of
that edit appends the answer — on either writer of the graph, bound by
`--correlation` or not. A graph edit still answers no
*question*: what it answers is the finding that asked for it, matched against what
that finding recorded and nothing else. One consequence is worth naming, because
it is the one place the answering is visible in a refusal: an envelope's commands
are committed before its verdict half is delivered, so a reply that names a
finding with `--correlation` *and* carries the edit it asked for finds its own
question already answered, and that verdict is appended beside the edit rather
than refused. Every other verdict naming an answered question is refused exactly
as it was. Nothing published moves: the correlation
goes in the field `agent.planner-surface@1` already declares for one, the reply is
the `agent.queued-reply@1` a verdict is appended as, and neither
`schemas/reply-envelope-v3.schema.json` nor `schemas/planner-channel.json`
changes.

## 40. A node cannot say it depends on the *release* rather than on the work — OPEN

**Proposal (for the planner who owns the contract): add two optional node fields
to plan schema 3 — `adoption` and `consumes` — and three kinds to this library's
closed set: `release-wait`, `release-arrived`, `release-adopted`.**

The contract's plan schema says when a node launches relative to its
dependencies' **branches** and has no way to say "this node needs the *released*
thing" as distinct from "this node needs the *work*". So a plan spanning several
repositories has that sequencing done by a person: a node is held back by hand
until somebody has watched a release go out, or it launches early and the worker
is corrected mid-run once the thing it pinned against has been published. Both
are manual supervision of something the run already has the events to know, now
that `onevcs` 0.13.0 answers what a repository releases and whether the release
carrying one landed change has happened yet.

`adoption` is one of `fast` and `published`, and it is the **first rung of four**:
the node's own field, then the repository rung and the global rung — which are
`onevcs`'s and which [`onevcs::adoption_for`] answers together — then `fast`.
There is deliberately no plan-level tier and no run-only override.

`consumes` is keyed by **dependency node id** and not by repository, because the
dependency is a node: two nodes in one repository can legitimately want different
targets, and a repository key could not tell them apart. A dependency it names
none for takes the target that dependency's repository declaration marks as its
default.

Under `fast` the node launches on its dependencies' branch readiness alone — the
readiness the contract already describes, unchanged — and a dependency inside the
node's own repository places the node as entry 115 states: on that dependency's
branch while it is unlanded, on the stack base merging several, and on the root
once they landed. A dependency **outside** it gains a row in a trailing block on
the node's rendered task, under `onepipeline::plan::CROSS_REPO_REFERENCES_HEADING`
and appended by the same rendering that appends `## Planner context`, so the
worker pins against git rather than against a version that does not exist yet.
When those releases arrive the still-running node is sent one `context` note at
`deliver: auto` naming the versions, framed as observed state and adding no
acceptance criteria. A node that finishes first is held until they do: as a
`complete-but-draft` change request where its publication opens one (entry 51),
and, where it opens none (`local-direct`), as a `complete-but-held` branch kept
unlanded on its origin (entry 141). Either way the release arriving re-dispatches
it on its own branch with that note, and its next publication lands. `consumes`
is accepted under either adoption whatever the node's publication policy.

Under `published` the node is **not scheduled at all** until every one of those
dependencies answers released. It holds beside the existing `paused_by` gate
rather than in place of it, and the hold is absolute: no timeout, no deadline, no
retry budget, and no automatic degrade to fast adoption. "Not answered" never
releases it and is never recorded as "not released". The run raises a
non-blocking planner surface naming what it awaits and for how long, repeated on
its own interval, so the decision to keep waiting, to flip the node to fast
adoption, or to stop the run stays a person's and is an informed one.

The scheduler is **identical for both release styles** — one hold, indefinite,
never failing — and what differs is only where the readiness answer comes from
and what is reported. An automated target's answer is its probe, which is a
subprocess: it is asked off the reconcile loop's own thread and paced on its own
interval, `ONEPIPELINE_RELEASE_POLL_SECONDS` and 60 seconds by default — the
minute this loop promises for every answer it owes on a clock. A probe's answer
is compared against the baseline the landing captured, and a landing that
captured none — its probe could not answer as the change landed — is *not
answered* for as long as it has none, however many versions the probe reports
since: `onevcs` will not say whether one carries the change. From `onevcs`
0.23.0 such a landing is released by an acknowledgement record, exactly as a
human step's is, and the same one call reads it on the probe's interval;
`tests/e2e/adoption.rs`'s
`a_published_node_held_on_a_landing_with_no_baseline_is_released_by_its_acknowledgement`
holds the hold to it. A human-step target's answer is the acknowledgement record,
for which this crate runs no probe because there is none to run. `awaiting-human-step` is carried as
its own answer through the scheduler, the surface, and the payload and is never
folded into either neighbour. This crate never performs a human release step,
never prompts for one, and never acknowledges one on somebody's behalf.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and holds it against the types:
the node named here parses at schema 3, round-trips exactly as written, and
carries the two fields with the values written; every event kind named here must
be one `PipelineKind` carries and the contract's own list does not; and the
heading named here must be the constant this crate publishes. The kind set is
held both directions, so a build that grows a kind neither document names fails
as loudly as one that drops one.

```json
{
  "node": {
    "id": "consumer",
    "persona": "engineer",
    "task": "## What\nbuild against the released engine",
    "deps": ["engine"],
    "adoption": "published",
    "consumes": {"engine": "crate"}
  },
  "event_kinds": ["release-wait", "release-arrived", "release-adopted"],
  "heading": "## Cross-repository references",
  "wait_surface": {
    "kind": "release-wait",
    "epoch": "queued_at",
    "withheld_after": ["node-unheld", "release-adopted", "node-dispatched"]
  }
}
```

Both fields are **optional and omitted when empty**, so a plan naming neither
round-trips as the file wrote it and produces exactly the run it produces today:
no reference block, no hold, and a rendered task byte-identical to the one it
renders now. That is why the addition is at schema 3 rather than at a schema 4 —
there is no document a version-3 reader would refuse and no field whose absence
means something new. `release-wait`, `release-arrived` and `release-adopted`
arrive with a **minor** version bump, cut by `release-plz` from the `feat` commit
that introduces them, exactly as entry 39's `SurfaceKind` addition did.

**Two rules the journeys settled, and both are load-bearing.**

*A repository that declares **no release targets** releases nothing*, so a
dependency landing there earns no row and no hold whatever the consuming node's
adoption mode says. That is every repository on a host that has configured none —
which is every host there was before `onevcs` had a release-targets document at
all — and it is what makes "a plan naming neither field produces exactly the run
it produces today" exact rather than nearly so. The alternative reading, holding a
`published` node for ever against a repository nobody has configured, is a wait no
answer can end.

*The reference `onevcs` resolves landed work by is the **branch***. That library
knows a change request's URL, a session token, a branch a registered checkout or
run clone holds, and a commit one of *those branches* carries — and a landing
commit sitting on the base alone is none of them. So the branch is what is asked
about and the landing commit is what the reference block *shows*, which is the
cell a worker actually wants.

Ahead of both, from entry 57's `settle`: a **landing an operator stated**. A
settle is a correction of this run's own record, and the branch is the part of
that record it corrects — a node whose dispatch died before its change merged
recorded a branch that never landed, so a question put about that branch answers
`not-landed` for ever about work that has been on its base for hours, and holds
every consumer of it indefinitely. What the operator read is the merge, and what
they name is a change request's URL or the commit the work is at, both of which
are spellings the sibling resolves. It is **re-read while a dependency has none**
rather than frozen with the rest of the dependency's description, because a
landing nobody observed arrives after the fact by definition: a change request
open when its node settled is merged outside every session, where nothing relays
it back to this run.

A stated **commit** carries a fallback, because not every commit an operator can
read off a merge is one `onevcs` resolves: a host's squash merge writes a commit
onto the base that no branch of the work carries. So beside a stated commit the
run **retains the change request it already knows for that node** — the one an
earlier settle stated, kept past the later statement of a commit, or else the
`change_url` the node's own settlement recorded — and the order is fixed:

1. `onevcs` is asked at the stated commit, and a commit that resolves is answered
   from the commit alone, whatever it answers;
2. only where it refuses with the typed `onevcs::Error::UnresolvableReference` is
   the question put again at the retained change request, and that answer is the
   one used;
3. any other refusal of the commit — the host, the filesystem, input it would not
   take — and a commit with no change request retained both stay `not-answered`,
   exactly as before there was a fallback.

The variant is matched and never the refusal's prose, which the sibling is free to
reword. The settle's command and the reply envelope are unchanged: what is
retained is read off the run's own record. Before it, a dependency settled at a
squash commit held for ever after its release — three settles of one run in
2026-09 were restated at their change requests by hand to lift it (onepipeline
issue #420). `tests/e2e/adoption.rs`'s
`a_squash_commit_baselined_before_any_release_is_answered_through_its_change_request`
drives it end to end. The checkpoint moved to version 6 for it, because the
retained change request is part of the fold a cached one would not hold.

*A release that has been observed is **latched***. Every answer but one holds a
node and each is a statement about *now* — a probe that failed, a target awaiting
a person, a version that has not moved — so writing any of them over an answer
that carried a version un-releases a hold the run has already acted on. Measured:
a hold was satisfied and its node dispatched, and fifty-two minutes later the
same run raised a wait surface about that node reporting 4394 seconds waited with
a last answer of `not-answered`, for a node fifty minutes into its dispatch. The
rule that "not answered" is not "not released" was honoured for holding and
inverted for releasing. So the first version to arrive stands, no question is put
about that dependency again, and the clock the wait was measured on is dropped
when it arrives rather than left running under a later hold. Held end to end by
`tests/e2e/adoption.rs`'s
`a_release_that_arrived_is_not_awaited_again_when_its_probe_stops_answering`.

*A wait surface that has outlived its hold is **withheld**, never handed out.*
A surface is written in the present tense and handed out whenever a reader gets
to it, and the queue holds a backlog — so a `release-wait` queued about a hold is
still waiting to be read after the hold has cleared, and one queued by the very
pass that then cleared it is the same thing at its shortest. Measured: a node's
journal recorded `release-arrived`, `node-unheld` and `node-dispatched`, and a
surface still saying it was held, `waited 0s, last answer: no-answer-yet`, was
read four and a half minutes after the dispatch and sent an operator after a hold
that no longer existed. **The rule:** the hold epoch a `release-wait` surface
belongs to is fixed by the instant it was queued — its `queued_at`, stamped by the
driver that raised it from the clock its journal is stamped from — and the
surface is discarded at the hand-out, by `onepipeline next`, when the node's own
record carries, *at or after that instant*, any of the three records that end a
release hold: a `node-unheld`, a `release-adopted`, or a `node-dispatched`. At or
after, because the record the same pass writes is milliseconds behind the surface
and may share its millisecond; and nothing earlier counts, because a record from
before the wait was queued belongs to an earlier hold of the same node — a
requeue, or a fresh driver re-asking — and says nothing about this one. A
withheld surface is claimed, so the queue moves past it, and is said on stderr
naming the record that ended the hold; it is recorded neither as
`planner-surfaced`, which it was not, nor by restarting any check-in clock, which
a reading nobody made does not, and the `planner-surface-queued` that recorded
its queuing stands. A genuine hold still raises its wait and goes on raising it
on its interval, and each of those reaches the reader while the hold is on. The
block above names the kind, what fixes its epoch, and the three kinds that end
it; `src/release.rs`'s `wait_outlived` is the one reading of the rule, and
`tests/e2e/adoption.rs`'s
`a_wait_queued_about_a_hold_that_has_since_cleared_is_withheld_from_the_reader`
drives it through the binary, delaying the reader across the unhold.

**One thing that is held by a fold test rather than by a journey, and why.** A
fresh driver takes up what its predecessor already said, out of the journal,
before it starts watching — so a node it finds still running is not told its
releases arrived a second time. A journey for that has to kill a driver
mid-dispatch, adopt the run, and get a *second* node told before it can assert
about the first. One was written. It is green on its own in about fourteen
seconds, and it timed out against the suite's 120-second deadline on three of four
runs of the instrumented suite, while holding e2e concurrency slots the rest of it
needs; the causes ruled out along the way were an undrained child descriptor and
two lifecycle nodes contending for one repository's session lease, and neither was
the whole of it. A test whose verdict depends on how loaded the host was is worse
than none, so it is not in the suite. What the seeding *is*, is a fold of a
durable record, and `src/release.rs`'s
`a_fresh_driver_takes_up_what_its_predecessor_already_said` drives exactly that in
both directions — a node the predecessor told is not told again, and one it never
told still is. Both deliveries either side of it are driven end to end.

**Two things this crate could not compile as the workstream described them.**

*The global adoption rung is not reachable for a node with no `repo`.* The chain
is node → repository → global → `fast`, and a node with no repository is meant to
fall from the first rung straight to the third. `onevcs` answers the second and
third rungs together, through `adoption_for(repo)`, and publishes no way to read
the global rung without naming a repository — `releases::ReleasesFile` is a public
type with no public loader. So such a node falls to the floor instead, which is
what the global rung itself answers on every host that has not set
`default.adoption: published`, and differs only on one that has. **Proposal for
`onevcs`: publish the global rung on its own** — a `global_adoption()`, or a
loader for the release-targets document — and this crate reads rung three where
it now reads rung four.

*A deferred arrival note is owed to the next dispatch the engine starts, which
within one run is limited.* Where the running turn has no controllable lever the
note is recorded `delivery: next` and folded back onto the node exactly as a
planner's own deferred `context` note is — same mechanism, same rendering, same
consumption by the dispatch that takes it. What is limited is not this addition
but the mechanism it reuses: a node that has already settled is not re-derived
ready by any user-facing verb, so its owed note waits for whatever does dispatch
it next. That is the `context` op's own reachability and is not changed here.

**What became of the blocker this entry used to carry.**

*All three of the sibling's release kinds reach this run's store, and the join
that carries the other two is `onevcs`'s own.* `release-probed` is emitted on the
**session's** own stream when a publication captures its baselines, so the
session follow that already exists relays it into the merged store — unchanged
and unrewritten, like every other `onevcs` kind. `tests/e2e/adoption.rs`'s
`the_siblings_release_probed_is_relayed_exactly_as_its_producer_wrote_it` holds
that field by field against the sibling's own copy, read back through `onevcs`'s
own reader out of the stream the producer wrote it on: `v`, `ts`, `stream`,
`seq`, `source`, `kind`, `phase`, `payload`, and `artifacts` are identical, and
every label the producer stamped stands, with `node` — which the producer cannot
know — added beside them.

`release-observed` and `release-acknowledged` are recorded on the **identity's**
own release record instead. A release happens long after the dispatch that
produced the work has ended, outside every session, which is why
`release-observed` carries the landing commit as the only thing that could
correlate it. This entry used to record that as a **terminal blocker**: the
reader for that record was published and its *name* was not, so the only way to
open it was to restate a naming scheme `onevcs` owns — a SHA-256 recomputed to
spell a filename — which this crate refused to do, because the day that scheme
changed a consumer that had guessed it would relay nothing, silently, and no test
that guessed the same way would catch it.

**`onevcs` 0.14.0 resolves it, and resolves it at the right end.** That library
now stamps a `phase` on every envelope and **joins the identity's release record
to the session whose landing commit it names**, so
`EventStream::open_filtered` — handed the session token this crate already
holds — returns that session's releases beside the session's own records. The
address of the second stream is never handed out, named in a refusal, or
derivable: the consumer asks about the session it knows and the sibling answers
about the work. `0.14.0` is the floor, and `Cargo.toml` required exactly it when
this was written — pre-1.0 the minor is the breaking position, so `^0.13`
excluded it and the requirement rather than the lock was what permitted it. The
requirement now reads `0.15` and `Cargo.lock` resolves `0.15.0`, from
`registry+https://github.com/rust-lang/crates.io-index`, which is above the floor
and carries all of it. The
proposal this entry made — *publish the name* — is **withdrawn**: the scheme
stays private, which is the outcome it was asking for.

What this crate does with it is one paced read and no new vocabulary. On the
reconcile loop's own passes, on the release watch's interval — `ONEPIPELINE_RELEASE_POLL_SECONDS`,
60 seconds by default, the same bound the probe is asked under and not a second
one — every node that has **settled** and whose repository declares release
targets has its session read through that reader, under the launch's own
`filters.vcs`: the same value the follow was opened with, crossing the same seam.
Everything in the **Release** phase past the mark its own stream already stands
at in this run's store is relayed, enriched with the run and the node the producer
could not know and with nothing rewritten. A node still running is skipped,
because its own follow is reading that session and two readers deciding
separately what the store already holds is how a record arrives twice. There is
no launch key, no flag, no plan field, no run-only adoption override, and **no
second wait control**: the hold is still the one this entry describes — four
rungs, one hold, indefinite, never failing, released only by an answer of
released.

Four things follow, and each is held by a journey in `tests/e2e/adoption.rs`:

- `the_siblings_other_two_release_kinds_reach_this_run_through_the_public_session_reader`
  emits both kinds for real — the sibling's own `release status` and its own
  `acknowledge` — and holds what reaches the store field for field against what
  the same public reader hands back, with `release-probed` arriving exactly once
  and no `(stream, seq)` in the store twice. A **stranger's** landing is put on
  the same identity's record first, by a run of its own, and is absent from this
  run entirely: what correlates a release is the landing, not the repository.
- `a_release_of_retried_work_is_attributed_through_the_newest_session_of_its_branch`
  is the dangerous half of that. A branch two sessions have worked on — a run that
  landed on it and a later run pinned to the same name, which `onevcs` continues by
  cutting a second session onto its tip and recording the first as superseded — has
  **two** landings, and only one is the work. The release that reaches the run
  carries the second, and the superseded session's own record resolves along its
  retry chain to that same landing when it is read through the public reader. A
  reader that stopped at the superseded copy would answer that the branch had not
  landed, which is the answer that invites re-running work that already merged.
- `a_launch_that_excludes_the_release_kinds_relays_none_of_them` states
  `filters.vcs` as `exclude: [{kind: "release-*"}]` and gets a store with none of
  the three in it and the same session's other records all present — narrowed
  rather than silenced, through the control an operator already has.
- `a_plan_naming_neither_field_runs_exactly_as_it_did` is the other end: a host
  with no release-targets document has no repository with a release phase, so
  nothing is recorded about a release and nothing is read, both sessions close,
  and the run ends exactly where it ended before there was a release record at
  all.

**Three shared-contract departures this change makes, and none of them is made in
`docs/contract.md`.**

*The merged envelope carries a `phase`.* `docs/contract.md` declares the envelope
and does not name the field. It is carried because it is the producer's own
classification of its own event and dropping it in the relay would lose what only
the producer knew — `onevcs` puts a push of the session's branch and a push of the
base it landed on in different phases, and no reader downstream can recover which
one it was. It is **optional and omitted when absent**, inside `v: 1`, exactly as
`onevcs` added it to its copy: a store written before this field round-trips as
its writer wrote it, and everything this crate emits and everything
`oneagentgraph` produces carries none. **Proposal for the planner who owns the
contract: add `phase` to the envelope that document declares, and to the matcher
list beside it.** Until that is ruled on, this crate carries the *field* and not
the *matcher* — the approved matcher list is `source`, `kind`, and the reserved
labels, and a spec naming `phase` is refused by name exactly as the grammar says
it should be, so a launch that wants a phase kept out names the kinds in it.
`tests/contract.rs`'s
`the_envelopes_phase_is_the_siblings_own_vocabulary_and_all_of_it` holds this copy
to the sibling's, exhaustively and in both directions, so a phase either side
grows alone fails `just check`.

*A settled node's session is read again after its follow has ended.* The contract
says a lifecycle node's session is followed "from the moment there is a token
until the session closes", with a read-once fallback for a follow that never
started or did not end cleanly. A release happens after all of that, by
construction, so the record of one cannot reach the store through either. What
the paced read adds is bounded in the two ways that matter: it reads only nodes
whose dispatch has settled, and it relays only the Release phase — every other
record of that session was relayed by the follow that watched it, and the marks it
reads past are the store's own. **Proposal: extend that sentence to say that a
settled node's session is re-read for the releases that carried its work, on the
release watch's interval, until the run ends.**

*Per-stream `seq` on the identity's release record is not contiguous for one run,
and cannot be.* The contract says a consumer detects loss through per-stream `seq`
gaps. That record is the **repository's**, shared by every session in it, and a
run is handed only the events correlated to its own landings — so a gap in that
stream's series is another session's release rather than a record this run lost.
Every other stream in the store is unaffected, and the accounting is kept **per
stream** rather than per read for exactly this reason: one mark over a session's
own records and its repository's releases together would let the higher series
hide the lower one's next record, which is a relayed record lost in silence.
**Proposal: say in the contract that a relayed stream a producer shares across
runs is contiguous per producer and not per run.**

## 41. A manager ruling cannot bind a node's judge, and a live-edited node is checked by nothing — OPEN

**Proposal (for the planner who owns the contract): add an `amend` op to the
reply envelope — and **not** to the `monitor` allowlist — with one optional node
field, `amendment`, at plan schema 3; and add an optional launch-level node
validator, named by `--node-validator`, `ONEPIPELINE_NODE_VALIDATOR`, and a
`node_validator` key at launch-config schema 3.**

Two halves of one seam, and the second is where the first is checked.

**A ruling that reaches the worker reaches nobody else.** A node's judge reviews
against `base ⊕ persona ⊕ --task`, and the contract's `context` is the only thing
a manager can send mid-dispatch. It reaches that task declaring itself
non-binding — "This reports observed state and adds no acceptance criteria" — and
a `deliver: live` note reaches it not at all: it is an interrupt against the
agent's control socket, persisted nowhere, so it reaches neither the judge nor a
later dispatch of the same node. Measured: a manager ruled a change out of scope,
the worker complied and re-ran its complete gate green, and seven minutes later
that node's own judge instructed it to **restore** the change — reviewing against
a task that never mentioned the ruling. The worker then held two contradictory
instructions with identical authority, and resolving it took a `retry` with an
amended `task`: killing a live, gate-green dispatch in order to change its bar.

`amend` is that lever. It names a node the graph holds that can still be
dispatched — a node that has settled `done` is refused for the reason `context`
refuses one, since nothing will read the amendment — and carries non-blank text,
a blank one being refused rather than recorded. The text becomes part of the
node's **effective task** permanently: the worker and its judge read the same
sentence on the dispatch that follows the amendment and on every later dispatch
of that node. A turn already in flight is not reached — its task was composed
before the ruling existed, and so was the one its judge reads — which is the
asymmetry with `context`, whose whole point is the turn running now. Repeated
amendments **replace**, because a bar that can only grow cannot be corrected — a
ruling issued and then thought better of would go on binding the judge beside its
own correction, which is the same two-instructions-one-authority failure the op
exists to end. Because replacing loses a ruling where appending would not, a
node's current amendment is readable from the run's `status` view and from its
per-node `results` view before anything replaces it. It is journalled as an
operation of its own, so replaying a run's journal reconstructs the amended task
without re-judging it.

It is rendered **into the task's own `## Acceptance criteria` section**, as one
precedence-resolved acceptance section and never as a section of its own beside
the criteria it overrides: the amendment's clauses go at the end of that section,
under the sub-heading `### Amendment`, one bullet each, and the block opens with
the sentence that states their precedence over the **whole task** — *This node's
manager amended its bar. Every clause below is an acceptance criterion of this
node and takes precedence over the whole task: where a clause here contradicts a
criterion above it, anything the task says elsewhere, or an operational note
below, the clause here wins and the contradicted one no longer binds.* A task
that states no criteria section is given one, immediately **above** its
`## Additional info` where it has one and at the end otherwise, so the block is
above the operational notes either way. Every word the manager wrote is kept and
only the shape changes: a sentence is one clause, a bullet or a numbered item is
one clause each, and a heading — an amendment written as a task states one over
its own bar — is kept as a bold label, since a heading inside the section would
end it. The engine's own check of a node's bar (entry 47) reads the amendment
through the same resolution, so what it can answer about a node is what the
node's judge was handed: the amendment's clauses are criteria, and an original
criterion naming a file the amendment names is superseded rather than read
beside it.

That shape replaced a section of its own. Rendered as `## Amendment` beside the
criteria, opening with *where this section and the operational notes below
disagree, this section wins*, the amendment claimed precedence over the notes
alone and stood as a peer of the criteria it overrode — and a judge reading an
original file allowlist beside the amendment that relaxed it failed a gate-green
node for touching the very script the in-force amendment admitted, so the manager
published the branch and corrected the settlement by hand. The authority sentence
and the placement above the notes were the convention that resolved the earlier
conflicts — both supervisory conflicts in the session this comes from traced to
an instruction's authority being written down nowhere — and they stand; what
moved is the section the sentence is written into and how far the precedence
reaches. The manager-notes block a continuation renders (entry 60) keeps the
older sentence, because that is the authority a delivered note had in the
conversation it reached.

It is **not** on the monitor allowlist. What a node is judged against is a
decomposition decision the monitor's own persona already reserves to the planner,
and an observer that could move a bar could resolve an ambiguity by editing
rather than escalating.

The important half is that the **distinction is instructed** rather than merely
available: `amend` changes what the node is judged against, is permanent, is
visible to every party, and survives a re-dispatch; `context` steers the worker
only, says so, is transient, and does not alter the bar. The persona and the
README state that pairing as the reason both exist.

**And a node introduced by a live edit is validated by nothing.** A plan file is
checked before launch by a host validator that refuses a node whose acceptance
criteria name a procedure instead of a property, are silent about a demand its
resolved review bar makes, or rest on work the dispatch cannot perform. A node
introduced by `add` or `retry` is dispatched identically and reaches no such
check: nothing on the reply path invokes one. Every node introduced by live edit
in one session — three of them — went in unchecked.

Running that validation *inside* this crate is not implementable and that is why
this is a hook. The validator is hundreds of lines of one operator's
host-specific rules, reading that host's dispatch appendix, its shared review
contract, its personas directory, and the personas compiled into the
`oneagentgraph` this crate links — none of which this crate has or should have.
So `onepipeline start` gains an optional **command**: the node crosses as JSON on
its stdin, exit 0 accepts the edit, and a non-zero exit refuses it with the
command's own stderr as the reason, in the same shape a refused op already gets.
Four ops are offered to it, and they are exactly the ones that put unchecked task
prose in front of a dispatch: `add`, `retry`, a `requeue` whose amendment touches
`task`, and `amend`. A launch that names no validator behaves exactly as it does
today.

An accepted edit is offered to it **twice** — once by the submission check and
once by the reconciler — because those two run one validator between them, which
is what makes "applied or rejected with a reason" true: an envelope reaching the
loop may have been written by a build or a caller that did not check. A node
validator is a read-only check of one node, so asking it twice asks the same
question; a refused edit is asked once, because the submission check turns it
away before anything is queued.

The value is the executable itself, invoked with no arguments of its own: this
crate names an external program the way it already names `oneagentgraph`, and a
host needing arguments wraps them in a script — which a host carrying that many
rules has anyway. A validator that cannot be *started* refuses the edit rather
than letting it through, because accepting one would be this crate deciding that
an unenforced rule is no rule, silently, on the path a manager reaches for under
pressure.

It is nameable three ways, like this crate's other launch-level configuration,
and the order between them composes the two rules this crate already states
rather than inventing a third: the contract says of the launch config that *"the
config is the base and each flag overrides the part of it that it names"*, and
every `ONEPIPELINE_*` setting is read as an override of a shipped default. So,
highest first: the flag, then the environment variable, then the launch config
field, then the shipped default of no validator at all. It is resolved **once**,
at the launch, and retained in the launch record beside the graphs — so an
`adopt` replays the validator its launch resolved rather than re-reading an
environment that has since moved.

`node_validator` is a launch-config key versions 1 and 2 never had, so the
version this build writes moves to **3**, the versions it reads keep 2 and 1, and
a document declaring 1 or 2 while carrying it is refused **by that field's name**
— exactly as a version-1 document carrying `pr_author_graph` is. Each key is
refused by *its own* arrival version rather than by the schema's current number,
so a version-2 config naming the drafting graph version 2 introduced is still a
document this build reads.

`amendment` is at plan schema **3** rather than at a schema 4, by entry 40's own
argument: it is optional and omitted when absent, so a plan naming it round-trips
as the file wrote it, there is no document a version-3 reader would refuse, and
there is no field whose absence means something new. The op and the flag arrive
with a **minor** version bump, cut by `release-plz` from the `feat` commit that
introduces them, exactly as entries 39 and 40 did.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and holds it against the types:
the op named here must be one this build accepts and the contract's own list does
not, must round-trip as written, and must be allowed for exactly the authors
named; the node must parse at schema 3 and round-trip exactly as written; the
heading and the precedence sentence must be the constants this crate publishes,
and the rendering must put the amendment's clauses inside the section named,
above the notes, opening with that sentence; and the launch config must
parse at the version stated and carry the key. `tests/e2e/node_validator.rs`
reads the three spellings out of the same block and drives their precedence
against a real validator command, so the order is proven rather than asserted in
prose.

```json
{
  "ops": [
    {
      "op": "amend",
      "id": "build",
      "text": "The redundant comment lines are out of scope for this node: leave them."
    }
  ],
  "monitor_may_issue": [],
  "node": {
    "id": "build",
    "persona": "engineer",
    "task": "## What\nship it",
    "amendment": "The redundant comment lines are out of scope for this node: leave them."
  },
  "heading": "### Amendment",
  "rendered_into": "## Acceptance criteria",
  "precedence": "This node's manager amended its bar. Every clause below is an acceptance criterion of this node and takes precedence over the whole task: where a clause here contradicts a criterion above it, anything the task says elsewhere, or an operational note below, the clause here wins and the contradicted one no longer binds.",
  "validator": {
    "flag": "--node-validator",
    "environment": "ONEPIPELINE_NODE_VALIDATOR",
    "config_key": "node_validator",
    "config_schema_version": 3,
    "precedence": ["flag", "environment", "config_key"],
    "ops_offered": ["add", "retry", "requeue", "amend"]
  }
}
```

## 42. `adopt` takes no flags, so a run can only be recovered attached — OPEN

**Proposal (for the planner who owns the contract): state the adoption verb as
`onepipeline adopt RUN [--attach|--detach]`, the same pair `start` carries one
paragraph earlier, with the same default and the same meaning — and say of the
detached form that the driver it retains is `onepipeline drive-run RUN --adopt`,
which is where the adoption is recorded because it is the process that takes the
lock.**

The contract spells one way in: *"`onepipeline adopt RUN` attaches a fresh
driver to an intact ledger"*. `start` has both forms in the same paragraph, and
adoption is the documented way back from a driver that died — so a manager
supervising several runs at once could recover one of them only by blocking the
session watching the others. The way out an operator reaches for is
backgrounding the launcher by hand, which is the pattern this host's own
operating doctrine spends a paragraph forbidding: a missing flag that pushes a
person into a defect is not merely an inconvenience.

Adoption has an ordering the launch verb does not, and it is what decides where
the work goes. `adopt` checks ownership, refuses a run something is genuinely
driving, ends a driver holding a run nothing is driving, and **takes the
ownership lock before anything is written** — because an adoption that recorded
itself and then lost that race would leave the record naming a process that is
not driving the run. A detaching launcher cannot hold that lock on the driver's
behalf: it is about to exit, and the lock is released when it does. So the split
is by what each process can be the single writer of. The launcher makes every
check — they are refusals an operator has to see, and a detached one would
otherwise answer through a log file nobody is reading — and ends the parked
driver, saying so on its own stderr. The **retained driver** takes the lock and,
under it, counts the adoption, moves the dead driver's record aside, journals
`driver-adopted`, launches the observer, and writes the record naming itself.
One writer of the lock and one writer of the pid, and between the launcher's
last check and the driver being up the run reads exactly as those checks left
it: undriven, and adoptable again.

The launcher still waits, exactly as `start --detach` waits: it returns when the
record names the process it retained, and a driver that died on its way up is
the refusal it is, carrying the tail of what that driver said out of a log the
launcher is about to walk away from.

**What this crate does today.** `adopt` takes `--attach` and `--detach`, which
refuse each other and default to attaching, so an adoption naming neither is
exactly the adoption this verb has always performed. Detached, it prints the
same launch record a detached `start` prints — the run, the driver's pid, and
the two verbs that reach it. The hidden `drive-run` verb entry 25 records grows
one hidden flag, `--adopt`, which is the adoption's own bookkeeping done where
the lock is; it stays `hide = true` and stays reached by
`scripts/smoke-published.sh` under the same requirement. `tests/e2e/driver.rs`
drives all four outcomes against the real binary over a real run root: the
detached adoption whose driver holds every claim the run records, the one whose
driver dies on its way up, and the pair refusing itself.

## 43. One thing Contract F could not be compiled exactly as written — RESOLVED

**Ruling: link the store, so the variable names nothing and is retired.** The planner who
owns the contract ruled it with the change that moved the engine onto the linked store
(`onepipeline - consume onetaskgraph via SDK/crate not binary`): the engine no longer names
an `onetaskgraph` executable at all. The store
is linked — `onetaskgraph-core` is a normal dependency and every plan read and every
write-back call goes through its `Engine` in process — so there is no binary for
`ONETASKGRAPH_BIN` to name, and nothing reads it as one. What is left of the collision
is kept closed from both sides: the store's own environment layer reserves the name
(onetaskgraph skips it as a setting from the release this build links), and
`taskgraph::environment` leaves it out of the environment the engine hands
`config::load` in any case, so a host that still sets it reads its plans exactly as one
that does not. `taskgraph::tests::the_retired_binary_variable_never_reaches_the_stores_configuration`
holds the second half, and `tests/e2e/store.rs`'s journey that launches with the
variable naming a path that fails if executed holds the whole of it end to end.
`docs/contract.md`'s launch paragraph now says the store is linked and the variable
names nothing, as the planner who owns the contract directed with the change that
linked it. The entry as it was opened follows, for the record.

The launch contract that replaced the plan file is implemented as it is written,
with one exception, where its environment-variable spelling collides with the
child product's configuration namespace.

*`ONETASKGRAPH_BIN` is a name that product's own environment layer already
claims.* The contract names the variable, and it is the one this build reads. But
`onetaskgraph` reads its **whole configuration** from `ONETASKGRAPH_`-prefixed
variables, where the suffix is a dotted setting path — so a child spawned with
`ONETASKGRAPH_BIN` still set is a child told to configure a setting called `bin`,
and it refuses the read by name. This build therefore removes the variable from
the child's environment before spawning it. **Proposal: either keep the name and
say in the contract that it is not passed through, or move it to a name outside
that product's namespace — `ONEPIPELINE_ONETASKGRAPH_BIN` is what this crate
already calls the equivalent for `oneagentgraph`.**

## 44. The minimum `onetaskgraph` this build needs is not a released version — RESOLVED

**Ruling: link the store, so there is no minimum to check, because nothing is installed
to check it against.** Ruled with entry 43, by the same change. The store is linked, so the release that answers is the one `Cargo.lock`
resolves — named once in `[workspace.dependencies]` and recorded in the engine's bill of
materials like every other linked library — and it cannot be below anything this build
reads, because this build is compiled against it. `CHECKED_MINIMUM`, the `--version`
probe, the install hint, `justfile`'s `onetaskgraph-version` and `_ensure-onetaskgraph`
are gone, and so are the journeys whose subject was a binary below the floor or one that
reported no version. What holds the release now is
`linked_engines::every_onetaskgraph_crate_in_the_lock_is_the_one_release_the_manifest_names`,
which fails if the lock resolves two releases of the family, if the lock and the manifest
disagree, or if anything this repository installs as an `onetaskgraph` binary names another
release. The ruling below stands as the record of what the floor was.

**Ruling: accept the proposal. onetaskgraph released the surface, so the floor is
a release and the checks install one.** The revision the checks pinned is four
commits before onetaskgraph `v0.2.0`, so every release from 0.2.0 carries the
reserved metadata map and `>= 0.2.0` separates an install carrying it from one that
does not, exactly. The contract states the floor only as the minimum this build
requires and names no version, so nothing in `docs/contract.md` changed.

**What this crate does today.** `src/taskgraph.rs` declares `CHECKED_MINIMUM`
0.2.0, and a launch through the released 0.1.0 is refused by version, naming the
minimum, rather than reading every task as one with no `onepipeline.id`;
`FIRST_REVISION` is gone. `justfile`'s `_ensure-onetaskgraph` installs the published
release named once, in `onetaskgraph-version`.
`taskgraph::tests::the_release_the_checks_install_meets_the_floor_and_is_named_once`
fails if that release falls below the floor or the recipe stops reading it,
`provisioning::unix::provisioning_replaces_a_wrong_version_on_path_with_the_pinned_release`
drives the recipe and requires the release it names, and
`store::an_onetaskgraph_below_the_minimum_refuses_the_launch_naming_both_versions`
drives the refusal of 0.1.0 against the real binary. The entry as it was opened
follows, for the record.

`src/taskgraph.rs` declares `CHECKED_MINIMUM = "0.1.0"`, which is the version the
binary carrying the surface this mapping reads **reports**, and the launch refuses
anything below it. But the reserved metadata map every field of the mapping rides
on landed in that repository *after* its 0.1.0 release and before the next one, so
the published 0.1.0 does not carry it: a host that installed from crates.io today
passes the version check and then answers every project read with a task carrying
no metadata at all, which this build refuses as a task with no `onepipeline.id`.
The refusal is correct and names the key, but it names the wrong cause.

This repository's own checks do not depend on that gap: `justfile`'s
`_ensure-onetaskgraph` installs the revision pinned there, which is the one
carrying the surface. **Proposal: when onetaskgraph cuts the release that carries
custom metadata, raise `CHECKED_MINIMUM` to it and turn the justfile's revision
pin into a version.** Until then the floor is the honest one — the version the
binary this build is checked against reports — rather than a number invented for a
release nobody has published.

## 45. A reply envelope is checked one command at a time, so nothing reviews the edit — OPEN

**Proposal (for the planner who owns the contract): add a second, launch-level
hook — an **envelope reviewer**, named by `--envelope-reviewer`,
`ONEPIPELINE_ENVELOPE_REVIEWER`, and an `envelope_reviewer` key at launch-config
schema 4 — invoked once per accepted reply envelope, after every command in it
has passed this crate's own validation and the per-node validator of entry 41,
and before any of its operations is committed.**

Entry 41's validator closed the hole it was written for and cannot close this
one. It is invoked **per command**, inside the compile step, and is handed one
node serialized on its own: no goal, no siblings, no dependency edges, and no
plan. So a reply carrying several related ops is seen as several unrelated
nodes, and nothing checks two added nodes that duplicate each other, a contract
seam *between* two nodes of one edit, the dependency edges the edit introduces,
or whether the edited graph still delivers the run's goal. Those are the checks
a plan-quality reviewer makes over a whole plan, and no per-command prompt can
carry them.

Measured: a manager under quota pressure took over a failed planner's work and
wrote a node's acceptance criteria directly, with no research into the
repository the node targeted. The criterion it wrote — that no dependency
requirement in any manifest may change and the diff must touch the lockfile
alone — contradicted a rule that repository states in its own test suite beside
the assertion enforcing it. The dispatch correctly refused to weaken the check,
stalled, and reported the conflict, costing a dispatch and a relaunch. A
deterministic check cannot see that class of failure — the criterion is
well-formed, and only the target repository knows it is wrong — and a per-node
prompt cannot see the half of it that lives between nodes.

One document crosses the reviewer's stdin: the run's **goal**, every node the
envelope introduces or changes as a `changes` list carrying the **op** that
produced each, and the **plan** they are being edited into, as the envelope
leaves it — so the reviewer sees the graph the run would converge on rather than
one it has to assemble, and which nodes are the edit rather than its context is
the list rather than a diff it works out. The goal is hoisted out of the plan it
is also part of, because it is what the whole envelope is judged against. The
ops that put a node in `changes` are the four entry 41's validator is offered —
`add`, `retry`, `amend`, a `requeue` carrying an amendment — plus `reparent`,
which changes the edges a whole-plan review is about; a `requeue` is here on any
amendment rather than on one touching `task`, because a changed turn budget is
part of the node the reviewer reads. `drop`, `cancel`, `context`, `attest`,
`complete`, and `finding` add no node to the list, and the plan is where a
review sees what they did.

Exit 0 accepts the envelope. A non-zero exit refuses it **whole** — no command
of it half-applies — carrying the reviewer's own stderr, bounded and
control-stripped exactly as entry 41's refusals are, and naming every op and
node the envelope carried, because an envelope is no longer one command and a
reason nobody can locate is a reason nobody can act on. That list is wider than
the document: a `drop` reaches the reviewer as the plan it leaves behind rather
than as an op of its own, and a refusal is still read by somebody looking for
what to change. Its stdout goes nowhere,
because this runs inside `reply`, whose own stdout is a parsed verdict. It
**fails closed**: a reviewer that cannot be started refuses the envelope, for the
reason entry 41's validator does. A launch that configures none behaves exactly
as it did before this hook.

**The refusal names the node the reviewer objected to**, which is not the set the
envelope carried: the envelope is no longer one command, so a reader given only
the list it held still cannot tell which node to go and change. Only the
reviewer knows which one, so it **declares** it, on a line of its stderr reading
`objection: cover` — the prefix matched case-insensitively, one line per node,
anywhere in what it says, and repeatable for an objection about the seam between
two of them. A prefix on the stream the hook already has, rather than a second
channel: its stdout is a parsed verdict's and unavailable, and a JSON answer
would make every host's reviewer a serializer to say one node's name. The
declarations are lifted out of the stderr before the rest is quoted, so a
refusal does not read the same name back in front of the reviewer's own
sentence.

A reviewer that declares nothing is not refused for it — the shell scripts
written against this hook before the line existed declare none — and it is not
reported as objecting to everything either. The refusal states which of three
answers it got, because a reader acts differently on each: a node the envelope
changes is one to go and fix, a name the envelope does not carry is the reviewer
pointing somewhere else (at a node already in the plan, or at nothing), and no
declaration at all is a refusal whose target is simply unstated. Reporting the
third as the first, by listing every node the envelope carried, is the failure
the declaration exists to end.

**An accepted envelope is offered once**, which is the one property that does not
follow entry 41 — that validator is offered an accepted edit twice, at the
submission check and again by the reconciler. Three reasons, pointing the same
way. Asking twice is free for a read-only script; this hook exists for a review
no deterministic check can make, so the host answering it is plausibly an agent,
and a second offer is a second bill for one question. The submission check is
also the only place a refusal can still be **whole**: the reconciler applies an
envelope's commands one at a time and stops at the first refusal, so a reviewer
consulted there would be answering about edits already committed. And it is the
one door `reply` and the library's submission share — every envelope either of them
queues passes that check — so once there is once per envelope rather than once per
path. It is not the only door to the durable queue: the bus appends what the planner
channel's layout passes, so an envelope sent with `onemessagebus send` reaches the
queue without this check and without `reply`'s decoding, and what the reconciler
does with one it cannot decode is entry 104's. The code records this reasoning where
it makes the choice.

It is nameable three ways, in the order entry 41 states and for the same reason:
the flag, then the environment variable, then the launch config field, then the
shipped default of no reviewer at all. It is resolved **once**, at the launch,
and retained in the launch record beside the validator — so a `reply` typed in
another shell, and a driver a fresh `adopt` starts, use the reviewer the run was
launched under.

`envelope_reviewer` is a launch-config key versions 1 to 3 never had, so the
version this build writes moves to **4**, the versions it reads keep 3, 2, and 1,
and a document declaring an earlier one while carrying the key is refused **by
that field's name** — exactly as a version-2 document carrying `node_validator`
is. A key present and blank is refused by name too, as `node_validator` is: it
arrives with this version, so no config on disk carries one. The hook arrives
with a **minor** version bump, cut by `release-plz` from the `feat` commit that
introduces it, exactly as entry 41's did.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and holds it against the types:
the flag must be one `start` takes, the config key must parse at the version
stated, and the document must be built out of this crate's own published shapes —
each `changes[].node` a plan `Node` and `plan` a `Plan`, both round-tripping as
written. `tests/e2e/envelope_reviewer.rs` reads the three spellings, the
`ops_listed_as_changes` list and the `objection_prefix` out of the same block and
drives them against a real reviewer program — every op the protocol has, through
the real CLI, held against that list in both directions, and a declaration
composed from that prefix held against the node the refusal then names — so what
a reply actually hands a host, and what it reads back from one, is proven rather
than asserted in prose.

```json
{
  "reviewer": {
    "flag": "--envelope-reviewer",
    "environment": "ONEPIPELINE_ENVELOPE_REVIEWER",
    "config_key": "envelope_reviewer",
    "config_schema_version": 4,
    "precedence": ["flag", "environment", "config_key"],
    "offers_per_accepted_envelope": 1,
    "objection_prefix": "objection:",
    "ops_listed_as_changes": ["add", "amend", "reparent", "requeue", "retry"],
    "document": {
      "goal": "close the coverage gap",
      "changes": [
        {
          "op": "add",
          "node": {
            "id": "cover",
            "persona": "engineer",
            "task": "## What\nadd the missing tests",
            "deps": ["build"]
          }
        }
      ],
      "plan": {
        "schema_version": 3,
        "goal": {"text": "close the coverage gap"},
        "name": "coverage",
        "concurrency": 4,
        "tasks": [
          {"id": "build", "persona": "engineer", "task": "## What\nbuild it"},
          {
            "id": "cover",
            "persona": "engineer",
            "task": "## What\nadd the missing tests",
            "deps": ["build"]
          }
        ]
      }
    }
  }
}
```

## 46. A dispatch death is classified off standard error, and the producer's own statement of it is relayed and never read — OPEN

**Proposal (for the planner who owns the contract): amend the `dispatch-died`
sentence to say the word and its `cause` are taken from the producer's own
`member-died` event where the producer published one, and from the failure's
detail where it did not.**

The contract fixes the mechanism as well as the outcome:

> A dispatch that ended for a reason that is **not the agent's verdict on its
> task** settles `dispatch-died` and not `task-failed`, chosen by classifying the
> failure's own detail rather than by inspecting the branch.

That mechanism is lossy in the case it exists for. The detail is the graph run's
standard error, and this crate reads a delimited token out of it only where the
sentence also names the machinery — so a producer whose sentence classifies
nothing settles `task-failed`, which is the word a node whose *judge rejected its
work* settles under. Measured: two nodes of one workstream reached a full green
gate, recorded exit 0, then died to their provider, and both were reported as
agents that had failed their tasks; eight of that workstream's fourteen nodes had
to be verified and landed by hand off readings of that kind.

The classification was never missing. `oneagentgraph` publishes a `member-died`
the moment one of its members goes, and its payload carries the liveness `rule`
that fired and a **typed, closed** `cause` — `auth`, `rate_limit`, `quota`,
`spawn`, `protocol`, and the rest. This crate relays that envelope into the run's
journal and, before this, read nothing off it: the one statement of what killed
the dispatch that came from the layer that knows was on the run's own stream, and
the settlement was decided from a sentence instead.

So the code now takes the producer's stated death first and the detail only where
there is no such event, which keeps every producer that publishes none settling
exactly as it did. Everything the contract *promises* about the outcome is
unchanged and better served — the word is still `dispatch-died` and never
`task-failed`, `cause` is still the producer's own classification carried as the
producer spelled it, `branch` and `head` still ride the settlement, and the
per-node views still name the cause and where the work is. What diverges is the
one clause naming the source: the contract says the detail, and the code says the
producer's statement of it, falling back to the detail.

The cause is carried as the **string the producer wrote** rather than
deserialized through that library's `Cause`, and deliberately: the producing
program is resolved on the `PATH` at dispatch time and may be a newer release
than the one this build links, and its payload type is `deny_unknown_fields` — so
reading the payload through it would turn a cause added upstream into an
unreadable envelope and settle the node `task-failed` again, which is the report
this exists to stop. The value crosses the same token check every other relayed
classification does.

Driven end to end by
`lifecycle::a_dispatch_whose_member_died_is_settled_from_the_classification_its_producer_published`,
against a producer that publishes the death on its stream and says nothing
classifiable in its exit sentence, so the word and the cause can only have come
from the event.

## 47. A criterion naming a value in a file is checked by nobody, on a branch that holds the answer — OPEN

**Proposal (for the planner who owns the contract): add one kind to this
library's closed set, `criterion-checked`, and one sentence saying that a
settling lifecycle node's criteria are compared against its own branch where a
criterion names a literal value in a named file — reported as a finding, never
as a verdict.**

The contract says what settles a node and says nothing about its acceptance
criteria being read. They are prose, and every reader of them in a run is a
reader of prose: the worker, its judge, the observing monitor, and the manager.
So a criterion reading *"the shared e2e journey row for this source is
`complete_dataset: true`"* shipped against a file that read `complete_dataset:
false` — a boolean literal, in a named file, negated, with no caveat and no
amendment anywhere — and it passed all four, because not one of them opened the
file.

At settlement that comparison costs one read. The node's branch is checked out
in the worktree its `onevcs` session opened, and the criterion names the file
and the value. This build now makes it, and reports what came back.

**It reports a finding on the node; it never fails the node by itself.** A
mechanical check that could fail a node would be a new way for correct work to be
failed on a demand nobody wrote, which is the class of failure this exists to
close rather than to widen. The node settles on its dispatches and its
publication exactly as it did before, and the finding — non-blocking, on the
node's own workstream — names the criterion, the file, the literal it expected
and what the file holds instead, so a manager rules on it.

**It recognises only what it can be sure of, and says nothing about the rest.**
A criterion is read only where it parses into "this named file holds this
literal": exactly two backticked spans in one bullet of the task's `##
Acceptance criteria` section, one of them shaped like a path and the other not,
in a sentence carrying no negation. Everything else — one span, three, two
paths, two literals, "no longer contains", a path climbing out of the worktree —
is declined, and a declined criterion is not a finding, not a warning and not a
record. It is silence. A checker that guessed would raise false findings on
sound work, and a tier that cries wolf is one a reader learns to skim, which
costs more than the tier is worth. Under-reaching is recoverable; over-reaching
trains the reader to ignore it.

**What it opens is inside the node's branch, checked twice.** A criterion's path
is validated where it is parsed — no absolute path, no `..`, no drive prefix, no
whitespace — and the type carrying it has no other constructor, so an unvalidated
path is not representable past that point. That is the lexical half; the other is
that a branch resolves paths, and a committed symlink at `notes.md` pointing at
`/etc/passwd` is relative by every lexical rule there is. So the read
canonicalizes the worktree and the path and refuses one that is not under the
other, as the same third answer below rather than as a comparison against
something off the branch.

**A file the branch will not give up is a third answer.** Absent, a directory,
not text, or past the megabyte this reads — a lettered extension is all a path has
to look like, so a mistyped criterion can name a vendored archive, and searching an
artifact for a literal is not a comparison anybody asked for: the check compared
nothing, and says so. `unread` is carried through the
run's own record as its own word beside `match` and `mismatch`, and is never
folded into either — for the same reason entry 40's *not answered* is never *not
released*.

The three answers are **one field on one kind** rather than the presence or
absence of a record, so a reader asking "was this criterion checked, and what
came back" is answered the same way for all three and never has to read one of
them off silence. `criterion-checked` carries `criterion`, `file`, `expected` and
`answer`, plus `holds` on a mismatch and `reason` on an unread one; every text is
inside the payload bound this library already promises. It arrives with a
**minor** version bump, cut by `release-plz` from the `feat` commit that
introduces it, exactly as entries 39 and 40's additions did.

Scope is the lifecycle node, because the branch is: a direct agent node works in
the project directory and has none, and a node whose every step declared no diff
opened no session, so there is nothing to read and nothing is reported. And it is
the **settling** attempt: a publication that failed leaving the work on its branch
is asked again rather than read, and a node holding its branch for a human step
has not run the steps after it — so one settled node produces one comparison per
criterion rather than one per attempt.

**The block below is the source.** `tests/contract.rs` parses it out of this
file: every event kind named here must be one `PipelineKind` carries and the
contract's own list does not, and the surface kind a mismatch is raised under
must be one this build parses. The three answers are held against the enum that
spells them by
`criteria::tests::the_three_answers_are_the_ones_the_divergence_record_names`, in
the module that owns them — they are private vocabulary, so the public-surface
test cannot reach them and the gate lives where it can.

```json
{
  "event_kinds": ["criterion-checked"],
  "answers": ["match", "mismatch", "unread"],
  "surface_kind": "finding"
}
```

Driven end to end by `tests/e2e/criteria.rs`, against a real branch: a criterion
the branch contradicts, the same criterion on a branch that holds it, a node
whose settlement is unchanged beside the finding, prose that is reported nowhere,
the three ways a branch withholds a file, a bar written the other way round and
one wrapped over two lines, a bar stated in an amendment and in two steps and
read once each, a node whose dispatch failed and one a supervisor cancelled being read all the
same, a
node with no branch reporting nothing, a node re-dispatched after a failed
publication being read once at its settlement rather than once per attempt, a
workstream read where it is held for a person and not again afterwards, and a
symlink resolving off the branch refused rather than followed. That last journey
needs a committed symlink and so runs on the hosts that have them; the
containment check itself is platform-independent and
`criteria::tests::a_path_the_branch_resolves_outside_the_worktree_is_not_read`
holds it either way.

## 48. A dispatch has nowhere of its own to write, and what it invents collides — OPEN

**Proposal (for the planner who owns the contract): state
`ONEPIPELINE_NODE_SCRATCH_DIR` beside the run id in what a node dispatch's
environment carries.**

The contract says what a dispatch is given — its graph, its task, its labels, its
controls and its workspace — and says nothing about a place of its own to write.
So a dispatch that needs one invents it, and what it invents collides, because
every dispatch of every run on a host invents it out of the same few facts. Three
collided in one day and not one of the three failures read as what it was: two
deterministic tiers deadlocked against one lock with both logs frozen, two
whole-suite runs wrote into one log and left `SIGTERM` lines that read exactly
like test failures, and one worker read another workstream's coverage output as
its own. None of those announce what they are — a frozen log reads as a hung
command, and another workstream's numbers read as yours.

So `executor::prepare_dispatch_env`, which already composes the ask seam's run id into
every node dispatch, composes one more name:

> **`ONEPIPELINE_NODE_SCRATCH_DIR`** is exported into the environment of every
> node dispatch. Its value is an **absolute path** to a directory that **exists
> and is writable** before the dispatch's first turn runs. It is **unique to that
> dispatch** — a retry, a requeue, and a resumed pin of the same node each get a
> different directory, as does every node of every other run — and it is **never
> removed while that dispatch is running**. The engine creates it; the dispatch
> may write anything it likes below it. Nothing else is promised: the spelling of
> the path is not part of the contract and no consumer may derive one path from
> another.

The directory sits under the run's own directory where there is a run, so a run's
scratch is thrown away with the run rather than accumulating under a shared
temporary root nobody owns, and under the process's temporary directory for a
dispatch outside one. Uniqueness is the directory's **creation** rather than its
name: `create_dir` refuses one that is already there, so the first spelling this
process can create is one no other dispatch was given — which a name minted from a
pid and a counter would not be, because a host reissues pids and a counter starts
again in every process.

**Where the pair lives, because that decided where the dispatch runs.** An
environment is per *process*, and `oneagentgraph` 0.2.18 onwards composes a
member's from the **hosting** process's rather than from the launch it was given —
`crate::agentgraph::export` says so, and says a per-node value must never come
through it. So a per-dispatch pair and the library backend cannot both be had: a
driver running two dispatches in one process would export one value over the
other, and each turn would read whichever dispatch wrote last. Measured, on the
journey below with the isolation removed: three concurrent turns, one directory
between them, and it was not the directory of the dispatch that had been given it.

There is no per-launch seam upstream to reach for — `run::start`'s `env` map
expands a graph's `env:` block and is then exported process-wide too, `--set`
reaches only the graph document, and neither `GraphConfig` nor `OneharnessMember`
carries a per-member environment, at 0.3.13 or at 0.3.14. Asking for one is a
proposal to *that* producer, and this entry still carries it: a per-member
environment on the sibling's launch request would let a dispatch stay in the
driver.

Until then the pair gets what an environment needs, which is a process. A
`Launch` declares whose its pairs are — `Environment::Shared` for the run id and
the ledger root, which are constant for a driver, and `Environment::PerLaunch`
for a dispatch's own — and `GraphRun::start` sends the second down the subprocess
backend, which sets the pairs on the command it spawns. That process is **this
executable** at `drive`, not an installed sibling, so nothing about the
composition changes: the graph under the dispatch is still this build's own
`oneagentgraph`, running in-library one process further down. What it costs is one
child process per dispatch, and what it buys is a value no concurrent dispatch can
read or overwrite. The observer graph keeps `Shared` and stays in the driver.

Two things follow that are worth stating, because both were observed rather than
predicted. A launch the runner **refuses** is now that child's settlement rather
than a refusal to the caller, so `lifecycle`'s drafting path says every one of its
dispatch endings out loud rather than only the arm one deployment reached. And two
dispatches started on the same pass no longer collide on the sibling's own naming
of a library run's state directory, which is the clock and the process.

**The residual, and it is the consumer rather than the product.** Retaining a
process means knowing which file answers this crate's command line, and
`current_exe` cannot say: this crate is a library as well as a binary, so a
consumer that linked it and reached the executor seam directly would have had its
*own* program spawned with a verb it has never heard of. `crate::run` is what
knows — parsing this crate's `Cli` is what makes a process one that speaks it —
and it records it there. A consumer that never goes through it, and names no
sibling at `ONEPIPELINE_ONEAGENTGRAPH_BIN`, has no process to be given and its
dispatches stay in its own, sharing the pair exactly as before. That is the
contract's own example — a dispatch built outside a run — and
`contract::a_dispatch_built_outside_a_run_still_carries_its_controls_into_the_launch`
is what drives it, refusal and all. Every dispatch the `onepipeline` binary makes
is on the first side of that line.

Driven end to end by
`scratch::a_dispatch_is_given_an_absolute_writable_directory_of_its_own`, which
reads the value out of the run's own store and the directory off the filesystem,
by
`scratch::every_dispatch_of_one_node_is_given_its_own_directory_and_none_is_taken_away`,
which is the requeue — the one set of dispatches that agree on every name a path
could have been derived from — by
`dispatch::a_dispatchs_scratch_directory_reaches_the_turn_the_library_backend_runs`,
which reads it off the harness child at the bottom of the real stack, and by
`dispatch::concurrent_dispatches_each_hold_their_own_scratch_directory_throughout`,
which holds two dispatches at a barrier that releases only when both are inside
their own dispatch, and asserts there that each holds its own directory, that
neither's value moved between its two readings, and that both directories are
still there and writable.

## 49. A node its provider killed settles under the word for work that failed — OPEN

**Proposal (for the planner who owns the contract): narrow the `dispatch-died`
sentence with a `provider-failed` of its own, and state that a published death is
reconciled against the record of the turn it names before anything acts on it.**

Two defects on one classification field, and they are the engine's half of the
most expensive one this crate has produced.

**The word.** A node a provider killed settled `task-failed` — or, since entry
46, `dispatch-died` — while the journal beside it said `provider-failure` in the
producer's own liveness vocabulary. `task-failed` sends the reader to look for
what the work got wrong, when nothing was wrong with the work at all; the general
`dispatch-died` covers a heartbeat that stopped, a stall and a signal too, so it
does not say it either. So a death whose rule is `oneagentgraph`'s own
`Rule::ProviderFailure` now settles **`provider-failed`**, carrying the same
`cause`, `branch` and `head` the general word does, and `results` and `status`
both say what it means in one sentence. Every other death still settles
`dispatch-died`, and a node that failed its own task still settles `task-failed`,
so the new word names provider deaths and nothing else.

**The death.** `provider-failure` is the producer saying its member *exited
without a report it could settle on*. That is a claim about a turn, and the turn
has a record: `oneagentgraph` closes a turn only on a harness record it could
settle on — a run that reported `ok` and exited `0` — and the close carries what
that one turn was billed. Where a turn is both opened and closed with billed
usage on this dispatch's own stream, the record says the opposite of the death
about that same turn. One field was trusted over that record: two finished
dispatches were settled as deaths, about $24.72 of billed work was discarded, and
both completion reports were lost — one of them on a turn whose own record read
`status: ok`, `exit_code: 0`, `cost_usd: 12.11` and a completion message saying
the work was green.

So a `provider-failure` is reconciled against the record for the turn it names
before it is acted on, and where the record contradicts it the death is not read
at all — neither from the event nor from the sentence the dispatch exits on, which
is the same producer saying the same thing less precisely. The turn a death is
about is the one its member had **open**, because a `member-died` names none; a
member with no turn open has no record to reconcile against and its death stands
unchanged. Only the provider rule is reconciled this way: a heartbeat, a stall and
a signal are statements about the member *after* whatever turn it completed, so a
completed turn beside one of those contradicts nothing.

A node whose death was contradicted settles the plain `task-failed` — nothing here
can say the work passed a bar no report was ever settled against — carrying the
commit its branch was left at, so nobody has to open the journal to find out
whether there is finished work behind it.

What diverges is the settlement vocabulary, which the contract fixes: it names
`dispatch-died` and not `provider-failed`, and it says nothing about reconciling a
death against a turn record. Everything else it promises is unchanged.

Driven end to end by
`lifecycle::a_provider_death_the_turns_own_record_contradicts_is_not_settled_as_one`,
whose producer publishes both halves exactly as the incident did, by
`lifecycle::a_task_its_agent_failed_and_a_dispatch_its_provider_killed_settle_under_different_words`,
which is the pair without which the word proves nothing, and by
`lifecycle::a_dispatch_whose_member_died_is_settled_from_the_classification_its_producer_published`
and
`boundary::a_published_death_decides_the_settlement_ahead_of_the_sentence_the_dispatch_exits_on`,
which carry the new word through the results and the read-only views.

## 50. A settled node reaches its board under a word for something else — OPEN

**Proposal: the status a node is projected under is the settlement's own word,
and the change that closed it is recorded beside it.**

The contract fixes what write-back writes, in the sentence beginning *"Status
writes back; the journal does not move"*:

> As a node's state changes, onepipeline writes that state onto its task's status
> category: `todo` while it waits, `in-progress` while it is dispatched, `done`
> when it settles done, and `cancelled` when it is parked or dropped.

Compiled exactly, that says two things a person reading a board acts on wrongly.
A node that **failed** is not named at all, so it took `done` — the same word a
merged node gets, with only a nested `outcome: task-failed` to disagree — and a
manager reviewing a board saw one word for work that merged and work that was
thrown away. And `cancelled` covers both a park and a drop, so a node the planner
idled and a node the engine stopped are indistinguishable, though only one of
them is coming back.

So the code writes the settlement's own word: `done` for a node that is done,
`failed` for a task failure, `provider-failed` for the provider death entry 49
introduced, `cancelled` for a cancel, `parked` for a planner's own idle, and
`skipped` for a node a failed dependency made unsafe. `in progress` is unchanged,
and a node the run has not started is written `queued` while a driver drives the
run and `todo` at closeout — see below.

**What that costs, and why it is the cheaper of the two.** A onetaskgraph status
is a *name* and a normalised *category*, a `project copy` carries both, and a
destination refuses a pair it would read differently — so a name outside that
seven-word vocabulary can only be written where the destination normalises it the
same way this shadow does. Five of the nine words this projection writes *are* a
category — `todo`, `queued`, `in progress`, `done` and `cancelled` — and are unaffected.
<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This open
divergence is the repository's required record of the dependency behavior that makes
its projection incomplete. The implementation source is cited at each GitHub Projects
claim; onetaskgraph's disabled-status tests and `onetaskgraph-unknown-status` e2e journey
are the reconciliation named by the owning plan, and adding that sibling work or a
cross-repository gate is outside this entry's documentation-only correction. -->
The other four — `failed`, `provider-failed`, `parked` and `skipped` — are names the
vocabulary has none of. The `local-md` source reads each as the `unknown` category
and keeps its name, so its default mapping accepts the copy and the word arrives.
The `github-projects` source instead ships `unknown` disabled in
`crates/onetaskgraph-github-projects/src/lib.rs`. That source writes the target board
Status option rather than the incoming word, as
`crates/onetaskgraph-github-projects/src/lib.rs` describes, and refuses the copy until
`status_mapping.unknown` names a board Status option, as enforced in
`crates/onetaskgraph-github-projects/src/lib.rs`. A board projection therefore needs
that mapping configured. A closed state is not a remedy for `unknown`: it reads back
as `done` or `cancelled`, so a copy under one of the four settlement words would never
settle.
<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

**Beside the word, what closed the node.** The contract says only that "the
settlement detail goes to reserved metadata", and it did: the whole settlement
payload, nested, under one key. Nothing on the item named the change. So a settled
node now also carries `onepipeline.landing` (`landed` or `unlanded`),
`onepipeline.landing_commit` (the commit the change reached its base at) and
`onepipeline.change_url` (where a person reads it) — each written **only where the
run observed one**, so a node with no change of its own carries none of them
rather than an empty value a reader would have to interpret. The fourth,
`onepipeline.landing_evidence`, is written only where the landing rests on
something other than the run's own observation: a landing an operator stated on
`settle`, named by its tier, with the stated reference in the commit or URL key —
entry 57 records the interpretation.

**And a projection that fails now says so to somebody.** The contract's "write-back
is best effort and retried off the reconcile loop: a slow or unavailable store is
reported and never changes an edit ruling, a node settlement, or a scheduling
decision" is unchanged in every part except *reported*: that was one line on the
driver's standard error, which a detached run writes to a log nobody opens, and the
run settled identically either way. A failed projection now also raises a
non-blocking planner surface naming the project, the items it was carrying and the
reason. It still changes no ruling, no settlement and no scheduling decision.

**While a driver drives the run, the run holds a claim on its whole plan.** A node
the run has not started — pending, ready, waiting or blocked — is written `queued`,
and every driver, whether a launch or an adoption started it, waits before its first
dispatch for one attempt at its first whole projection, bounded by the store command
deadline; an attempt that fails or times out raises the unprojected surface, and the
dispatch goes ahead. Later projections stay off the reconcile loop. At closeout,
settled or stopped, a node that never started is written `todo`, which releases the
claim — and because a stop's signal ends a driver where it stands, the `stop` verb
makes that projection itself. A driver adopting the run writes those nodes `queued`
again before its own first dispatch. Against a store reporting a version older than
`WRITEBACK_DELIVERS_FROM`, the first release carrying `queued` and `delivers`,
unstarted nodes are written `todo` throughout, no task carries `delivers`, and a plan
whose tasks deliver tickets is told once, on the driver's standard error, why they
are not moved.

**Beside the status, the one task field the write-back owns: `delivers`.** A node's
`delivers` is read from its task's own `delivers` field — never from metadata, so a
task stating `onepipeline.delivers` is refused as not a node field — and written back
onto the shadow task's top-level `delivers`, every entry qualified. It is plan-declared,
and a copy is a total replacement, so leaving it out would delete the relation on the
board. No reserved `onepipeline.` key holds it.

**The tickets are the store's to move.** Every write of a deliverer re-evaluates each
task it delivers by the store's own table, so this crate writes no ticket: `queued`,
`in progress` and `in review` (entry 167) claim a ticket — the last written to a ticket whose
own source has no review column as `in-progress` — `done` finishes it, and `todo` releases it — as do
`failed`, `provider-failed`, `parked` and `skipped`, which the store reads as `unknown`,
and `cancelled`. A failed node's ticket therefore returns to `todo` with no word here
changed, unless a deliverer outside this plan still claims or has finished it. A copy
whose delivered tickets the store could not keep in step exits `4` with `failed` entries
in its report's `delivered`: that is a projection that did not land, surfaced naming
each failed ticket and its failure and retried whole on the existing schedule, and it
never changes a settlement, a scheduling decision or the run's exit. Each attempt's
line in the projection record carries the report's `delivered` entries verbatim —
entry 73 states the key.

What diverges is the projected vocabulary — 10 words where the contract names 5 —
the 4 reserved keys beside the settlement, and the 1 task field the write-back owns.
Everything else the sentence promises is unchanged.

Driven end to end by `store::every_settlement_reaches_the_board_under_its_own_word`,
`store::a_published_node_is_closed_carrying_the_change_that_closed_it_landed_or_not`,
`store::a_projection_that_fails_raises_a_planner_surface_and_settles_the_run_unchanged`,
and the journeys of `tests/e2e/delivers.rs`, which drive the real binary over the real
store with a second `local-md` source holding the tickets.

## 51. Fast adoption could launch against a git pin and then merge it — OPEN

**Proposal (for the planner who owns the contract): add one node status to the
settlement vocabulary, `complete-but-draft`, and one publication outcome beside
it, `change-draft`; state that a fast-adoption node whose awaited release has not
happened publishes its change request as a draft carrying the reason, that such a
node holds the run rather than settling it, and that the release arriving starts a
new worker on that node's existing branch.**

Entry 40 built one half of fast adoption. A node launches on its dependencies'
**branch** readiness, is handed their git references, and is told the moment the
release arrives — and if it is still running when that happens, the correction
lands in its turn and everything is well. The half that never worked is the other
one: nothing held the node back when the release did **not** arrive in time, so it
finished, settled `done`, went green, and merged. The temporary git pin it was
launched against was then permanent in a base branch, where the next reader has no
way to tell it was ever temporary.

That is the worst shape a failure can have, because it is a success. Six
repositories on this account carry release declarations and this is the ending
each of their consumers would have reached.

**A fast-adoption node whose awaited release has not happened settles
`complete-but-draft`.** Its work is complete — every step ran, the branch is
verified, the change request is open — and the one thing left is outside this run.
The change request is opened as a **draft** through the surface `onevcs` now
offers, carrying a machine-readable reason naming the repository whose release is
awaited, which of that repository's targets, and the reference the change is
pinned to meanwhile; nothing merges it, arms the host's own merge on it, or
advances a base from it while the draft stands. The settlement carries the same
reason on the one line `results` reads it back on.

**The question is asked at the publication and not at the launch**, because a
dispatch is long and a release can arrive in the middle of one. A node whose
dependency had already released settles `done` with no draft, and is not a special
case: it asks the same question and is answered *released*. A dependency this run
could put no question about at all — no reference the sibling resolves work by, or
no target that answers — is not drafted against, which is the judgement
`Dependency::askable` already makes for entry 40's hold: a question that could
never be put is not evidence that a release has not happened, and a draft nothing
can ever lift is a change request nobody can finish.

**The status is neither settled nor running, and that is the point.** A run whose
nodes are all `complete-but-draft` is **not finished**: `is_terminal` is false, the
reconcile loop goes on watching, and the views say the run is waiting on a named
release rather than stalled or settled. Its dependents do not start, because they
would be built on work that cannot land.

**What lifts the draft is a new worker on the node's own branch.** The settlement
pins the node to the branch it published, exactly as a preserving publication
failure does, and records no step as completed. When the release answers, the
arrival note entry 40 already composes is recorded against the node — which both
owes it to the next dispatch and returns the node to the frontier — so the worker
that starts is one continuing that branch rather than one cutting a second beside
a change request nothing would then lift. It moves the pin, and its publication,
carrying no reason any more, is what `onevcs` lifts the draft on. There is
deliberately no verb for lifting: the caller that republishes with the pin moved is
the one saying the reason no longer holds.

**The draft belongs to fast adoption alone.** A `published` node is not scheduled
until its release is out, so it launches against a version and has no temporary pin
for a draft to hold back; drafting one would hold a change nothing is wrong with.

**No event kind is added.** The two records this needs already exist: the node's
own `node-settled`, under the new status and outcome, and entry 40's
`release-adopted`, which for a draft-complete node is the note *and* the end of the
hold. `onevcs`'s own `change-drafted` and `draft-lifted` reach the store through
the session follow that already relays every other kind of that library's, unchanged
and unrewritten.

**The block below is the source.** `tests/contract.rs` parses it out of this file:
the status word must be one `NodeStatus` carries and the contract's own list does
not, and the outcome word must be the constant this crate publishes.

```json
{
  "node_statuses": ["complete-but-draft"],
  "outcomes": ["change-draft"]
}
```

**One thing this build carries that no release does.** The `onevcs` surface all of
this settles through — `PublishRequest.draft`, `DraftReason`,
`PublishOutcome::ChangeDraft`, and `RemoteHost::{ready_for_review, is_draft}` — has
landed in that repository and has not been released, so `Cargo.toml` carries a
`[patch.crates-io]` pointing both members of that sibling at the commit that added
it and `deny.toml` names the same revision. That is this change adopting its own
dependency early, and it is held back by exactly the mechanism it adds: this tree
cannot be published while the patch stands, and the node holding it settles
`complete-but-draft`. Both go in the same change that moves the two requirements to
the release.

**What the pin also brought, and one question for `onevcs` in it.** The commit
carrying the draft surface sits on top of `onevcs` 0.16.3, which changed two things
about sessions: a close now commits whatever the worktree still holds under the
incomplete-step provenance before removing it, and `session holders` **forgets** a
record whose owner process has gone with nothing working inside its run root rather
than listing it. Four journeys here were written against the behaviour before it and
now state the behaviour after it, each saying so where it says it.

One of the four is a **loss** rather than a restatement, and it is the sibling's to
rule on. The contract's launch interlock is `onevcs session holders`, so asking who
holds a repository is the first thing every launch does — and that read is now what
prunes the record `onevcs`'s own `open_session` would have taken up. A `retry` over
work a stopped run stranded therefore continues the branch from its own tip instead
of resuming the session that already holds a clone and a worktree for it. The work
still reaches the base, which is what an operator is owed; what is spent is a fresh
clone and a fresh gate. **Proposal for `onevcs`: prune spent records somewhere other
than the read every consumer is required to make**, or answer the enumeration
without removing what it enumerates.
`session_reuse::a_retry_takes_up_the_session_a_stopped_run_left_its_work_in` is where
that is held, and it names this paragraph.

Driven end to end by `adoption::a_fast_node_whose_release_is_not_out_settles_complete_but_draft_and_nothing_merges_it`,
which drives a node to completion against an unreleased dependency and holds the
settlement, the host's own `--draft`, the absence of any merge, and both views;
by `adoption::a_release_that_arrives_puts_a_worker_back_on_the_same_branch_and_lifts_the_draft`,
which drives the arrival and holds the branch, the second dispatch, and the lift;
by `adoption::a_fast_node_awaiting_a_human_step_is_held_as_a_draft` and
`adoption::a_fast_node_whose_probe_could_not_answer_is_held_as_a_draft`, which are
the other two answers a publication can get — neither of them *released*, and
neither of them safe to land a pin on; by
`adoption::a_fast_node_whose_release_was_already_out_settles_done_with_no_draft`
and `adoption::a_published_node_is_never_held_as_a_draft_and_settles_done_on_its_release`,
which are the two endings that must not be drafts; and, at the seam itself, by
`onevcs_seam::every_operation_this_crate_performs_is_served_by_the_provider_seam`,
which publishes a draft through the sibling's own supplied providers and holds
that nothing merged it and that a publication carrying no reason lifts it.

The revision the `[patch.crates-io]` block above names is written in two files,
and `patch_pin::the_audit_permits_exactly_the_revisions_the_manifest_patches` is
what holds them equal — including at zero, so the audit's exemption is deleted in
the same change the patch is.

**Ruled in part: the vocabulary is now the contract's, and the semantics stay
open.** The approved run-end hooks addition to `docs/contract.md` says that success
covers every outcome that settles done, `no-changes` and `change-draft` among them,
and that a run holding a `complete-but-draft` node has not ended. The manager
ruled that this approval takes both words up as contract vocabulary. The contract
now uses them as the settlement words the engine writes. What stays open is the
rest of this proposal: publishing a draft change request, the node holding the run,
and the release arriving to start a new worker on the node's existing branch.
`graph::tests::the_draft_settlement_vocabulary_is_what_the_divergence_record_names`
holds both halves. The contract names both words, and both still round-trip
through the status and the outcome this build writes.

## 52. A correction reaches one party of a node's dispatch, and never both — SUPERSEDED BY 60

**Superseded by entry 60, which is where the shape now lives.** This entry is the
proposal that added the `note` op *beside* `context`, and its own
"`context` and `amend` are unchanged" paragraph is what 60 undoes: the two ops
were kept apart, and they turned out to be one op with three parameters. The
history and the measurements below stand as the reason the op exists at all; the
field set, the dispositions, and the fixtures a test drives moved to 60, so that
there is exactly one declaration of the shape rather than two that drift.

**The original proposal (for the planner who owns the contract): add a `note` op
to the reply envelope — and **not** to the `monitor` allowlist — carrying `id`, a
required `addressee`, `text`, and an optional `criterion`; publish the same
delivery on this crate's own surface as `onepipeline::note`; and answer a note
that reached nobody with a refusal rather than with silence.**

The two levers a manager has are each half of one job. `context` is delivered by
interrupting the live agent turn, so it reaches the *worker* and never the judge,
and it says of itself that it adds no acceptance criteria. `amend` becomes part of
the node's effective task, so it binds the *judge* — and composes the task of the
dispatch that follows it, which is exactly the turn a live correction is not.
Neither reaches both parties, and a manager who needs one to has to kill a running
dispatch to get it. Measured: a ruling delivered by `context` at 15:50:23Z was
contradicted by that node's own judge at 15:57:19Z, reviewing against a task that
never mentioned it; the worker then held two instructions of equal authority, and
resolving it took a retry that killed a live, gate-green dispatch in order to
change its bar.

**Almost none of what a note does is this crate's.** The two-party conversation is
`onejudge`'s, the member running it `oneagentgraph`'s, and the approved
delivery-seam contract puts the note's shapes and its routing there: `onejudge`
0.7.0 publishes `onejudge::note` and `oneagentgraph` 0.3.15 publishes
`oneagentgraph::control::note`, which hands one note to a named member of a graph
run and answers what the conversation did with it. Both are **compile floors** of
this build. So the shapes below are that seam's, re-exported and not restated — a
second declaration is a shape that drifts, and a note that satisfied the copy
would still be refused by the conversation it was written for.

What this crate owns is the three things that seam cannot know: **which node** a
note is for, **which member** that node's dispatch is running, and **what the run
records** about what came back.

* It is delivered to whoever is live. The worker's live turn is reopened carrying
  it *before the judge is consulted*, so the judge receives it together with the
  worker's response rather than ahead of one; the judge's live turn has its
  decision re-taken with the note in hand, and the note rides that response to the
  worker; between turns, the next turn to open takes it.
* The party that receives it is told **which role it is for**. `addressee` is
  required and never inferred, because a note whose addressee is guessed is one the
  judge may read as work for itself — so a note addressed to the worker's task is
  presented to the judge as an update to the *worker's* task.
* A `criterion` it carries enters the acceptance criteria that conversation's judge
  decides against, at both of `onejudge`'s judging sites, rather than appearing
  only as narration.
* **Undelivered is an error.** A note arriving once the node's dispatch has
  completed is refused, in the conversation's own words — which name how it ended
  and what the caller can do instead — and the run records that non-delivery as an
  `edit-rejected` and a planner surface, exactly as any other refused edit. The
  silence it replaces has its own measured price: a note reached a node after the
  worker had reported completion, was accepted with nothing said, the worker did
  another forty minutes of correct work, and the node was failed for a completion
  report that preceded its own subsequent commits.

A note is asked of the member the node's **last** dispatch reported, live or not.
That is what makes the refusal the conversation's own rather than this crate's
guess that there was nothing to ask: a settled member answers with the outcome the
run recorded for it. A node no dispatch has ever reported a member for is the one
case this crate composes itself, and it says which case it is.

**`context` and `amend` are unchanged**, in name and in meaning. A note does not
move the node's stored bar: the criterion it binds is in force for the conversation
it was delivered into, which is the conversation whose verdict the manager is
correcting, and `amend` is still the op for a ruling that has to survive a
re-dispatch. That the two are different ops is the whole of the distinction being
instructed rather than merely available.

It is **not** on the monitor allowlist, for `amend`'s reason: a note may bind a
criterion the node's judge decides against, which is a decomposition decision the
observer's own persona reserves to the planner. The observer keeps `context`, which
reaches the worker and binds nothing.

**On this crate's own surface, not only in the envelope's vocabulary.**
`onepipeline::note::deliver(&RunPaths, node, &Note)` is the same delivery a
consumer composing this engine makes without writing JSON — and it *is* the op: it
submits through the same channel, is judged by the same reconciler, and is recorded
once, so the two spellings cannot come to mean different things. It answers
`Delivered::To(Reached)` — which party took it — or `Delivered::Queued` for an
envelope the run's reconciler had not answered inside the reply timeout, which is
durable and is not an instruction to send it again.

`note` arrives with a **minor** version bump, cut by `release-plz` from the `feat`
commit that introduces it, exactly as entries 39, 40 and 41 did.

**What this crate does today is entry 60's block**, which is the source
`tests/contract.rs` parses and holds against the types. This entry carries no
block of its own any more, because a shape written down twice is a shape that
drifts — the same defect, one level up, that 60 removes from the ops themselves.
`tests/note/` still drives the whole seam against the real `oneagentgraph` and a
real two-party conversation.

## 53. The one sentence that tells a consumer what to do is composed by the consumer, which does not know it — OPEN

**Proposal (for the planner who owns the contract): render the adoption
instruction a node is given from the **producer's own** declared template —
`onevcs` 0.18.0's `DeclaredTarget::adoption_instructions`, resolved through that
library's three layers — at both places a consumer meets one, and keep this
engine's own sentence as the default a producer that declares none falls back
to.**

`arrival_note` composed one hardcoded sentence: *"Move from the git pin to that
released version."* It is the only line in the whole release mechanism that tells
a worker to **do** something, and it is the one line this crate is least placed to
write: what a consumer does with a release is producer knowledge. One repository on
this account states its pinning rule in its own manifest, twelve lines above the
pins it governs, and workers who could not have known it got it wrong twice.

**Both sites, because there are two adoption modes and each meets exactly one.**

* The **initial context** — the `## Cross-repository references` block — is
  rendered for a `fast` node *and* for a `published` one. It was fast-only before,
  on the reasoning that the block's own words claim fast adoption; the words are
  now decided by what the rows say rather than by the mode the plan declared, so a
  block whose every row carries a version says so. For a `published` node this is
  the **only** place the version ever appears, because nothing sends it an arrival
  note: it never held a git pin to move off.
* The **arrival note** stays fast-only, for that same reason.

**Every variable is available at both sites**, because a producer writes one
template and cannot know which of the two a given consumer meets it in. At a fast
node's first render `version` is genuinely empty — that is the definition of fast
adoption rather than a gap — so `{% if version %}` is how a template asks whether
the release has happened, and the block renders sensibly either way.

The rendered instruction **adds no acceptance criterion**. It is enclosed, at both
sites, by the frame that states it reports observed state and adds none — the same
sentence a carried planner note is rendered under — and closed by a line saying the
frame has ended, so no rendering escapes into a bar a worker has to clear. The note
carries that frame itself rather than borrowing it from the section it lands in,
because a note delivered into a live turn has no section around it.

A producer that declares no template gets `DEFAULT_ADOPTION_INSTRUCTION`, which is
the sentence its consumers were given before there were templates — stated in one
place in the code and rendered through the same path as every other instruction, so
a repository that has not adopted this is unaffected. So is a template this host
cannot finish rendering: `onevcs` parses a declaration where it reads it, so what
is left here is a render that failed or came out empty, and a dispatch is not
failed over the sentence under its reference table. **`{% extends "producer" %}`
is among those** — the two-layer composition `onevcs` documents on the declaration
is a template name this build does not register, and supporting it is a second
proposal rather than part of this one.

`release-adopted` gains four optional payload keys — `dep`, `branch`, `commit`,
and `instructions` — each **omitted when empty**, because a note is replayed out of
that record and what has to round-trip is what the template renders against rather
than the rendering. A build that predates them reads a record carrying them exactly
as it read one that did not, and a run with nothing to say about a branch writes the
record it always wrote. The table gains a `version` column for the same round-trip
reason: it is what the published node's block is *for*.

This arrives with a **minor** version bump, cut by `release-plz` from the `feat`
commit that introduces it, exactly as entries 39, 40, 41 and 52 did.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and drives it through the public
types: the template written here is one `onevcs` accepts, renders at both sites to
the text written here, resolves every variable named here, and lands inside the
frame — and the three sentences named here must be the constants this crate
publishes.

```json
{
  "adoption_instructions": "Raise the `onevcs` pin in `[workspace.dependencies]` to {{ version }} rather than the pin twelve lines below it.",
  "variables": ["dependency", "repository", "branch", "commit", "target", "version"],
  "row": {
    "dependency": "engine",
    "repository": "github.com/nickderobertis/onevcs",
    "branch": "onevcs/s-1",
    "commit": "9f3c1ab",
    "release_target": "crate",
    "version": "0.18.0"
  },
  "rendered": "Raise the `onevcs` pin in `[workspace.dependencies]` to 0.18.0 rather than the pin twelve lines below it.",
  "default_instruction": "Move from the git pin to that released version.",
  "observed_state": "This reports observed state and adds no acceptance criteria.",
  "heading": "## Cross-repository references",
  "api": {
    "module": "onepipeline::plan",
    "calls": ["adoption_instructions", "arrival_note"]
  }
}
```

## 54. A live edit moves a node's `deps` and leaves its `consumes` behind, which is a deadlock rather than a missing feature — OPEN

**Proposal (for the planner who owns the contract): every live edit that changes a
node's `deps` carries that node's `consumes` with it — `retry` **rekeys** a
dependent's entry from the superseded id onto the replacement's, `drop` with
`dependents: detach` **removes** the entry keyed on the dropped dependency, and
`reparent` **removes** every entry whose dep the new list no longer carries — so
the edit leaves a graph that is valid for the same reason it was valid before.**

The sentence it would amend is in the channel contract's `retry` paragraph:

> The superseded node leaves the graph in the **same edit**, which emits
> `node-dropped` — a cancelled node left in a continuous graph holds the run in
> `waiting` for ever — and what became of it stays in the run's record as its own
> `node-settled` and the `edit-committed` that replaced it.

It states the rewiring without saying what becomes of a target keyed on the id
being rewired away from. `consumes` is keyed by **dependency node id** — a plan
node's field, and the only key a dependency can be named by, since two nodes in
one repository can want different targets — and `validate_node` refuses a node
whose `consumes` names anything that is not one of its own `deps`.

**Nothing was reachable through this, in either direction.** A `retry` refuses a
replacement carrying the superseded node's own id, so the id necessarily changes
and the dependent's key necessarily goes stale; the candidate graph then fails
validation and the whole edit is refused. Correcting the dependent first does not
work either — at that moment its `deps` still names the old id, so the corrected
`consumes` is refused for naming something that is not a dep, and `requeue`
refuses amending `deps` by name and directs the caller to `reparent`, which moves
`deps` without moving `consumes`. Replacing the dependent instead meets `drop`'s
publication-anchor guard. Measured: this host's first plan to use
`adoption`/`consumes` lost a node to a provider `spawn-error` and could not be
retried past it, so a run was one provider hiccup away from a full relaunch.

**No target is invented, defaulted, or altered.** The only values in a graph after
an edit are ones a plan or an accepted edit stated: a rekey carries the value
across unchanged, and the other two cases only remove. A replacement that states
no `deps` of its own already inherits the superseded node's `deps`, and it
inherits that node's `consumes` on the same condition and in the same way; one
that states its own is answered with what it stated. `requeue` still refuses to
amend `id` and `deps`, and `validate_node` still refuses a `consumes` key that is
not a dep — this removes the *cause* of that refusal on three paths rather than
relaxing the rule, because the rule is what stops a plan silently not applying a
target its author wrote.

**The operation stream carries what replay needs, because it is what replay
rebuilds `deps` from.** `edge-added` gains one optional field, `target`, omitted
where the edge has none — which is every edge in every record written before it
existed, so a build that predates it reads those records exactly as it did. No
other operation gains a field: the removals are ones a record already says enough
to reconstruct. `node-dropped` takes every entry keyed on the node that left, and
`reparent` keeps only the entries whose dep the new list carries.

**Neither removal hangs off `edge-removed`, and that is the load-bearing part.** A
`reparent` records an `edge-removed` for every dep the node had and an
`edge-added` for every dep it now has, so a dep that survives is recorded as
removed and immediately re-added. An older build accepted such a reparent whenever
the target it consumed a surviving dep at kept naming a dep, and wrote no target
on the edge that brought it back — so a removal on `edge-removed` would drop a
target that record has no way to restore. Attached instead to the operations that
actually take a dependency away, replaying a run's own journal from empty lands on
the same `consumes` the reconciler compiled whether the record predates this work
or not, and no checked-in record changes shape.

This arrives with a **patch** version bump: it is a `fix` for a refusal nothing
could work around, and the only interface it adds is an optional field on a record
this crate both writes and reads.

## 55. A ready node that is not running is a gap in the timeline nothing accounts for — OPEN

**Proposal (for the planner who owns the contract): add two kinds to this
library's closed set, `node-held` and `node-unheld`, and one sentence saying that
a node the loop is not running and has not settled is journalled with every
reason holding it, on transition.**

The contract says `node-ready` is emitted when a node's dependencies settle and
`node-dispatched` when its dispatch starts, and says nothing about the span
between them. That span is where an operator's question lives. A node held
because the run reached its concurrency, a node held because its dependency has
not settled, a node held by a decision point and a node held by a release all
look **identical** on a timeline: empty space. So the one question an operator
opens a timeline to answer — *was my run queued behind my own other work, or is
it stuck?* — is the one question the record cannot answer.

**The subject is wider than concurrency, deliberately.** A node whose
dependencies have not settled is as much a queued span as one the concurrency is
holding, and both belong on a timeline — so the record is about any node this
loop is neither running nor settled on, whatever status the graph derives for it.
It is **not** about every such node: it is written for a node one of four stated
reasons is holding, so a node that is dispatchable and merely awaiting the pass
that will start it, and a human action awaiting the person who has to take it,
carry none. Neither is held by this loop.

**The reasons compose, and that is the point.** A node can be behind three
running nodes *and* waiting on a dependency, and a reader has to tell that from
either alone — so one record carries one entry per reason holding the node at
once, and a hold that loses one reason while another still holds is a new record
carrying only what remains. Nothing has to be joined to read it.

**Two of the four are already reported, and this does not restate them.**
`decision-pending` stays the authoritative account of what a decision is — its
kind, and the subtree it holds — and `release-wait` stays the authoritative
account of what a release wait is — each awaited release's identity, target,
style and age. The `decision` entry names only the reference and the `release`
entry only the dependency ids: this record is authoritative for the *hold*, and
each of those for the thing doing the holding.

**On transition only.** The loop diffs the hold set against the last pass exactly
as it diffs the decisions and the ready announcements, and says nothing on a pass
where a node is held by what it was held by before. A record per pass would have
been about forty a second per held node before this plan's pacing work and one
per settlement after it, and either would bury the journal it exists to explain.

**What a reader gets is the shrinking set.** A node behind three running
dependencies is held first by all three, then by the two that are left, then by
the last, and then it dispatches — three successive spans and a `node-unheld`,
which falls out of the emission rule and needs no arithmetic per node.

It arrives with a **minor** version bump, cut by `release-plz` from the `feat`
commit that introduces it, exactly as entries 39, 40, 47 and 53's additions did.
A consumer in another repository reads these field names, so the block below is
the source: `tests/contract.rs` parses it out of this file, and every event kind
named here must be one `PipelineKind` carries and the contract's own list does
not.

```json
{
  "event_kinds": ["node-held", "node-unheld"],
  "reason_kinds": ["dependencies", "concurrency", "decision", "release"],
  "fields": {
    "dependencies": ["blocking"],
    "concurrency": ["ahead", "limit"],
    "decision": ["reference"],
    "release": ["awaiting"]
  },
  "held_payload": "reasons",
  "unheld_payload": "released"
}
```

Driven end to end by `tests/e2e/holds.rs`, against real run stores: a node behind
several dependencies finishing one at a time and naming the shrinking set, a node
the concurrency holds for many passes reported once per transition rather than
once per pass, a node held two ways at once losing one reason and keeping the
other, a decision hold naming its reference without copying the record that owns
it, and the two nodes nothing is holding — a dispatchable one and a human action —
carrying no record at all. The release hold is driven by
`adoption::a_published_node_is_held_until_the_release_answers_and_by_nothing_else`,
beside the real probe and the real release-targets document that produce one.

## 56. A listing reads every byte of every run, and there is no cheap read to name — OPEN

**Proposal (for the planner who owns the contract): name the per-run summary
document and the bounded read over it in the Views paragraph, and add the
summary's own schema to the shipped surface — `views::RunSummary`,
`views::Listing`, `views::SUMMARY_SCHEMA_VERSION`, `RunPaths::summary()`, and the
telemetry document types the summary carries.**

The contract's Views paragraph names eight **CLI** views and nothing a consumer
reads structurally. Every library entry point behind them returns a `String`
shaped for a terminal, and the only constructor for a run — the private
`RunView::open` — folds the run's *entire* merged event store into memory. A
listing builds one per run root. So asking a host what is running reads every
byte every run ever recorded, asking it for one row costs more than asking it for
fifty, and one idle subscriber to a run's event stream pins a core. On the host
this was measured on, `runs` and `status` fold gigabytes; the operator's own
words for it are that reading a run by hand from its journal is faster than
opening the tool.

What is missing is not the *ability* to read but a **cheap** read, and the
contract's vocabulary has nowhere to put one. So this crate now ships:

- **`summary.json` beside each run's `plan.json` and `result.json`**, maintained
  by the run's own **journal writer** — each appended record folded into the
  document as it is appended, at O(1) per record — so it is current for a run
  that is still recording rather than as of some later pass. `RunPaths::summary()`
  is where it is, which is a **seventh** method on a type the contract says
  promises six.
- **`views::RunSummary`**, at the schema version and with the fields the block
  below states — which is where they are written down, once, rather than in prose
  here as well: the run's own record of itself (the ordering key a listing sorts
  by, the last recorded kind, the record count, each node's status word to the
  number of nodes carrying it, the two settled-run facts and the four a run's
  phase is derived from), the launch record's own account of the run so a row's
  attribution needs no second read, the run's aggregate clock, the two node lists
  a listing's own rows are rendered from — which nodes are parked, and which a
  judge turned down — the landing inputs above, and the stamp a stale document is
  detected by. **Liveness is deliberately not on it**: how a run is being driven
  is read from the host at the moment of the question, and a stored answer is
  stale the instant it is written. What the document carries is what
  `views::liveness` takes as *input*, and the same holds of every landing: the
  document carries the inputs and the view asks.

  **The observer is not on it at all**, not even as inputs, because a driver
  *rewrites* those under a live run with no record following: one that finds its
  observer gone starts another and records the new graph run, and one that stops
  starting another records why — both in the launch record. A document holding
  either would name a graph run that had ended and stay silent about a run nobody
  will watch again, so the listing asks the launch record, and only for a run its
  driver tier leaves room to say so.

  *Implementation behaviour, not a contract divergence:* that restart is held
  still by `stop`. A stop of a run launched with an observer graph holds the
  run's observer restarts — the run directory's `observer-restart.lock`, which
  the driver makes as it starts watching — for its whole teardown, from before it
  cancels the recorded observer until it has answered, waiting out a restart
  already under way so the observer it cancels is the one now watching. While
  the hold is held the driver restarts nothing and says so on its log, so no
  observer starts behind the teardown's cancel or its listing. A stop that
  cannot take the hold signals nothing and refuses, naming the lock, and a
  driver that cannot take it restarts nothing until it can. A stop that refused
  lets the hold go, and the run it left running is watched again at the
  driver's next look.
- **`views::Listing`**, the bounded counterpart of `Survey`, which carries the
  run roots it could not read with each root's own reason — on the same terms
  `Survey::skipped` already states, because a cheap listing that reported only
  what it could read would reintroduce at the new surface the silent omission
  `Survey` exists to remove. **`runs`, `runs --mine` and `status` given no run
  are this read**: they open no run's merged event store for a run whose summary
  document is current, and what each node of a run is doing is `status <RUN>`'s
  to say — a detail read, which may fold.
- **`views::NodeLanding`**, one node's landing **inputs** — the landing its
  settlement observed, the branch it published, the repository to narrow to, and
  whether the change is held back as a draft. Deliberately not the answer: whether
  a change has reached its base is decided when a view renders, because a change
  merged after its node settled is not work nobody landed, and reading it the
  other way sent a supervisor to re-dispatch nodes whose work was already on their
  base. A node whose settlement recorded `landed` is the one that is never asked
  again — and so is one an operator settled at a stated landing, which the fold
  records as `landed` (entry 57). The document moved to version 4 for that: its
  shape is version 3's, but a version-3 document over a journal holding a stated
  landing carries the answer of a build that did not read one. It moved to
  version 5 when `driver-adopted` started clearing the run's recorded stop in the
  fold (onepipeline issue #328), on the same terms: `stop_recorded` keeps its
  name, but a version-4 document over a journal holding a stop and then an
  adoption says the run is stopped, and the unwatched reader would settle a run
  a live driver had just taken over on it. It moved to version 6 when the row
  grew `name` — the plan's name, read off the run's own `plan.json`, which the
  grouped listing of entry 81 labels each project by — because a version-5
  document carries no name at all rather than a run whose plan stated none, and
  serving it would label a project nobody named. It moved to version 7 when the
  row grew `oneharness_sessions` — the run's pointer file, as the launch record
  names it (entry 84) — because a version-6 document carries no answer to where
  the run's sessions are rather than a run nothing wrote a pointer line for.
  It moved to version 8 when the row grew the closure rule's three facts —
  `owed_until_closed`, `completion_requested` and `reopened_at` (entry 98) —
  because a version-7 document carries no answer to whether its run was driven
  under that rule rather than a run that was not. It moved to version 9 when the
  row grew `waiting` — the human actions a `PAUSED` run is held on, which `runs`
  names in the advice under that word (entry 103) — because a version-8 document
  carries no answer to which nodes wait rather than none. It moved to version 10
  when the row grew `preserved` — every node settled `preserved`, with the branch
  it kept, the commit that branch stands at and what putting it on its origin
  found to do (entry 110) — because a version-9 document carries no answer to
  where a kept branch is rather than a run that kept none.
- **`views::{RunTelemetry, Bucket, BucketName, Party, Usage}`**, re-exported
  because `RunSummary::timing` **is** the telemetry document whose shape the
  Views paragraph already fixes — eight buckets that sum exactly, per-party
  usage, an unmeasured bucket served absent. The summary references that type
  rather than restating its fields, so there is one declaration of what a run's
  clock is; a field a consumer cannot name is a field it cannot read, which is
  why the type is exported rather than merely reached through.

The document's version and its whole inventory, which
`the_summary_document_is_what_the_divergence_record_names` in `tests/contract.rs`
holds to `views::RunSummary` itself — a field added to the type and not named
here fails, and a name here the type does not carry fails too, so this proposal
cannot go on describing a document the build stopped writing:

```json
{
  "schema_version": 11,
  "fields": [
    "labels", "group",
    "schema_version",
    "run_id",
    "last_write_at",
    "last_event_kind",
    "event_count",
    "node_counts",
    "stop_recorded",
    "graph_complete",
    "decisions_pending",
    "surfaces_queued",
    "surfaces_read",
    "awaiting_human_action",
    "project",
    "name",
    "launcher",
    "session",
    "started_at",
    "pid",
    "host",
    "started",
    "let_go_by",
    "owed_until_closed",
    "completion_requested",
    "reopened_at",
    "timing",
    "parked",
    "waiting",
    "judge_rejected",
    "landings",
    "preserved",
    "oneharness_sessions",
    "journal_len",
    "journal_mtime_ms"
  ],
  "landing_fields": [
    "landing",
    "branch",
    "repo",
    "drafted"
  ],
  "preserved_fields": [
    "outcome",
    "branch",
    "head",
    "remote"
  ]
}
```

**`RunView` and `Survey` are untouched**, and so is every view that legitimately
folds — `results`, `monitor`, `transcript`, and `status` given one run. What
moved is the listing path: `runs` and `status` given no run render the same facts
about a run they rendered before, out of the document rather than out of a fold.
The one thing `status` no longer prints without a run named is its **per-node**
block, which is a detail read and is what `status <RUN>` is.

A run with no summary document, or one stale against its journal's recorded
length or modification time, is folded through that same path and cached, so a
run recorded by a build that predates the document lists identically and only
more slowly. That fallback is what makes this landing non-breaking, and one
derivation runs over both paths, so the row a listing serves and the row a full
fold produces are one row. **A document at schema 1 is refused and refolded
once** for the same reason: it carries none of the three fields a row is now
rendered from, and reading it as one of this build's would report every one of
them as an absence nobody recorded.

**The consumer this was written for pins this crate at an exact version**, so
what lands here reaches it through a release rather than through a branch.

`docs/contract.md` names none of this yet, and the code does not amend it. The
sentence this would change is the Views paragraph's first, which today reads
`Views (CLI): runs, status, host, monitor …`; the proposal is a second sentence
beside it naming the structured read and the document behind it.


## 57. A park carries nothing, and nothing can settle a node from evidence — OPEN

**Proposal (for the planner who owns the contract): give `cancel` an optional
`reason` and record the park's author beside it; refuse a monitor `requeue` of a
park the planner made, quoting that park's own words; and add a `settle` op,
planner-only, that writes what an operator can see a node reached without
replacing the node.**

Two facts the live-edit vocabulary cannot state, and one it turns out already
can.

**A park carries nothing.** The recorded operation for a parked node held only
the node id, so nothing downstream could tell a decision somebody made from a
node idle for no visible reason. On the run this came from, a manager parked a
node to keep a third very large build off a disk with little room left; the
monitor — whose judgement was otherwise good — read an idle node, requeued it,
then cancelled it, and four dispatches were destroyed in five minutes, one of
them with uncommitted work lost. The monitor is meant to apply unambiguous fixes
without waiting for a planner, and taking that away would cost more than it
saves. What it lacked was the one fact that would have stopped it: that a human
had decided, and why.

So `cancel` gains an optional `reason`, `node-parked` gains `by` and `reason`,
and a monitor `requeue` of a park it did not make is **refused** with the park's
author and its reason read back to it — or with the statement that the park
carried none, which is a different fact from a reason nobody quoted. A monitor
requeuing its own park is accepted, and so is a planner requeuing any park. A
park this build has no record of — one written before the record carried an
author, or a `parked: true` a plan file states — reads as the planner's, which is
what every one of them was.

**Nothing could settle a node from evidence.** When work merged but the run
recorded it failed, or a wait can never clear, the operator can see the truth and
had no way to write it down. The only route was replacing the node with a
stand-in that dispatches nothing and carries the evidence in prose — which loses
the node's identity, renames it in every downstream reference, and forces a
rewiring cascade through its dependents. Four such replacements were needed on
one run. `settle` is the op for a record that has gone wrong rather than for work
that has: it keeps the node's id and its lineage, leaves its dependents' edges
untouched, and journals the operator's evidence as the reason the node is in the
state it is.

It is the planner's alone and is **not** on the monitor's allowlist. An
observer's whole authority is what the stream shows it; this op is deliberately
the opposite — a person read a merge, or a wait that can never end, somewhere the
run cannot see. Four refusals, each a different thing to do next: blank evidence;
a node the graph does not hold, naming the ids it does; a node whose record
**already says what the settle states**, naming it, because a settle that changes
nothing is either a mistake or a duplicate and neither should read as a
correction; and a node whose dispatch is still in flight, refused for the reason
`requeue` refuses one — that dispatch will settle the node itself, on top of
this.

**A node that settled *something else* is deliberately not refused, and one
reading of the brief says it should be.** The brief asks for a refusal of "a node
that has already settled, naming what it settled as", and its own headline case
is a change that "merged but the run recorded it failed" — a node that has
settled. Read strictly, the op could not serve the case it exists for. So the
guard is on the *outcome* rather than on settlement itself: a settle that would
change the record is accepted, and one that would not is refused naming what the
record already says. The refusal says so outright, because
one that named only what the record holds would leave the operator exactly where
the defect leaves them — able to see the truth with no way to write it down.
`attest` reads it the same way and for the same reason (entry 36, which accepts a
node that settled `failed`). Nothing is erased either — the earlier `node-settled`
stays in the journal and the settle writes a second one carrying the evidence —
so a reader sees a record that was corrected rather than one that was rewritten.
**This is the one part of this entry that was a reading rather than a mechanism,
and the manager who owns this workstream ruled on it**: take the narrowed guard,
say in the refusal that a different outcome is accepted, and drive the
failed-to-done recovery end to end. It is recorded here because the *contract*
owner has still not seen it, not because it is unresolved.

An accepted `settle` emits this crate's own `node-settled` for the node, so every
reader of a run — the views, the status write-back, the telemetry, a consumer
folding the store — sees one settlement shape rather than one it has to know to
go looking for in an operation list. What tells the two apart is the outcome
word, `settled-from-evidence`, and the evidence is the settlement's `detail`.

**`settle` also takes an optional `landing`, and the reason is that a settlement
this op writes was missing a field the run's own path always writes.** A
run-produced settlement records a status, an outcome, a branch **and** a landing;
this one recorded a node, an outcome and the evidence, and no landing at all.
Release adoption correlates a release to work through the landing, so a node
settled from evidence was, to that machinery, work that never landed: three
dependencies of one node answered `not-landed` after all three of their change
requests had merged, and a node held on a release has no timeout, no retry
budget and no degrade. The operator correcting the record from evidence is
usually holding the very thing that closes the gap — they read the merge — and
had nowhere to put it.

So the field names **where the work landed**, in either of the two spellings
`onevcs` resolves work by: the commit the change reached its base at, or the
change request a person reads it in. It is **optional**, and an envelope that
does not name it is accepted and records exactly what such a settlement records
today — the same node status, the same outcome, the same evidence, and no
landing attributed to the node — so every caller written before it is unaffected.
Present and unusable is **refused** rather than recorded, as blank evidence is:
the value is handed straight back to `onevcs` as the reference a release is
measured against and rendered into the views beside it, so a landing carrying
whitespace or a control character asks an unanswerable question and forges a line
where it is printed. What it means is the node's landing, joined on by release
correlation exactly as a run-produced settlement's landing is — and correlation
**re-reads it** rather than trusting the snapshot it froze when the node settled,
because a change request open at the moment its node settled is merged
afterwards.

**A stated landing has one interpretation, and every reader of a run takes it.**
The reference is recorded as its own operation — `settle_landing_operation` in the
block below, which is where this document and the type are reconciled — on the
`edit-committed` the settle compiles to, and the run's fold reads it **once**, as
`StatedLanding` in `src/edits.rs`: the node's work landed there, on an evidence
tier named for what was stated — `stated-commit` for a commit's object name,
`stated-change-request` for a change request's URL. So the fold records the node's
landing as `landed` and keeps the statement beside it, and every surface presents
that rather than a fresh read of the branch the dispatch left behind, which is the
very record the settle corrected:

- `results` and `status` print `landed on its base — stated-commit: stated from
  evidence at <commit>` (or `stated-change-request` and the URL), and never count
  the node as work that has not landed;
- the listing's count reads the same `landed` word off the summary document;
- the status write-back writes `onepipeline.landing` `landed`, the tier as
  `onepipeline.landing_evidence`, and the stated reference as
  `onepipeline.landing_commit` or `onepipeline.change_url` — in place of the ones
  the run recorded for the dispatch the statement superseded;
- release correlation reads the same fold, and asks `onevcs` about the stated
  reference.

The newest statement about a node wins, and a later settlement **the run itself**
records supersedes it, because that is a newer observation of the same node's
work. The checkpoint and the summary document moved to version 4 for it: each is a
cache of that fold, and one written before the fold read a statement would go on
serving the node as unlanded.

**This replaces the rule this entry used to state**, that a settle never writes
the `landing` word because `landed` was only what the run saw happen — the manager
who owns this workstream ruled on it (onepipeline issue #296). Under that rule a
node settled from evidence at the merge that carried its work went on rendering
`NOT landed` in `results`, off a read of the superseded branch, while release
correlation read the statement: two of this crate's own surfaces answering one
question two ways. What keeps the new rule honest is the tier beside the word and
the split of the two questions: *whether the view reports it landed* rests on the
operator's statement and says so, and *whether a release carries it* is still
`onevcs`'s answer about the stated reference — so nothing attributes a release to
a change request that library says has not merged, however it was stated.

**A settle can also state the release that carries its landing, and one that
states none is told at once where nothing else ever would release it.** A landing
`onevcs` published captures a *release baseline* — what each automated release
target had published at that instant — and a later probe answer is compared
against it. A landing an operator states was never published by `onevcs`, so it
usually has none, and `onevcs` then answers *not answered* for good: the release
carrying the work may already be inside whatever the probe says now. A node held
on that release has no timeout, so it held with nothing saying why, while the
person who could close it had just settled the node.

So `settle` takes an optional `release` — `{"target": …, "version": …}`, the
`settle_release` in the block below, accepted only beside a `landing` — and the
reply records it with `onevcs::acknowledge_release`'s own semantics before any of
the envelope is queued or applied. That library's refusals are the envelope's: a
reference it cannot resolve to landed work, a target with an established baseline
its probe answers instead, a target the repository does not declare, a version
that is not a semantic version, or a different version already recorded (which
`onevcs release acknowledge --supersede` corrects). Recording the same version
again changes nothing. The attribution is then `onevcs`'s record, and a node
waiting on that release is released by it exactly as by a person's own
acknowledgement.

And a settle naming a landing with **no** release is answered in the same reply —
on standard error, beside a receipt that stays byte for byte what it was — once
the settle has applied. The targets asked about are the release watch's own
resolution rather than a second one: each dependent in the run is resolved the way
the watch resolves the dependency it waits on — its `consumes` entry, or the
repository's default, and nothing for a dependent in the same repository — and
where no dependent awaits a release, the node's repository is resolved with no
target named, which is its default. For each, `onevcs` is asked what the release
watch asks it. Where it answers that the landing has no release baseline, the line
says so, and carries the command a person pastes once they have verified the
version — the reference, single-quoted for the shell, and the target filled in
from what the engine knows:

    onevcs release acknowledge '<landing>' --target <target> --version <VERSION>

Where what the repository releases cannot be read at all, the line says the
question was not asked, and names `onevcs release targets` as what says why.

A stated commit is asked the way entry 40 orders it: at the commit, and — only
where `onevcs` refuses it as an unresolvable reference — again at the change
request the run retains for the node. So a squash-merge commit whose change request
the run knows is answered through it, and says nothing where that answer is a hold
the next answer can lift; where it has no baseline, the command names the change
request that answered.

Where `onevcs` cannot resolve the stated reference to landed work at all — a
squash-merge commit that no branch carries, with no change request retained or one
that does not resolve either — the line says that no release will ever be
attributed through it, and says to settle the node again at the change request that
carried the work. Its command names the change request the run retains where there
is one, and the `'<CHANGE-REQUEST-URL>'` placeholder only where there is none. That second settle is **accepted** although the
node already holds its outcome: the duplicate guard above refuses a settle that
changes nothing, and one stating a different landing, or a release, changes where
the record says the work landed. The release watch re-reads a waiting node's stated
landings on every relay tick for the same reason, rather than only until the first
statement arrives. Every other answer is a hold the next answer can lift, and says
nothing.

**Nothing infers a baseline.** Neither a commit's date nor what a probe answers now
proves what was public when the work landed, and a generic target need not expose
its publication history or tie a version to a commit — so the version is always a
person's. A target-specific recovery, for targets that do expose publication
history tied to versions, would be a change to `onevcs`'s probe contract and is
deliberately not attempted here.

**The field rides envelope version 3, and that is a ruling rather than an
oversight.** By the precedent below an added optional field moves the version, but
the number is not this crate's: `REPLY_ENVELOPE_VERSION` is read from
`onemessagebus-agent`'s registry, so moving it needs that repository to register a
fourth schema — a release and a relink of a fifth repository for one optional
field. The manager who owns this workstream ruled that it rides 3 (onepipeline issue
#296). It is omitted when absent, so every envelope written before it is exactly the
envelope it was; version 2 still reads unchanged; the v3 golden carries a settle
stating one; and the profile's v3 document already admits it, because its `Command`
leaves an op's own fields open. Describing it in that document is a follow-up
recorded for `onemessagebus-agent`.

**`assets_from` follows that same version ruling.** For issue #805 the manager
confirmed that optional `node.assets_from` on `add` and a `retry` replacement rides
envelope version 3, citing the #296 precedent above (manager reply
`c-ef6e619f5f1b5ab68480081476614d78`). Versions 2 and 3 remain unchanged. The field
is omitted when absent, so old envelopes round-trip unchanged; the v3 golden
covers a stated qualified task id. Describing the field in the
`onemessagebus-agent` v3 profile document is a recorded follow-up.

The manager also confirmed that `PLAN_SCHEMA_VERSION` stays at 3 for the persisted
node (`c-bc54e989161708d7313d27f279d480e0`): optional `adoption` and `consumes`
already followed that rule in section 40. An older snapshot without `assets_from`
reads and serializes byte-identically; a snapshot carrying it round-trips at the
same version. Store-backed plan metadata still cannot state it.

**A ready node's own fields already move without replacing it, and this is the
documenting rather than the building.** Moving one node off a kind of dependency
wait had been done by dropping and re-adding it and its dependent, purely because
it sat ready. That was never necessary: `cancel` accepts a node nothing has
recorded a status for, which is exactly a ready one, and `requeue`'s `amend`
merges any field but `id` and `deps` onto the node before it returns to the
frontier. So `cancel` then `requeue --amend {"adoption": "fast"}` moves a node
waiting on a dependency's *release* to waiting on its *work* with the node's id,
its lineage and its dependents' edges all surviving, and both halves journalled
as their own operations. No second op is proposed for it; a `tests/e2e/` journey
drives it, so the path stays true rather than being rediscovered.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and holds it against the types:
the op named here must be one this build accepts and the contract's own list does
not, must round-trip as written, and must be allowed for exactly the authors
named; the `cancel` fixture must be the contract's own op carrying the new
optional field; and the outcome words must be exactly the ones a `settle`
accepts.

```json
{
  "ops": [
    {
      "op": "settle",
      "id": "publish",
      "outcome": "done",
      "evidence": "the change merged at 3f9a1c2 while the node's dispatch was dying; the run recorded the death and never the merge",
      "landing": "https://github.com/owner/engine/pull/12"
    }
  ],
  "envelope_version": 3,
  "envelope_versions_read": [3, 2],
  "settle_landing_operation": "landing-from-evidence",
  "settle_landings": [
    "https://github.com/owner/engine/pull/12",
    "3f9a1c2e5b7d9081f2a3b4c5d6e7f8091a2b3c4d"
  ],
  "settle_release": {"target": "crate", "version": "0.2.31"},
  "monitor_may_issue": [],
  "cancel": {
    "op": "cancel",
    "id": "build",
    "reason": "a third very large build would fill the disk this host has 8G left on"
  },
  "settle_outcomes": ["done", "failed"],
  "settled_outcome_word": "settled-from-evidence"
}
```

**The envelope version moves to 3 for it, and the move is additive.** A field
added to a serialized contract moves that contract's version — entry 60 is where
this one last moved, *"bump the reply envelope to version 2, because this is a
breaking change to a serialized contract"* — and the question a bump has to
answer is what becomes of the envelopes already written. There, an op was removed
outright and a `deliver` value dropped, so version 1 stopped being readable. Here
nothing is taken away: version 3 adds one optional field, so **an envelope
written against 2 is a complete envelope at 3**, and this build reads it as one.
[`REPLY_ENVELOPE_VERSIONS_READ`](crate::channel::REPLY_ENVELOPE_VERSIONS_READ) is
the set — `[3, 2]` — and it is the same shape the plan schema's own additive bump
took, where *"this build reads 3, 2, and 1"*. A number outside the set is refused
where an edit envelope's version has always been checked, naming the version an
edit requires; version 1 is refused today and goes on being refused.

So every caller sending 2 — this repository's own journeys, the shipped monitor
persona, and the orchestration repository's reply wrapper, which passes an
operator's envelope through — sends a document this build still reads, and a
caller that names no landing behaves exactly as it did. The **landing is accepted
at either version** rather than keyed to 3 the way a plan's `body` is keyed to
its schema: the envelope is typed by a person through a wrapper that stamps no
version of its own, and a correction from evidence refused over the number its
author happened to type is a refusal about nothing the correction got wrong.
What the version says is which shape this build wrote the envelope at, and the
read set is what it promises to go on reading.

The versions are **checked in** rather than described:
`tests/golden/reply-envelope-v3.json` is the envelope this build writes, carrying
a settle at each value the landing takes — both spellings and the absence — with
the `settle_release` above beside one of them, and
`tests/golden/reply-envelope-v2.json` is an envelope at the version before it,
carrying none. `src/channel.rs` pins the shape against the first, round-trips it,
holds that a settle naming no landing writes no key, and holds that the second
still reads — at the version this build reads it at, with no landing on either
settle. `tests/contract.rs` holds both goldens, the constant and the read set
against the `envelope_version`, `envelope_versions_read`, `settle_landings` and
`settle_release` this entry names, so the document, the goldens and the types cannot
drift apart.

`reason` is optional on `cancel` and a `cancel` stating none still parks, so
every park written before this field existed is exactly the park it was; present
and blank is refused rather than recorded, as `amend`'s ruling and a `finding`'s
message already are. `landing` is optional on `settle` the same way, and
`settle_landings` above is both spellings of one it takes — the block's own
statement that a change request's URL and a commit are one field rather than two
ops. On `settle`, `id`, `outcome` and `evidence` are all
required, and the outcome vocabulary is the two settled statuses a node can be
**put** at. It is deliberately not every status a node can be *in*: `pending`,
`ready`, `blocked` and `skipped` are derived from the graph on every reconcile
pass rather than recorded, so a node settled at one of them would be re-derived
out of it before the next dispatch and the operator's statement would silently
not hold — and `parked` and `cancelled` have ops of their own. A wait that can
never clear is settled `failed` carrying the evidence that says so, which is a
record that sticks.

`docs/contract.md` names none of this, and the code does not amend it. Two
sentences of the Channel paragraph would change: the op list
`add | drop | reparent | retry | cancel | requeue | attest | complete | context`
gains `settle`, and the per-author allowlist sentence — which today says
`monitor` may issue `retry | requeue | cancel | context | add` only — gains the
one qualification that is not about an op but about a *record*: a `requeue` is
judged against the park it would undo, so the monitor may return its own park to
the frontier and not one the planner made.

## 58. Watching a run is the one supervisory duty with no verb behind it — OPEN

**Proposal (for the contract this repository implements): add `onepipeline watch
RUN [--filter NAME|SPEC] [--all] [--timeout SECONDS|none] [--tick-interval SECONDS]
[--cursor CURSOR] [--until CONDITION]... [--log PATH] [--flow ID]` to the views line, with the three exit
codes it needs beside the three the contract already assigns.** `--flow ID` takes
the place of `RUN` and watches a flow; entry 114 proposes it, its `run-joined`
condition and its two exits, and it is not restated here.

`docs/contract.md` fixes the read surface as `Views (CLI): runs, status, host,
monitor RUN [--filter NAME|SPEC] [--all], results, goals, transcript RUN [NODE],
telemetry [--breakdown]`, and fixes three process exit codes: `1` accepted-not-
yet-reconciled, `2` refused, `3` nothing is driving the run. Between those two
sentences there is no verb a supervisor can put in a wake loop, and the document
is committed as approved, so the verb is here and the amendment is this entry.

**What the surface is missing, measured on the runs that lost work to it.**
`monitor` makes one pass over the store and returns; an attached `start` streams
until it is killed. Neither is a *bounded* wait, so a watch that had to survive
one supervisory turn was written as a shell loop. `status` takes no options at
all, so every one of those loops read it by matching prose — and two of them
failed differently. One matched a word inside an embedded host-health report and
called a healthy dispatch dead. Another filtered out the one line that says a
question is waiting, and went silent while twenty-six updates queued behind a
question asked three times, with every other indicator green. On a third run,
four destructive graph edits matched no wake condition at all and were never
noticed; what eventually surfaced them was the run dying.

**What this build now does.** `onepipeline watch RUN` blocks. It takes the run
and the profile selection `monitor` takes — the same `ReadArgs`, so a profile
this run does not have refuses the command before anything blocks — and four
more. **Entry 99 records rulings that since moved what ends the wait**: the
default set, what `surface` and `node-settled` fire on, a run nothing is driving,
a sixth ending `run-changed` with exit `7`, and the return record's `blocking` and
`summary`. What follows states this build as it now stands, and entry 99 is where
each change is argued:

- `--timeout SECONDS|none` (default 300) bounds the wait. `0` reads once and
  returns; `none` does not bound it at all, so a supervisor asking to be woken
  when something happens is not woken by a clock instead. The two are spelled
  differently on purpose: collapsing "no bound" onto `0` would have made one
  value mean both the shortest wait there is and the longest.
- `--tick-interval SECONDS` (default 30) is how long a silence may last before
  the stream says it is still there. `0` turns the heartbeat off. Deliberately
  **not** `--heartbeat-interval`, which `start` no longer takes either (entry 151).
- `--cursor CURSOR` resumes from what an earlier watch printed.
- `--until CONDITION` names what the wait returns on, and is **repeatable**: the
  wait returns on the first of them to fire and the return record says which one
  did. The vocabulary is `settled`, `surface`, `nothing-driving`, `node-settled`
  and `node=<ID>`, and it is validated when the command is invoked — see below.
  A fifth word, `run-joined`, is a flow watch's alone (entry 114) and refused on
  a run's, and so is a sixth, `landing-progress` (entry 123).
  Given none, the wait returns on `surface` and `node-settled`; given any, those
  named replace that set.

It writes one line per meaningful event and one heartbeat line per interval of
silence. **Meaningful** is a closed set of this crate's own kinds —
`edit-committed`, `command-accepted`, `edit-rejected`, `node-settled`,
`planner-surface-queued`, `decision-pending`, `decision-cleared`,
`completion-requested`, `run-stopped` — which is every class a supervisor acts on
and not the siblings' token-by-token detail, which is what `monitor --all` is
for. A graph edit is emitted whichever author issued it, so the monitor's edits
reach the same line a planner's do, and an accepted command that changed no graph
— entry 65's `command-accepted` — reaches it beside the one that did, because
what a supervisor acts on is the command having been accepted.

**A record has to be this crate's by source as well as by kind.** A kind is a
wire string that no library owns, and this stream is three libraries merged, so a
sibling that one day spells `node-settled` the way this one does would — under a
kind test alone, and under `--all`, which is the selection that admits it —
reach a supervisor as a node settling, reporting as settled work that settled
nothing.

**Every heartbeat states how many planner surfaces are unread and of which
kinds.** That is the property the verb is worth having for, rather than an
ornament on it: the failure it replaces is a watcher that filtered the one line
that mattered, and putting the count on the line that is written *because
nothing is happening* is what makes it unfilterable by a caller matching events.
A zero is said out loud — "0 unread planner surfaces" — because "nothing is
waiting" and "this line does not mention what is waiting" read identically.

**Six terminal conditions, six exit statuses.** The run settled `complete` is
`0`. Nothing is driving the run is `3`, which is the code this crate already
assigns to that condition and is reused rather than given a number of its own —
and, since entry 99, it is the run going from driven to undriven while the watch
waits. A planner surface waiting is `4`, the wait elapsing with the run still live
is `5`, a node the wait was told to return on settling is `6`, and `run-changed`,
a run nothing was driving when the watch armed moving under it, is `7` — four new
public constants in `src/error.rs`, `EXIT_SURFACE_WAITING`, `EXIT_WATCH_ELAPSED`,
`EXIT_NODE_SETTLED` and `EXIT_RUN_CHANGED`, because `1` and `2` are each spoken
for by a different question and overloading either would put a caller back to
reading prose.

**Entry 66 later gave `unwatched` that same `6`**, on the reading this paragraph
already takes: every code above `3` belongs to a single verb's protocol, an exit
status is per invocation, and a caller always knows which verb it ran — so the two
are one number carrying two meanings on two commands, and no caller can meet both.
It is noted here as well as there so that a reader arriving at either entry meets
it. Reusing `3` for a run nothing is driving, above, is the same reading applied to
the shared set rather than to a verb's own.

**The selector, and why the wait may now have no bound.** Everything above was
built for a wait a caller *bounded*, and a bound is a number nobody knows: the run
this entry comes from went forty-five minutes without a line while its driver died
of a full disk, three dispatches stalled and two findings went unread, and what
was watching it was a loop somebody wrote because the verb could not be told what
to wait for. So `--until` is repeatable and its vocabulary is
`settled`, `surface`, `nothing-driving`, `node-settled` and `node=<ID>`; the wait
returns on the first of them to fire, and the return record's `condition`, `exit`
and — for the two that name a settlement — `node` say which one did, so a caller
branches on a status and a field rather than on prose. **The two values that
predate this kept their meanings exactly** when the selector was added; entry 99
since widened `surface` and made the default `surface` and `node-settled`.

`--until settled` and `--until nothing-driving` name conditions this verb returns
on whether or not they were asked for, because a wait that could outlive the run
it watches is the silence the verb exists to end — so what naming them *adds* is
nothing, which is precisely why `--until settled` still means "report a surface,
and wait through it" — any unread one since entry 99, which widened what a
surface is. `--until node-settled` fires on any node of the run
settling, and `--until node=<ID>` on that node settling; both are read from this
crate's own `node-settled` records ahead of the watch's cursor, and neither is put
through the caller's profile — a profile shapes what this reader is *shown*, and
what the wait returns on is a fact about the run rather than about the view over
it.

**Every condition is validated when the command is invoked**, before anything is
streamed and before anything waits, because a wait with no bound turns a mistyped
condition into a silence with no end. A condition this verb does not offer is
refused by the parser naming the ones it does. A `node=<ID>` naming a node the
run's graph does not hold is refused naming that node and the ids the graph holds.
And a condition nothing in the run's remaining life could satisfy is refused
naming what it would never fire on, rather than becoming a wait that never
returns: that is a node which settled `done` with no settlement of it left for
this watch to read, because `done` is the one status nothing dispatches out of
again — every other settled status can settle once more, a failed or cancelled
node by a retry, a parked one by a requeue, a waiting one by an attestation, a
draft-complete one by the release it waits on. A condition the run has **already**
satisfied is on the other side of that line and is answered rather than refused: a
settlement at or past the cursor is read on the very first pass and returns
immediately. A condition that cannot fire is refused whether or not some other
condition would have ended the same watch anyway — it is a mistake in the command,
and answering it with a different condition's status would hide it behind an exit
code the caller reads as an answer.

**Settled here is the graph being `complete`, not the loop having nothing left to
do.** A run whose one node failed has converged, and returning `0` over it would
be the false completion this crate exists to stop reporting; such a run reaches
the caller as `3`, exactly as it does through an attached `start`.

The two forms go out on the two descriptors an attached `start` already splits:
the human lines on standard error, and one NDJSON record per line on standard
output — `{"watch":"event","event":{…}}`,
`{"watch":"heartbeat","run_id":…,"unread":…}`, and a final
`{"watch":"return","run_id":…,"condition":…,"exit":…,"node":…,"cursor":…,"unread":…,"blocking":…,"summary":…}`
— each flushed
as it is written, because a blocking verb whose consumer sees nothing until it
exits is the silence this verb exists to end. The machine form carries the whole
envelope rather than a rendering of it, as `next` already hands its caller the
events it read.

The cursor is `1:<run>:<byte>`: the run, and the offset into that run's journal
that the watch had finished reading. It is versioned because it is a promise to a
*later* invocation, which may be a different build, and it is validated at the
boundary like every other external input — a token this build cannot place is
refused by name rather than resumed from as though its digits meant a byte count.
**It names the run because a byte alone is a place in every journal there is.** A
supervisor watching several runs holds several of these, and one pasted against
the wrong run is the token that does not fail: it parses, it lands inside the
wrong journal's record boundaries, and it resumes from a point that means
nothing. A length check cannot see it, because a byte from a longer journal is a
plausible byte of a shorter one. The run is what makes it refusable by name. The
tail
read behind it (`journal::finished_after`) stops at a record whose writer has not
finished it rather than accounting for it, as the summary maintainer's tail read
beside it (`journal::finished_records_after`) does too: a tailer that advanced past a
half-written line would never come back for the rest of it, and on a live run
that line is the newest thing there is to say.

**What this does not do, and is the part the contract owner should rule on.**
`--until surface` returns on a planner surface and on nothing else that is
waiting for a person. This crate's own `decision_outstanding` is wider — a ready
`kind: human` node is a decision point too, and `status` reports it as one — so a
watch over a run parked on an attestation runs to its timeout and returns `5`.
That is honest rather than complete: the value is spelled `surface` and not
`decision` precisely so it does not claim the wider fact. Whether the verb should
grow a terminal condition of its own for a ready human action, or whether
`surface-waiting` should widen to mean every decision point, is the contract
owner's call and not this repository's. What the selector adds is narrower and
does not settle it: a human action reaching `waiting` is journalled as that node
settling, so `--until node=<ID>` naming it does wake a caller on the ready action —
but only one that knew which node to name, which a supervisor asking "is anything
waiting for a person?" does not.

**`monitor` carries the same cursor, so an observer keeps no file of its own.**
The surface is `onepipeline monitor <RUN> | --flow <ID> [--filter NAME|SPEC | --all] [--cursor <CURSOR>]`,
where `--flow` in the place of `<RUN>` reads a flow's landings instead (entry 123).
`monitor` has no cursor otherwise, so the host's observer persona kept one in two
files in its working directory, and that directory was a publication checkout: in
the run that closed `ai-orchestrator` #855 the observer's `monitor.cursor` and
`monitor.batch` were left in a `local-direct` checkout, the publication was
refused, and it was repaired by hand (`ai-orchestrator` #1004, root cause 4). So
every `monitor` pass — with or without `--cursor`, and including one that renders
no event — now ends its stdout with exactly one resume line after the trailer,
`-- cursor 1:<run>:<byte>`. The byte is the end of the last finished record in
the journal at the moment of the read, past records the profile hid, as a watch
advances its own. `--cursor` renders, in the existing line format, profile and
header, only the events from records that finish after that byte — what `watch
--cursor` would emit before its meaningful-kind selection. The token, its parser and the tail read behind it are the ones
`watch` uses rather than a copy, so a cursor either verb prints is one the other
resumes from, and a cursor `watch` refuses — malformed, another run's, past the
journal's end, or inside a record — `monitor` refuses the same way: exit `2`, the
reason on stderr, nothing on stdout. The events rendered and the byte printed
come out of one read of the journal rather than the view's own earlier read, so a
record appended between the two cannot be stepped past unrendered. A `monitor`
with no cursor renders what it rendered before; the resume line is the one thing
it adds. `status` is untouched.

`tests/e2e/watch.rs` drives the verb through the compiled binary — a line for a
graph edit the monitor issued, for a node settling and for a surface being raised;
a heartbeat carrying an unread count and its kinds; each of the five returns with
its own status; a resumed watch that repeats nothing; and the machine form
carrying the same events, counts, kinds and terminal condition as the human form
beside it. The selector is driven there too: several `--until` values on one
command line returning on the first to fire and naming which; a node condition the
run has already satisfied returning immediately; the same condition past its
cursor refused as one that could never fire; a node the graph does not hold refused
naming what it does hold; a wait with no bound returning only when a node settled
under it; and `--timeout 0` still reading once and returning.

## 59. A settlement projection cannot leave the destination's own `onetaskgraph.origin` alone — OPEN

**Proposal (for `onetaskgraph`, filed as
[nickderobertis/onetaskgraph#266](https://github.com/nickderobertis/onetaskgraph/issues/266)):
let a copy update a destination item without rewriting the correspondence that
item already records. A copy that found its destination through the *source*
item's declared origin has learnt nothing new about where the destination came
from, and records one anyway.**

The write-back projects a run's folded graph onto the plan it was launched from
by writing a shadow `local-md` store under the run and asking `onetaskgraph
project copy` to carry it across. `copy` is that product's whole write surface —
`project copy`, `task copy` and `document copy`, with no verb that updates an
item in place — so there is no second path this crate could take instead.

Every copy records where the copy came from. `onetaskgraph_core::engine::copy`'s
`carried` inserts `GlobalId::ORIGIN_KEY` — `onetaskgraph.origin` — into the
outgoing metadata of every item it writes, set to the qualified id of the item
being copied. It does so whatever the source item declares under that key,
whatever `--match-by` was given, and whether the destination item was created or
merely updated; and because the value differs, an item nothing else about the
projection would change is written anyway. Measured in all three forms — a source
item declaring the destination's own origin, one declaring none, and `--match-by
onepipeline.id` — against `onetaskgraph` 0.2.18 and against revision
`d8051ac20140e45b0b9f1747545e5a6ce7e6df5e`, which was the revision
`taskgraph::FIRST_REVISION` pinned and every check here installed when this was
measured; entry 44 records its retirement for a release.

So a destination item this crate projects onto is left carrying
`onetaskgraph.origin: onepipeline-writeback:<hex>` — a source that exists only as
a directory under the run's own root, and goes with it. **What that costs is a
correspondence, not a read.** A project an operator copied down from a hosted
board carries that board's id under this key, and it is what the next copy down
finds; overwritten, the next copy finds nothing and creates a duplicate beside
the item it should have updated.

**What this crate owns, it has fixed.** The dependency edges between the items a
projection carries were reaching the destination naming that same scratch source,
which made a settled plan unreadable outright — `onetaskgraph` returns an unknown
dependency target and every command that reads a plan is refused. That was this
crate's own: the shadow named each far task by its file alone, so it was a member
of no copied set and the copy carried it through rather than mapping it. It now
names them `<project>/<task>` and the edges arrive as the destination's own ids.
`store::a_settled_plan_reads_back_holding_the_dependency_edges_it_was_authored_with`
holds that, over two runs of one plan, against the real binary.

The identity key is what is left, and it cannot be reached from here: the only
write available stamps it, and no argument, metadata or match rule suppresses the
stamp. Recorded rather than worked around — a self-copy back over the destination
would restore an origin naming the item's own source, but that is a second full
round trip to the operator's store on every projection to write a value that is
still not the one the destination held.

`docs/contract.md` says nothing about `onetaskgraph.origin`; what it fixes about
write-back is the status and the settlement metadata, and entry 50 records what
this projection writes beyond that. This entry is the one thing it writes that
nobody chose.

## 60. Two manager-note ops overlap on the hard part and differ only in fields — OPEN

**Proposal (for the planner who owns the contract): collapse `context` and `note`
into one manager-note op named `note`, carrying `id`, a required `addressee`,
`text`, an optional `criterion`, a `deliver` of `live | next` defaulting to
`live`, and a `persist` boolean defaulting to `true`; remove `context` from the
envelope outright rather than aliasing it; drop `deliver`'s third value `auto`,
which named a combination of both axes; and bump the reply envelope to version
2, because this is a breaking change to a serialized contract.**

The contract's own sentence this replaces is in `docs/contract.md`: the op list
`add | drop | reparent | retry | cancel | requeue | attest | complete | context`,
the monitor allowlist `retry | requeue | cancel | context | add`, the envelope
`{"version": 1, "commands": [...]}`, and the paragraph beginning *"A `context`
note carries exactly one dispatch"* with its `deliver: auto|live|next`.

**Why they are one op.** They overlap on the entire hard part and differ only in
fields: both reach a live turn, both report an outcome. What separated them is
that `context` persisted to one further dispatch and addressed the worker
implicitly, while `note` took a required `addressee`, could bind the judge
through a `criterion`, and refused when it reached nobody. Those are three
orthogonal parameters rather than two operations, and `context` is exactly the
note with `addressee: worker`, no `criterion`, and persistence on.

The cost of shipping both is measured. A node of an operator's run was failed by
its judge for omitting something the manager had explicitly approved; the
approval had been sent as a `context` note, which renders into the worker's task
alone, so the judge never saw it. From that the operator diagnosed a phantom root
cause — that manager rulings do not bind at all — and acted on it repeatedly. The
reason they reached for the weaker lever is that this crate shipped two and the
consuming host's manager loop documents one. Removing the weaker one is what
makes that mistake unavailable rather than merely discouraged.

**Two axes, and `deliver` loses its third value.** `deliver` decides **when live
delivery is attempted** and `persist` decides **whether the note is also composed
into the node's next dispatch**; neither decides the other's question. Under that
split the `auto` this crate's `context` carried is not a point on the delivery
axis at all — it named a combination of both axes, "attempt the running turn, and
fall through to the next dispatch when there is none", and that fall-through *is*
persistence spelled a second way. A contract carrying both `auto` and `persist`
has two ways to say one thing, which is the defect this entry exists to remove,
one level down from the two ops it removes. So `auto` goes, and what it meant has
an exact spelling in the survivor: `deliver: live` with `persist: true`.

**`persist` carries forward only what live delivery did not take.** One sentence
for both `deliver` values rather than a rule per combination: `persist: true`
composes the note into the node's next dispatch **if and only if the note did not
reach a running turn**, and `persist: false` composes it into no dispatch at all.
Read it as "do not lose this" rather than as "send it twice". The four
combinations follow from that and from nothing else, and the block below names
each.

**The default is `deliver: live` with `persist: true`**, because it is the
combination that attempts the running turn *and* cannot leave the note nowhere.
It is not the only one that cannot leave it nowhere — `deliver: next` with
`persist: true` never reaches a running turn and so always composes forward — but
that one declines the live attempt, so it is not what a caller who says nothing
should get.

**One refusal rule rather than a table of special cases.** A note that would
reach nobody is refused, naming what left it nowhere to go. It is checked at the
envelope, where the two fields decide it between them — `deliver: next` with
`persist: false` reaches nobody by construction and never reaches a run at all,
and so does `deliver: next` to a node that has settled `done` — and at delivery,
where only the run can decide it, which is `deliver: live` with `persist: false`
and no turn that took it. Neither is written as a special case beside the other.
A blank `text` and an `id` the graph cannot reach are refused too, each naming
which it is.

**One consequence stated rather than left to be discovered.** Reaching the
running turn and being carried into the next dispatch are mutually exclusive
under that biconditional, so this op gives no way to do both. That is deliberate:
a correction that has to reach the live turn *and* still bind the node's next
dispatch is a ruling that survives a re-dispatch, and `amend` is the op for that
and is unchanged here. So the note is not given a second, weaker way to say what
`amend` already says properly.

What that makes load-bearing is the **disposition**. A caller sending the default
learns from it — not from a refusal — which of the two happened, so `carried`
joins the four the conversation reports, and the five are exhaustive and mutually
exclusive. That is the same biconditional `persist` is defined by: the
disposition's shape and the field's semantics were chosen together rather than
arrived at separately. A caller that needs a refusal when the running turn did
not take the note asks for `persist: false` instead.

**`context` is removed outright rather than aliased**, which the envelope's
`deny_unknown_fields` turns into the intended failure: a caller still sending
`context` is refused by that name at the wire. Two consequences go with it. The
monitor allowlist loses `context` and gains nothing, so it is
`retry | requeue | cancel | add`: `note` stays off it for the reason `amend` is
off it, since a note may bind a criterion the node's judge decides against, and
an observer that wants a node told something surfaces it. And the journal's
`context-added` operation stays **readable and unwritten** — a run store written
before this change still folds, because a record this build could not fold is a
run whose graph cannot be projected at all.

**Where the shape is declared.** Once, on `onepipeline::channel::Command::Note`,
which is what a consumer reads and what a consuming repository's documentation
derives from. Nothing in this repository restates it; this entry's block is the
machine-readable projection of it that `tests/contract.rs` drives.

`note`'s collapse arrives with a **minor** version bump, cut by `release-plz`
from the `feat!` commit that introduces it — a breaking change pre-1.0 is not yet
a major.

**What this crate does today is the block below, and the block is the source.**
`tests/contract.rs` parses it out of this file and holds it against the types:
the op named here must be one this build accepts and the contract's own list does
not, the ops must round-trip as written, the removed op and every malformed note
must be refused at the envelope, the defaults must be the ones named and must be
omitted from a re-serialized note, and the dispositions must be exactly the ones
this build carries. `tests/note/` drives all of it end to end against the real
`oneagentgraph` and a real two-party conversation, including both directions of
the `persist` biconditional and both halves of the reach-nobody rule.

```json
{
  "envelope_version": 2,
  "removed": ["context"],
  "fields": ["id", "addressee", "text", "criterion", "deliver", "persist"],
  "required": ["id", "addressee", "text"],
  "addressees": ["worker", "supervisor", "both"],
  "deliver": {"values": ["live", "next"], "default": "live", "gone": "auto"},
  "persist": {"default": true},
  "combinations": [
    {
      "deliver": "live",
      "persist": false,
      "means": "the running turn is attempted; where it took the note that is the whole of the delivery, and where it did not the note is refused, because it composes forward into nothing and so reached nobody"
    },
    {
      "deliver": "live",
      "persist": true,
      "default": true,
      "means": "the running turn is attempted; where it took the note the note composes forward into nothing, and where it did not the note is composed into the node's next dispatch and is not a refusal"
    },
    {
      "deliver": "next",
      "persist": true,
      "means": "the running turn is not interrupted, so the note never reaches one and is always composed into the node's next dispatch"
    },
    {
      "deliver": "next",
      "persist": false,
      "means": "no live delivery is attempted and the note composes forward into nothing, so it reaches nobody whatever the run does"
    }
  ],
  "ops": [
    {
      "op": "note",
      "id": "build",
      "addressee": "worker",
      "text": "the reviewer asked for a smaller diff; stop editing src/old.rs",
      "criterion": "`version.txt` holds `v: 2`"
    },
    {
      "op": "note",
      "id": "build",
      "addressee": "supervisor",
      "text": "the four comment lines are out of scope: do not fail the node for them",
      "deliver": "next"
    },
    {
      "op": "note",
      "id": "build",
      "addressee": "both",
      "text": "the running turn takes this or nothing does",
      "persist": false
    }
  ],
  "monitor_may_issue": [],
  "monitor_allowlist": ["retry", "requeue", "cancel", "add"],
  "reached": ["queued", "worker", "supervisor", "judged-with", "carried"],
  "refused": [
    {"op": "context", "id": "build", "note": "the fixture moved"},
    {"op": "note", "id": "build", "addressee": "worker", "text": "   "},
    {"op": "note", "id": "build", "addressee": "sponsor", "text": "ship it"},
    {"op": "note", "id": "build", "text": "ship it"},
    {"op": "note", "addressee": "worker", "text": "ship it"},
    {
      "op": "note",
      "id": "build",
      "addressee": "worker",
      "text": "ship it",
      "criterion": "the tree pins oneagentgraph 0.3.15"
    },
    {
      "op": "note",
      "id": "build",
      "addressee": "worker",
      "text": "ship it",
      "deliver": "auto"
    },
    {
      "op": "note",
      "id": "build",
      "addressee": "worker",
      "text": "ship it",
      "note": "the fixture moved"
    }
  ],
  "reaches_nobody": [
    {
      "op": "note",
      "id": "build",
      "addressee": "worker",
      "text": "nowhere to go",
      "deliver": "next",
      "persist": false
    }
  ],
  "api": {
    "module": "onepipeline::note",
    "call": "deliver",
    "with": "deliver_with",
    "answers": ["To", "Queued"]
  }
}
```

## 61. A decision point is cleared by a third thing the contract does not name: its asker going away — OPEN

**Proposal (for the planner who owns the contract): amend the decision-point
sentence in `docs/contract.md` to name a third clearing. A blocking surface
stops holding its dependents back when the process that raised it has exited and
the side that asked has ended with it — because there is then nobody an answer
could reach, and a subtree paused on one is paused for the rest of the run.**

The contract says, of a decision point:

> A blocking surface — a ready `kind: human` node's attestation, a completion
> request, any surface declared blocking — holds its dependents back while
> independent branches proceed, and clearing it (`attest`, `reply`)
> auto-resumes the paused subtree inside the running loop, with no external
> driver action.

Two clearings are named and both are somebody answering. There is a third, and
it is not an answer: the observer member's conversation ends, its graph tears
down, and the the retired onemessagebus server that raised the question reaches the
end of its frame stream and exits. The question is left in the queue with no
reader for its answer — `serve` is the only process that was waiting on one —
and every supervisory view goes on reporting it. An operator measured one such
entry standing for an hour and twenty-five minutes, in every `status` render and
every `watch` heartbeat, as one unread planner update; it cleared when they
consumed it by hand.

That is not clutter. The count of unread planner updates is the one line a
supervising manager is forbidden to filter, because a blocking surface produces
no other signal until it is read, so an entry nothing can ever answer degrades
the single indicator that discipline exists to protect — permanently, and in the
direction that teaches its reader to stop trusting it.

**What the code does.** `ChannelState::abandon` marks every surface a serving
session raised that is still outstanding when its frame stream ends. A marked
surface is not a decision point (`engine::decisions_now` skips it), is not
counted by the unread accounting (`views::Unread`), and does not make the run
read as awaiting a planner (`views::blocking_surface`). It is **not** deleted:
the queue holds the only copy of an unread surface's text that any reader can
reach, so the text stays where a reader already looks for it, `next` still hands
it over carrying `abandoned: true`, and `status` says how many are there. A
surface already in the pending slot is marked **where it is**: it has been
delivered, so it is not handed over again, and the slot is what a verdict binds
to and where a listener coming back for it looks. `status` says that one out
loud on its own line rather than as a decision the run is held on. (This
paragraph originally said the slot was withdrawn and its surface put back among
the readable ones; **62** is why it is not, and what that cost.)

**The discriminator is the asker, never the server**, and `serve` now names which
ending it reached rather than inferring one from the fact that its loop stopped.
the former driver outcome is that set, and it has exactly three members. `StreamEnded` —
the frame stream ended — and `Completed` — the member declared its work done in a
verdict this session carried back to it — both mark what the session leaves
behind. `SessionOver` proves only that *this process* is done: the member is
still holding the stream open and still working, so a question it is still owed
is not marked, and the surface stays counted, claimable, readable, and
answerable. (The first was originally called `AskerGone`, which is the name of
the mistake **62** repairs: the stream ending is the listener's ending, and it
was never the asker's.) The stream is therefore not what tells the endings apart — a
completed member's is still open too — and whether anybody is left to read an
answer is. **What no ending settles for good** is whether the *asker* has gone:
a listener that ends is one listener, and **62** is the other half — a later
listener of the same asker takes back what this one gave up.

Making `SessionOver` reachable at all is what `ONEPIPELINE_SERVE_SESSION_SECONDS`
is for. Unset — the default, and every existing caller — is unbounded: the
session ends when its member's stream does, exactly as before. A host that spawns
the judge side **per turn**, as this library's own dag-scope graph does, bounds it
so the server does not outlive the turn it was spawned for; reaching that bound
ends the process with exit 0 and a line on stderr naming the bound, saying the
stream is still open and how many surfaces stay in the queue waiting for an
answer. The bound is a deadline rather than a hint — a member that has gone quiet
holds the session no longer than one still sending — and it is read before a
frame is, never during an exchange, so a verdict a member is waiting on is never
cut off half-written. A value that is
present but not a whole number of seconds greater than zero — or that is one this
host's clock cannot name — is **refused** before the first frame is read. Read as
the unset it is not, a mistyped bound would silently give the session the one
behaviour the operator was trying to change, and a session that cannot honour its
bound must not raise a question it will not stay for.

Held end to end by
`channel::a_surface_whose_server_exited_with_its_asker_gone_stops_counting_as_unread`
and `channel::a_blocking_surface_outlives_a_server_that_stopped_while_its_asker_stayed`,
each against a real the retired onemessagebus server the test starts and lets end on its own —
neither signals one — asserting on what `runs` and `status` printed, on what
`next` handed back, and on `reply` still being accepted afterwards.

**What this entry is waiting on** is whether the contract wants that third
clearing written into the sentence above, and whether it wants a word for the
state on the public surface — `next` reports it today as a field on the surface
it hands back, which the contract's channel paragraph does not describe either
way. No journal kind was added for it: this library's own kinds are a closed set
the contract enumerates, and the record of what became of each surface is the
run's own `channel/surfaces.jsonl`, which carries a further line under the
surface's own id. The `decision-cleared` the loop already emits when the surface
stops holding its subtree is unchanged, and says the same thing about the
dependents it released.

## 62. A question is taken back over by the next listener of the same asker, which the contract does not name — OPEN

**Proposal (for the planner who owns the contract): amend the decision-point
sentence 61 quotes so that the third clearing is the *asker* going and never the
listener it spoke through. A blocking surface stops holding its dependents back
when nobody is left waiting for its answer; a serving process exiting is not that
fact, and while a later session of the same asker is still waiting on what an
earlier one raised, the question is a decision point again.**

61 named a third clearing and then read it off the wrong thing. It said that a
frame stream ending proves the side that was asking has gone — true of a member
whose whole conversation the stream is, and **false of every asker that rents a
listener**. The one supported way a dispatched agent puts a blocking question to
its manager is such an asker: `ask-manager.sh` raises the question through one
the retired onemessagebus server, whose stdin is a pipe a `printf` closes at once, and
then waits for a verdict through a *succession* of those sessions — re-arming
each time one exits with the same question still open and the same agent still
blocked. Every one of those exits was read as the agent going away.

**What it cost.** Measured on one host, one journey of the consuming repository
run alone against three published engines with nothing else changed: 7.10s
passing one release back, 9.19s passing at the release before this behaviour,
and a **728.06s failure** at the release that added it. The queue at the moment
of failure held `{"waiting": [], "pending": null, "next_id": 3}` — the question
in neither slot — because two halves compounded: the exiting listener withdrew
the pending slot and put the question back among the readable ones, and the next
`next` then consumed it out of the queue entirely. A manager's verdict naming it
was refused, correctly, for naming a question the run had not handed out. Nothing
raised a surface, nothing failed a node, and the agent blocked for its whole
reply window and was killed with nothing on either pipe: the failure is invisible
from a manager's seat, because a question that never arrives looks exactly like
an agent that never had one.

**What the code does.** A serving session says **who it listens for** before it
reads a frame — `ONEPIPELINE_CHANNEL_ASKER`, an opaque word compared only for
equality — and every surface it raises carries that asker. `ChannelState::attend`
is `abandon`'s other half: at the start of a session, every surface of that same
asker that an earlier session marked has its mark cleared, in place, and the
session takes them into what it will itself leave behind. So a question a manager
has read is in the pending slot again for a verdict to name; one nobody has read
counts as unread again and holds its subtree again; and neither is moved,
re-queued, or handed to a manager a second time. The run's own
`channel/surfaces.jsonl` carries the correction under the surface's own id,
beside the line that said nobody was waiting on it. Nothing was added to the
journal: this library's kinds are a closed set the contract enumerates, and the
`decision-pending` the loop already emits when the question holds its subtree
again says what happened.

**Adoption is scoped to the asker, and that is what keeps the repair from
undoing 61.** Run-wide adoption would have been simpler and is wrong: replies on
this channel are claimed by whichever reader reaches one next, so *any* live
session is arguably a reader — and a dead member's question would then be
resurrected, holding its subtree and inflating the one count a supervising
manager may not filter, for as long as any unrelated session happened to be
serving that run. That is 61's own defect arriving through another door. A
session of another asker adopts nothing, and a session naming no asker adopts
nothing and is adopted by nothing, which is every caller that predates this.

**Every dispatch already carries an asker**, composed beside its scratch
directory in `executor::prepare_dispatch_env` and valued as that directory's
path: what has to be true of the value is that every session one dispatch serves
through carries it and no other dispatch does, which is exactly what that
directory already is. So the wrapper above is named without changing a line of
it, and
`scratch::every_dispatch_is_given_an_asker_of_its_own_that_no_other_dispatch_carries`
is that half stated on its own, off the run's store rather than off anything a
double reported: that a dispatch is given one, that no two dispatches share one,
and that it is the scratch directory that same dispatch was given — the sentence
above is gated there rather than only written here.

Two values are **refused** where the variable is read, before the first frame is,
and `channel::Asker` is the type that makes neither representable afterwards. A
**blank** one is not an identity: every session carrying one would match every
other, so the session holding it would take over questions belonging to askers it
has never heard of. One that is **not text** is worse for not announcing itself:
read lossily, two environments that differ collapse onto one string of
replacement characters and two askers silently become one. The queue's own record
is read back through the same check, and a name recorded there that identifies
nobody is read as **nobody** rather than refused — a queue is read with
`unwrap_or_default`, so refusing one field would read the whole queue as empty
and lose every surface in it. Either way no blank or unreadable asker exists
inside this crate.

**What a consumer writing an asking wrapper may rely on**, without reading any of
the above:

1. A question is raised by writing one compact JSON frame to one the retired onemessagebus server
   session, which queues it and waits for the verdict.
2. That session carries an asker if `ONEPIPELINE_CHANNEL_ASKER` is set in its
   environment. A dispatch this engine makes sets it; a wrapper may set it
   itself, to any non-blank word that is the same for every session of one asker
   and different for every other asker.
3. **Re-arming is starting another session carrying the same asker and sending it
   any frame.** Before that session reads the frame, everything the asker left
   outstanding is owed an answer again: a question a manager had read is back in
   the slot a verdict binds to, and `status` reports the run as waiting for that
   decision. This holds however many times a listener is replaced.
4. Between one session ending and the next beginning, the question reads as one
   nobody is waiting on: it holds nothing, is not counted unread, and the run
   does not report awaiting a planner. Nothing is lost in that window, and the
   next session closes it.
5. A question a manager has already been handed is **not handed out again**.
   `next` will not return it; it stays in the pending slot, and `status` prints
   its text on a line of its own while nobody is waiting on it.
6. When no further session of that asker starts, the mark stands: the subtree is
   released, the unread count stays clean, and the text stays readable — through
   `next` if it was never read, and through `status` if it was.
7. A session of a different asker changes none of this, and neither does one
   naming no asker.

Held end to end by
`channel::a_question_survives_its_listener_being_replaced_and_the_verdict_reaches_the_asker`,
which drives three real the retired onemessagebus server processes it starts and lets end on their
own — none is signalled — leaves one question open across **two** replacements of
the listener, and asserts on the verdict a manager sent afterwards arriving on
the third listener's own stdout rather than on any stand-in for it; and by
`channel::a_listener_of_another_asker_leaves_an_ended_askers_question_alone`,
which is the same seam from the other side. 61's own two journeys are unchanged
and still hold the direction it was written for.

**What this entry is waiting on** is whether the contract wants the asker named
on its public surface at all — the environment variable, and the `asker` a
surface `next` hands back now carries — or whether the third clearing should be
stated in the sentence 61 quotes and the mechanism left unspecified.

## 63. A verdict is claimed by whichever reader polls next, and the question it answers has no claim on it — RESOLVED

**Proposal (for the planner who owns the contract): state whether a reply is
addressed. The contract says a reply is routed by the halves it carries, "never
by which reader reaches the queue first" — which settles the routing *between*
the two paths and says nothing about the readers on the verdict side, where
arrival order decides everything. Either the verdict half names the surface or
the asker it answers and is handed only to a reader waiting on that, or the
contract says outright that it is not addressed and a run with two listeners has
two claimants for one ruling.**

**What the code does.** `ChannelState::claim_reply` hands the oldest reply no
reader has taken to whoever asks next, advancing one cursor. Which readers reach
it at all is decided by the halves — a commands-only envelope is not on this
queue — and among the ones that do, nothing distinguishes them. the retired onemessagebus server
follows **every** frame with a wait that claims, a monitor's non-blocking
narration included, so a scoring session that raised something nobody is waiting
on takes the ruling meant for the blocking question a dispatched agent is still
sitting on. The receipt says `delivered` either way, because the reply was
queued, which is all the queue can answer for.

**What it cost.** A manager's ruling reached nobody during real supervision while
the worker re-asked the identical question under the same correlation token; a
second, commands-free copy of the same verdict then unblocked it, and nothing in
either receipt said which of the two envelopes had answered the question. Two
candidates were weighed. The listener re-arm 62 repairs is **not** it: a
withdrawn question does not explain a *queued* verdict going unread, because
`claim_reply` consults neither the pending slot nor the asker and hands an
unclaimed reply to the next poller whatever became of the surface. This is what
survives, and it survives 62's repair —
the journey that drove it end to end on top of that fix placed: a blocking question in the slot with its
asker between listeners, a second asker's session polling, one ruling, and the
scoring session reading it back while `status` reports the question answered.

**Why nothing here resolved it then.** Addressing a verdict is a change to the
routing the contract states, and 62's asker is the identity it would be addressed
by — so the two entries are one decision, not two. Recorded rather than repaired.

**Ruling: a reply is addressed.** The planner ruled it for
`onepipeline-adopt-bus-channel`, and `docs/contract.md`'s channel paragraph states
it, `--correlation` included. The channel is `onemessagebus`'s now, and a question
the retired onemessagebus server raises is asked through the bus, which stamps it with a
correlation; a verdict is bound to one question and stamped with that question's
correlation on `replies.jsonl`. `reply --correlation <c>` binds to the question
`c` names, and refuses, naming it, a correlation no pending question holds. A
verdict naming none is bound, in order, to the question whose
`ask-manager-token:` its `message` echoes, to the question the pending slot holds,
and to the oldest outstanding question a live listener is waiting on; with none of
those it is queued with no correlation, as it always was, for the next listener to
read. A later ruling on the same task dropped a fifth rung, the oldest outstanding
question at all: a question whose listener had gone may already have been handed a
verdict bound to nothing, and binding the next verdict to it kept that verdict from
every listener still reading, which 0.28.2 never did
(`journal::a_verdict_whose_record_will_not_fit_is_refused_with_the_ruling_still_owed`). A listener reads its own question's answer, a
ruling on any other question its asker raised, and a ruling bound to no question —
never a ruling on another asker's question.
`channel::a_verdict_reaches_the_question_it_answers_rather_than_whichever_listener_polls`
drives the case above end to end: the scoring session is told its own wait
elapsed, and the blocked agent's next listener reads the ruling without a second
copy being sent.

## 64. `reply` answers a JSON object the contract never states — OPEN

**Proposal (for the planner who owns the contract): state `onepipeline reply`'s
answer. The contract fixes its exit codes — "reply exit 0 = applied, 1 =
accepted-not-yet-reconciled, 2 = refused/malformed" — and says nothing about the
object the verb prints, which every caller reading more than an exit code parses.
Either the contract states it, or it says outright that the body is this build's
and not promised.**

**What the code does.** One JSON object, always, on stdout. Two keys are always
present and two are present only when the envelope carried the half they name:

```json
{
  "reply": {"present": "always", "values": "a whole number"},
  "state": {"present": "always", "values": ["delivered", "applied", "queued", "dropped"]},
  "verdict": {"present": "with a verdict half", "values": ["delivered", "dropped"]},
  "commands": {"present": "with commands", "values": ["applied", "queued", "dropped"]},
  "notes": {"present": "with a note, once applied", "each": ["queued", "applied"]},
  "hooked": {"present": "when a hook changed the envelope", "values": ["changed"]}
}
```

`reply` is the identifier in the channel. For an envelope carrying commands it is
the envelope's durable id in the run's command record, whichever process applied
them — see *Amended: `reply` for a direct apply* below. `state` names whichever
half the branch the envelope took is named for.

An **absent** key means the envelope carried no such half, which is a different
statement from a half that was carried and did nothing: a receipt that named both
halves always would make an envelope that gave a ruling indistinguishable from
one that never carried it. `reply` and `state` keep the spelling and the meaning
they had before the other two existed, so a reader written against the older
answer is unaffected — held by
`channel::a_reader_of_the_older_receipt_still_reads_every_answer`, which
deserializes each of the three shapes through a struct carrying only those two
keys.

`verdict` says `delivered` for the same reason `state` always has: **delivery on
this channel is acceptance.** A planner writes when it has something to say and
nothing has to be listening at that moment, so what a receipt written at
submission can answer for is that the ruling reached the queue. Which reader then
claims it is entry 63, and is not this key's to answer.

**Why the two keys exist.** One `state` word describes one half, so an envelope
that both ruled and edited reported whichever half its branch is named for and
the other was invisible — during real supervision a manager sent two envelopes to
one question and could not tell from either receipt which had answered it.

`src/driver.rs`'s `submit` is where the object is written, and the block above is
its source: `channel::the_reply_receipt_names_each_half_the_envelope_carried`
reads **this entry** — every key, the words each may answer, and which half each
one's presence depends on — and drives an envelope of each shape through the
verb, so a key, a word, or a presence rule that moves on either side fails there
rather than drifting.

**Amended: hooks, ruled.** The planner channel's offers run the bus's hooks, and the
receipt says what they did. `state` answers `dropped` when hooks dropped the whole
envelope: nothing was queued, applied or delivered, `reply` is `0`, and that is a
receipt at exit 0 rather than a refusal. `verdict` and `commands` each answer `dropped`
for a half the envelope carried that a hook dropped, and each half describes the envelope
as it was queued after the hooks ran. `hooked` is present, answering `changed`, only when
a hook changed or rerouted any part of the envelope before it was queued, and what was
applied is then the changed envelope. A hook's refusal, and an unjudged answer, are
refused at exit 2 in the hook's own words, wrapped exactly as a validator's are.

**Amended: `notes`, ruled.** The manager ruled on the plan node `op-envelope-outcome`, as
rule 6 of the amendment entry 108's [*Answered at hand-off*](#answered-at-hand-off--ruled)
states, that the receipt gains one optional key and nothing else. `notes` is an object from
each node a note in the envelope named to that note's result: `queued` while it waits in
its receiver's inbox for that receiver's turn, which is what a run's live driver answers
for every live note it hands off, and `applied` for a note this process applied itself
with nothing driving the run, or one `deliver: next` carried to its node's next dispatch.
Of several notes to one node, one waiting makes that node's word `queued`. The key is
absent when the envelope carries no note, and when its commands are not answered yet —
`state` `queued`, which says nothing about any note. A submitter can tell from the receipt
alone that a note waits, without reading the channel. Older readers ignore the key, which
`a_reader_of_the_older_receipt_still_reads_every_answer` holds. It is declared once, as
`verbs::Receipt::notes`, whose values are the channel layout's own `CommandVerdict`, and
the block above states it; the journeys read `each` as the words each node's value may
take.

**Amended: `reply` for a direct apply, ruled.** The manager approved, for the plan node
`op-withdraw-applied-note`, that an envelope this process applies itself — because nothing
was driving the run — is recorded in the run's command record under the next envelope id,
the same 0, 1, 2… numbering the queue gives every envelope, claimed and answered there as
a reconciler answers one, and that `reply` carries that id rather than `0`. Its notes name
that id and their index, so a carried note of it not yet composed into a dispatch is
withdrawn by `withdraw-note` whether or not a driver runs by then, and a driver adopting
the run finds the envelope answered and never applies it a second time. In the library the
shape is `verbs::ReplyOutcome::AppliedHere { reply, verdict }`, whose `reply` is that id
and which `Receipt::reply()` returns. `state` and `commands` still say `applied`. Since
numbering starts at `0`, `0` is a real envelope id here. A verdict written straight to a
settled run's record, with no commands, is still `ReplyOutcome::Answered { reply: 0 }`.
This changes a public enum's shape and what the wire's `reply` means for a direct apply,
so it is released as a breaking change.

## 65. One journal kind means both "a command was accepted" and "the graph changed" — OPEN

**Proposal (for the planner who owns the contract): add one kind to this
library's closed set, `command-accepted`, for an accepted command that commits
nothing a reader folds; hold `edit-committed` to meaning that committing the
command is what made the change it records; and add one field,
`operation_kinds`, to both, carrying the kinds of the operations the
record committed.**

The contract's merged-stream paragraph lists `edit-committed` and says of it only
that it "carries the `author` that submitted the edit". The code emitted it for
**every** successfully compiled command, including a `finding` — which compiles
to a `finding-raised` operation that mutates no graph and whose actual record is
the planner surface it raised — and a `complete`, whose record is its own
`completion-requested`. So one kind carried two meanings, "a command was
accepted" and "the graph changed", and every reader wants the second. During one
supervision window a monitor raised that as a defect twice, and both were correct
observations of a misleading name.

**What decides which kind.** [`edits::Operation::commits_a_change`](../src/edits.rs)
— exhaustive over the operation enum, so a variant added later has to answer it.
It is deliberately about everything a reader folding the operation list *moves*
rather than about the desired graph alone, because those are one durable document
to that reader: an attestation, a park, a supersession, a note still owed to a
next dispatch and a settlement from evidence each move a node's recorded state
and are read back off this record by name. `edit-committed` is what such a reader
already takes to mean "something changed", and it keeps meaning exactly that. The
two operations that answer `false` are the two that are **reports** — the record
of them is not what makes them true — and neither is read off an operation list
by anything, here or downstream. That is what makes the split cost a preceding
reader nothing: a `finding` it used to fold changed nothing when it folded it.

**`operation_kinds` rather than a second parse.** A reader wanting to know what
an edit did had to deserialize the command, know which operations each op-word
can compile to, and reproduce that mapping. The field is the list the record
already carries, spelled as the operations' own serde tags and in the order they
were committed, so a reader keys on what happened without parsing what asked for
it. Written on **both** kinds, because a reader that has to know which kind
carries the field is back to keying on the kind.

**Both directions of compatibility are the point, and both are held.** This
crate's own readers of the graph-change record — the fold that derives a run's
state, and the views that render it — read a journal written before this change
exactly as they did, because `edit-committed` still means everything it meant to
them. And a reader written against only the kinds a journal from before this
change carries still reports what it reported when it meets a journal this build
writes: the records it no longer sees were inert to it.

**The merged stream's envelope version moves to 2 for it, and the move is
additive.** A runs root outlives the build that wrote into it and holds journals
from every build that ever ran on the host, so "which shapes may this record
have" is a question a reader really has and prose cannot answer. At `1`, an
`edit-committed` may be an accepted command that changed nothing and carries no
`operation_kinds`; at `2` it means something changed and names what. Nothing was
removed, so version `1` is read **whole** and folds exactly as it always did —
[`ENVELOPE_VERSIONS_READ`](../src/event.rs) is that promise, and
`Envelope::written_at_a_known_version` is where it is asked. A record at a version
this build does not read is **reported rather than folded**: only a newer build
writes one, and what its kinds mean is that build's to say, so the fold sets
`strict` and a driver says so before it converges.

A **relayed** envelope keeps its producer's own version, exactly as it keeps that
producer's `stream`, `seq`, `source` and kind. So one run's journal carries both
numbers, and that is not a disagreement: the version says which build wrote the
envelope, and the read set is asked only of this library's own records.

It arrives with a **minor** version bump, cut by `release-plz` from the `feat`
commit that introduces it, exactly as entries 39, 40, 47, 53 and 55's additions
did. A consumer in another repository reads these names, so the block below is
the source: `tests/contract.rs` parses it out of this file, every event kind named
here must be one `PipelineKind` carries and the contract's own list does not, the
field must be one both records carry, and the two version numbers must be the
constants this crate publishes.

The keys are `journal_`-prefixed because the merged stream's envelope and the
**reply** envelope are two documents with two version lines: entries 57 and 60
move the second one, and a consumer reading these blocks must not take either for
the other.

```json
{
  "event_kinds": ["command-accepted"],
  "operation_kinds_field": "operation_kinds",
  "carried_on": ["edit-committed", "command-accepted"],
  "reporting_operations": ["finding-raised", "completion-requested"],
  "journal_envelope_version": 2,
  "journal_envelope_versions_read": [2, 1]
}
```

Driven end to end by `tests/e2e/live_edit.rs`'s
`a_command_that_changes_no_graph_is_journalled_apart_from_one_that_does` — a real
`finding`, and a real `add` naming a dependency, which commits two operations of
two kinds — and
held in both compatibility directions by `tests/e2e/compatibility.rs` against
`tests/golden/journal-before-command-accepted.jsonl`, the immutable record of what
a preceding reader knows and the version-1 journal this build has to keep reading.
The envelope shape itself is held to `tests/golden/envelope-v2.json`, with
`tests/golden/envelope-v1.json` beside it as what the version before this one
looked like.

## 66. A surface's delivery record says when it was delivered and not when its text was true — OPEN

**Proposal (for the planner who owns the contract): state that
`planner-surfaced` carries, beside the four fields it carries today, the instant
the surface it delivers was queued.**

The contract's merged-stream paragraph lists `planner-surface-queued` and
`planner-surfaced` among this library's own kinds and says nothing about what
either carries. `planner-surfaced` carried `kind`, `message`, `source` and
`blocking` — the delivered surface's text and nothing about *when* that text was
true. A surface is written in the **present tense** and is handed out whenever a
reader gets to it, and the queue holds a backlog, so the only instant such a
record carried was the envelope's own `ts`: the moment of the reading.

**What it cost.** Draining three stale surfaces produced three `planner-surfaced`
records 842 ms apart whose text still read `waited 2h47m, last answer:
not-answered` about a hold that had been flipped to fast adoption fourteen
minutes earlier. A monitor read them as one hold producing duplicate surfaces and
raised a grounded, specific and **wrong** finding off them, and a manager spent
the check it takes to decline one. Nothing in the three records could have told
that reader otherwise: two of them were the *same queued surface handed out
twice*, and their payloads were byte-identical.

**The instant rather than an age.** An age is computed against the moment of the
reading, so two hand-outs of one queued surface would carry two different ages
and read as two conditions — which is the confusion this exists to end. The
queued instant is a property of the surface, so one surface handed out twice
carries one value and two surfaces carry two, and a reader tells them apart on
the records' contents alone without holding the queue.

**Epoch milliseconds**, which is how every instant this crate records is spelled
and how the surface itself carries it —
[`channel::Surface::queued_at`](../src/channel.rs), already durable in the queue
since before this change and simply not passed on.

**Additive, and that is the whole of the compatibility story.** The four fields
are untouched, so every reader that predates the field reads what it always read;
a record written before this change does not carry the key, and the crate's own
fold — which reads a hand-out for the count and the envelope's `ts` — is
unaffected either way. No version moves for it: the merged stream's envelope
version says which shapes a *record* may have, and nothing a reader folds changed
meaning.

```json
{
  "delivery_kind": "planner-surfaced",
  "queued_at_field": "queued_at",
  "queued_at_units": "epoch-milliseconds",
  "carried_beside": ["kind", "message", "source", "blocking"]
}
```

Driven end to end by `channel::a_delivered_surface_is_recorded_with_the_instant_it_was_queued`,
which hands one queued surface out twice and a second surface once and reads the
three instants recorded, and held against a record from before the field by
`tests/replay.rs`'s
`a_delivered_surface_recorded_before_the_queued_instant_existed_still_reads`.

## 67. A queued reply exits non-zero, which the contract fixes as `1` — OPEN

<!-- llmlint: ignore[cli_output_contract] this entry *is* the proposal to give an accepted
envelope and an applied one one status: which of the two it was is on stdout, in the
receipt entry 64 states, and the status answers acceptance because a non-zero one from this
verb is a rejection to correct. -->
**Proposal (for the planner who owns the contract): amend the channel
paragraph's "reply exit 0 = applied, 1 = accepted-not-yet-reconciled, 2 =
refused/malformed" to `0 = applied or accepted-and-queued, 2 =
refused/malformed`, leaving `1` to mean what it means everywhere else in this
binary — a run that has not settled.**

The contract states three codes and the code wrote all three. What it could not
carry is the meaning the rest of the surface gives a non-zero status: `reply`'s
own documentation says a non-zero answer is **a rejection to correct and never a
command to resend**, and the code says the same in the comment beside the
receipt — "still queued: **not** an instruction to send it again". A caller
reading the status alone was told the opposite of both.

**What it cost.** Measured on one host during real supervision, one reply
answered `queued` at exit **1** and its edit applied cleanly eighteen seconds
later, while another answered `applied` at exit 0 — two outcomes of one
submission, one of which every status-reading wrapper treats as a failure. The
window that produces it selects for the edits worth applying: `retry` a failed
node, `requeue` a parked one, settle a wrong record are reached for on a run that
is **not progressing**, which is exactly the run whose driver is on its way out.
Divergence's other half is closed in the driver — a driver drains the command
queue on its way out, before it releases the run's ownership lock — and this half
is what is left over: an envelope that is genuinely still queued, waiting for a
driver.

**What the code does.** `onepipeline reply` exits **0** for a queued envelope, and
its receipt still says `"state": "queued"` and `"commands": "queued"` — entry 64's
object, unchanged, which is where a caller reads *which* of the two 0s it got. So
nothing that reads the receipt changes, and what changes is that a caller reading
only the status is no longer told a refusal. Beside the receipt, on **stderr**,
the reply says in words what is left to happen: the edits are on the run's durable
command queue, something has to drive the run for them to take effect, and they
are not to be sent again.

**`1` is not vacated.** It is a run's own *unfinished* — `drive` and `attach`
answer with it for a graph that is waiting or has a failed node — and
`plan check` answers with it for a plan carrying refusals. Both are unchanged;
what moved is only the one reading that made an accepted envelope share a status
with a rejection.

```json
{
  "reply_applied_exit": 0,
  "reply_queued_exit": 0,
  "reply_refused_exit": 2
}
```

Driven end to end by `channel::a_verdict_beside_edits_that_are_still_queued_is_delivered_anyway`
and `live_edit::edits_accepted_but_not_reconciled_in_time_are_reported_queued`,
which read the status a queued reply exits at and the words it says beside it,
and by `driver::an_edit_that_arrives_while_the_driver_is_leaving_is_applied_before_it_lets_go`
for the half this leaves nothing to answer for.
## 68. Nothing on disk says a run is being watched, so nothing can ask which run is not — OPEN

**Proposal (for the planner who owns the contract): add `onepipeline unwatched
[--session <ID>]` to the Views line with an exit status of its own, and add the
per-watch record it decides from to the shipped surface —
`views::WatcherRecord`, `views::Watch`, `views::WatchStanding`,
`views::Watchers`, `views::WATCHER_SCHEMA_VERSION`, and
`error::EXIT_RUNS_UNWATCHED`.**

**Amendment — ruled: three changes to the rule below, and no change to the
surface.** The manager who owns this workstream ruled on change (1) below, over
the ask seam on 2026-09-12 — the third delivery of a ruling first recorded to the
run's journal at 21:31:14Z on 2026-09-11, the first two of which never reached
the dispatch — and **approved it outright**: a document at a schema this build
has moved past is refreshed and then decided under clauses 1, 3 and 4; exit
statuses, field set and stamp meaning are unchanged; the alternative that keeps
reporting such a document from the launch record is refused, because it is a
guard that refuses the manager's turn after every successful run at every schema
bump. The ruling carried one condition, met and recorded under (1). The entry
stays OPEN as every entry here does until the contract owner carries it into
`docs/contract.md`; the clause itself is no longer a proposal. A settled
`onepipeline start` was found to hand back a run this verb
then reported at exit `6`: the measured run `unwatched-stop-hook-fixes` completed
at 14:10:42Z on 2026-09-11 and ten minutes later `unwatched` printed it —
`unwatched-stop-hook-fixes  DRIVER DEAD  nothing has recorded a watch on it` —
and exited `6`, while `status`, `runs` and `results` each reported it `SETTLED` /
`complete`. **The cause was the upgrade, not the writer.** The summary schema went
`1` → `2` in 0.27.0, the release that added this verb; that run's own `adopt` node
is what moved the host to 0.27.0, and the package landed at 14:10:58Z, sixteen
seconds *after* `node-settled` — so the driver that recorded the settlement was
the 0.26.1 binary, and the document it left was current for its journal and
recorded `graph_complete: true` at `schema_version: 1`. The rule below then read
"a schema this build has moved past" as *decided, reported, with the standing word
from the launch record alone* — which is the `DRIVER DEAD` measured, since a row
built from the launch record carries no node counts — and every run the previous
release had completed was reported the same way until some view happened to
refresh it. `stop` refreshed this one, which is why it then answered `0`. The
journal at closeout carries no timestamp anomaly, no duplicate sequence number
and no record after `node-settled`, and twenty-three driven settlements across
the measured shape — an observer graph mid-turn, a real `adopt`, a lifecycle node
over the real `onevcs` seam — each left a current document: the in-process
writers were never the cause, and none of those three streams is necessary to
reproduce the report.

So (1) **a document at a schema this build has moved past is refreshed, not
reported unread**: it is the previous release's document, and the verb folds it
once through the listing's own reader and rewrites it at this build's schema,
exactly as `runs` does for the same run, then decides it as any other document —
a settled run excluded, a run still recording reported from what its store really
says. Paid once per run per schema bump, and bounded by the runs the asking
session owns rather than by the root. This replaces the rule that reported such a
document unread, which was the measured defect, and keeps that rule's one sound
half: an answer nobody could take must never *silence* a run, and a run still
being driven by the previous release's binary — there is one on the host now —
is decided from its store rather than passed over. **The ruling's condition, and
its observation.** The condition: a document an *older build is maintaining
right now* interleaved with this refresh is to be observed, not assumed — the run
stays decidable on the next read, and neither writer leaves a document the other
cannot read. Observed on 2026-09-12 with the real `v0.26.1` binary built from its
tag, driving a run through the real `start --detach` under a held, heartbeating
dispatch, against this build: the 0.26.1 driver wrote its document at schema 1;
this build's `unwatched` reported the live run at `6` with the listing's word
`ACTIVE` and left the document at schema 2, current; the old driver's next
heartbeat append overwrote it at schema 1, current, from its own in-memory
account — it never reads the document back; `unwatched` again answered `6` and
refreshed again; the old build's own `runs` and `status`, read over this build's
schema-2 document, rendered the run `ACTIVE  NO OBSERVER  0/1 done` at exit 0;
`unwatched` again `6`; the old driver then settled the run and left
`graph_complete: true` at schema 1, current; `unwatched` answered `0` with
nothing on either stream and left it at schema 2; the old build's `runs` over
that rendered `1/1 done  SETTLED`; `unwatched` again `0`. Five reads, five
decisions, and no document either build could not read. Not a journey in the
offline tier, because it needs a previous release's binary that tier does not
carry; the instrument was a temporary journey over the e2e harness, driven once
and not kept. (2) **The engine's
guarantee**: a run this engine drove to settlement leaves a document that
satisfies the exclusion rule by construction, without any reader refreshing it —
the driver's closeout writes the document *after* the last append of every
appender it holds (the engine loop, the observer relay, the lifecycle relay;
observer teardown and an adopted driver included), so handing back at settlement
never leaves a settled run this verb reports. Proven over the measured shape, and
kept although it was not the cause: it is the property the verb's exclusion rule
rests on, and it was held only by inspection before. (3) **The undecidable set
grows one case**: a document that *records* settlement while **behind its
journal** — `stop_recorded` or `graph_complete` true with a stamp that does not
match — is undecidable, named on standard error and blocking nothing, never
reported at `6`, because a stale stamp is no proof of what the document says and
`6` means *proven* unwatched. This is left OPEN, as the entry is.

**Amendment — entry 98.** `--wake-budget`, `--acknowledge` and `--reason` are
entry 98's, which also replaces this entry's exclusion rule for runs driven by
its release — owed until closed rather than until settled — and adds a terms
record beside each lease. The lease itself, its directory and its six conditions
are unchanged, and so is everything below for a caller that passes neither flag
and sets no `ONEPIPELINE_WAKE_BUDGET` over runs that release did not drive.

Entry 58 added the verb a supervisor puts in a wake loop. It did not add a way to
ask whether anybody ran it: `src/watch.rs` said outright that a watch "consumes no
surface and records nothing", so a watched run and an unwatched one were the same
run on disk. The cost is measured and it is the operator's own: *"no matter what I
do with instructions the manager still forgets to arm the watch sometimes and then
things can just be sitting for hours with no activity until I come back to ask
what's going on."* Every fix attempted before this was prose in that host's
instructions, and prose is remembered by the model or it is not. What a record
makes possible is asking the question with a **script**, at the end of every
manager turn, where the harness can refuse to let the turn end.

### The record

One document per live watch, at `watchers/<pid>-<nonce>.json` under the watched
run's own root, beside `channel/` and `dispatches/`. A directory of small records
rather than one document for the reason the dispatch registry is one: any number
of watches may sit on one run at once and they start and end independently. The
name carries a nonce of at least eight hexadecimal characters **unique to the
watch** rather than to the pid, so two concurrent watches cannot overwrite one
another and a reused pid cannot be mistaken for its predecessor by file name.
**Staleness is decided by content, never by a name.** Its fields are in the block
below rather than in prose here, and it is read closed — `deny_unknown_fields`,
with a version the deserializer refuses — exactly as the summary document of entry
56 is. `began_at` is refused there too unless it is the RFC 3339 instant it says it
is: nothing reads it back, but it is a field of a document some other process on
this host wrote, and one carrying something else is a record this build did not
write.

**A record is a live watch when every one of six conditions holds**, and is not
one otherwise: it parses at a version this build reads; its `run_id` is the run
whose directory it sits in; its `host` is this host; its `pid` may be live by
`sys::process_may_be_live`'s own reading; that process is **not a terminated one
awaiting its parent**; and a start token read now matches the recorded one, under
which an empty recorded token never matches.

**The fifth condition is not redundant, and this is measured rather than argued.**
A process that has exited and whose parent has not reaped it answers `kill(pid,
0)` successfully, and its `/proc/<pid>/stat` still carries the **same** start ticks
the token was read from — only the state field changes, to `Z`. Driven on the host
this was written for on 2026-09-09: `state field: Z | start ticks: 176110055 |
kill(pid,0) succeeded`. So the other two readings alone count a dead watcher as
watching, and they do it in exactly the case that matters most: a watch killed by a
parent that then goes on running is a zombie until that parent reaps it or dies.
`sys::process_terminated_awaiting_parent` reads the state and treats that as gone.

**No heartbeat, no expiry, and no cleanup step stands between a watcher dying and
its run reading unwatched.** Removing the record on a clean exit is permitted and
is never relied upon, because the deaths that matter here have no clean exit —
killed, crashed, out of memory, terminal closed. A writer arming a watch also
removes the records it has itself **proved the process of is gone**, so a
long-watched run does not accumulate them without bound, and it removes nothing
else. The reading side removes nothing at all, exactly as everything in `views`
reads.

**Reporting and removing are two different bars, and that is the load-bearing half
of the sweep.** What is *reported* takes the inversion above: every unknown
resolves toward unwatched, because being wrong there costs one re-armed watch.
Removal cannot take the same rule, because it is the one act on this path that
cannot be taken back — it needs evidence the process is **gone**, never merely the
absence of evidence that it is there. So a start token that was read and
*disagrees* with the record is a removal (the pid has been handed on), while a
token this host would not give, or a record that carries none, is not: such a
watch is reported as unwatched and its record is left exactly where it is. Folding
those two into one answer is this verb's own failure inverted — one failed reading
of a live watcher's start would erase its record for ever, its supervisor would
read the run unwatched and arm a second watch, and a hook refusing to end a turn on
that reading would be refusing over a run that was never unwatched at all. It is
the same asymmetry this repository already states twice: *not answered* is not *not
released* for a release probe, and a landing decided by comparison may never answer
`yes` because it is a comparison rather than a record. A record naming another host
or another run is not removed either, on the older half of the same rule: it is not
proved dead, merely not ours to judge — and one this build could not read at all is
not judged and never reaches the question.

**The asymmetry is inverted here, deliberately, and it is the load-bearing
decision.** `sys::process_may_be_live` resolves every unknown toward "still
working", because for a *driver* the worse error is reporting live work as dead —
`views::DriverLiveness` is built on that. For a *watch* the worse error is the
other one: a run reported watched while nothing is watching it is precisely the
silence this exists to end, and it costs hours, where the opposite error costs one
re-armed watch. So a record this build cannot read is not a live watch, and a host
that will not report a start token leaves records that are never live watches —
every run on such a host reads unwatched, which is the honest answer rather than a
defect and is the same rule `StartToken::matches` already applies to the ownership
lock and the launch record.

### The verb

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] this rule list *is*
the verb's one source, by the ruling that dispatched it: `src/unwatched.rs` restates none of
it and points here, and `tests/e2e/unwatched.rs` holds every clause below by driving the
compiled binary — the exclusion, the engine's guarantee, each undecidable state and its
standard-error reason, the reported set and its four standing words, and the mixed root's
status — so a clause the code stops honouring fails `just check` rather than drifting. The
JSON block at the end of this entry is the part `tests/contract.rs` reconciles against the
types; a generated rendering of the prose would put the rule in two places, which is the
duplication this rule is about. -->
`onepipeline unwatched [--session <ID>]`, written for a **hook** rather than for a
person.

- **Session.** `--session <ID>` when given, otherwise `ONEPIPELINE_LAUNCHER_SESSION`.
  Taken explicitly as well as from the environment because its consumer is a hook
  handed the session it must ask about on standard input, while the environment it
  runs in carries somebody else's. A session that resolves to nothing — no option,
  and none in the environment — is a question the verb cannot ask and is refused
  with the ordinary `2` rather than answered as owning nothing; a blank `--session
  ""` is that same refusal rather than a fall-through to the environment.
- **Runs root.** `$ONEPIPELINE_RUNS_DIR`, else `runs`, as every other verb resolves
  it. A root that does not exist holds no runs and is not an error; one that exists
  and cannot be read as a whole is the refusal above.
- **Ownership is a positive claim.** A run root whose launch record is absent or
  unreadable, and one naming no session, belongs to nobody and is passed over in
  silence. The host this was written for holds seventy run roots with no launch
  record at all, and a verb that ran at the end of every turn and named them would
  be noise on every turn.
- **Stopped and settled are read from the run's summary document and nothing
  else.** A run is **excluded** when that document is readable at a version this
  build reads, its `run_id` is the run, its `journal_len` and `journal_mtime_ms`
  equal the journal's length and modification time as they stand now, and either
  `stop_recorded` or `graph_complete` is true. The stamp is required **only for
  exclusion**, and that asymmetry is the whole freshness rule: a run that has
  stopped writing has a current document, so requiring the stamp costs a settled
  run nothing — while a document behind its journal is what a run *still
  recording* looks like, and treating that as proof of settlement is how the one
  run this verb exists to find would be dropped.
- **The engine's guarantee (this change).** A run this engine drove to settlement
  — the graph converged, or a stop was recorded — leaves a document that satisfies
  the exclusion rule above **by construction**, without any reader having to
  refresh it. The driver's closeout writes the document *after* the last append of
  every appender it holds — the engine loop's, the observer relay's, and the
  lifecycle relay's, observer teardown and an adopted driver included — so
  `onepipeline start` handing back at settlement never leaves a settled run this
  verb reports. An adopted driver inherits the same guarantee.
- **A run whose settlement cannot be decided at all** — no document, one that
  cannot be read, one at a schema version **ahead** of this build, one that is
  another run's, or (**this change**) one that **records settlement but is behind
  its journal** — is **not reported**. It is named on standard error with that
  reason and changes no exit status: such a run is most often an old settled run
  whose document is gone, and blocking on it would never clear by watching it. The
  last case is the new one and it is not the same as the exclusion above: a
  document with `stop_recorded` or `graph_complete` true whose stamp does **not**
  match the journal proves nothing it says — a stale stamp is proof in neither
  direction, and `6` means *proven* unwatched — so it is named `its settlement
  cannot be decided: its document records that it settled but is behind its
  journal` and blocks nothing. A document behind its journal recording **no**
  settlement is the opposite case and stays **reported**, because that is exactly
  what a run still recording looks like.
- **A document at a schema version this build has moved *past* is refreshed
  (this change), and then decided as any other.** Such a document is the previous
  release's — every run that release settled carries one, current for its journal,
  until something refreshes it — and nothing in it may be read as this build's
  `stop_recorded` or `graph_complete`. So the verb folds the run once through the
  listing's own reader, `views::RunSummary::of`, which rewrites the document at
  this build's schema, and decides the refreshed document under the rules above:
  a settled run is excluded, a run still recording is reported with the standing
  word its own record gives it, and the document left behind is current, so the
  next question costs nothing again — and a store that reader cannot read is
  decided exactly as `runs` decides it, since the two are one reader. Before this change such
  a document was reported unread, with the standing word taken from the launch
  record alone: that reported every run the previous release completed at `6` on
  the first turn after an upgrade, which is the measured defect. A version *ahead*
  of this build stays undecidable: it was written by a build that knows things
  this one does not, and this one has no reading of it at all.
- **Reported** when the launch record names the resolved session, the run is not
  excluded, its settlement was decidable, and no record in its `watchers/`
  directory is a live watch. One line per reported run on standard output, naming
  the run, the standing word `runs` gives it, why nothing is watching it, and the
  command that watches it, ordered by run id as a listing orders its rows.
  Everything unresolved goes on standard error, never on standard output, and
  nothing at all is written on either stream when there is nothing to say.
- **The standing word is the listing's own**, reached rather than reimplemented —
  `views`' `Standing::of_row`, which is what `runs` prints for the same run. A run
  whose document says its graph is complete or its stop was recorded is either
  excluded (its stamp is current) or **undecidable** (its stamp is stale, **this
  change**), so a stale document recording settlement never reaches the reported
  line at all. Before this change such a stale-stamped document was reported
  `SETTLED`; under the amended rule it is named on standard error instead. The
  words a reported run carries are `runs`' own: `ACTIVE`, `PARKED`, `DRIVER DEAD`
  or `UNDRIVEN`, and — since entry 103 — `ENDED failed`, `ENDED unfinished`,
  `ENDED stopped` or `PAUSED` for a run nothing drives that ended or is paused on a
  decision.
- **Exit statuses.** `0` when no run is reported, and `EXIT_RUNS_UNWATCHED` when at
  least one is — a status of its own rather than the refused `2`, because a caller
  has to tell "runs are unwatched" from "this verb could not answer". Its value is
  `6`, the same number `EXIT_NODE_SETTLED` carries on `watch`: these codes are a
  per-verb protocol — `4`, `5` and `6` are `watch`'s returns and no other verb
  spells any of them — so the pair is one number with two meanings on two commands
  rather than one meaning overloaded. **A read error never promotes or demotes the
  status**: a root holding both a reported run and an owned run nothing could be
  decided about answers `6` and names both, each on its own stream.
- **Cost.** Discovery is proportional to the number of run roots, because ownership
  lives in each run's own launch record and reading those is the only way to find
  the owned ones — nothing else about a root is opened to decide it. Everything
  after discovery is proportional to the runs the resolved session owns, and **no
  run's merged event store is read on this path**, including for a run whose
  summary document is absent or stale — with the one exception above (**this
  change**): a document at a schema this build has moved past is folded once, and
  the document that fold leaves is current, so it is a cost paid once per owned
  run per schema bump and never again. That is the rule entry 56 states for a
  listing, held here by a verb that runs at the end of every turn.
<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

```json
{
  "schema_version": 1,
  "fields": [
    "schema_version",
    "run_id",
    "pid",
    "host",
    "started",
    "began_at"
  ],
  "standings": [
    "watching",
    "its record names another run",
    "its record names another host",
    "its process is gone",
    "its process ended and is waiting to be reaped",
    "its pid is not the process that recorded it",
    "nothing can say whether it is the process that recorded it"
  ],
  "record_name": "<pid>-<nonce>.json",
  "record_directory": "watchers",
  "nonce_hex_at_least": 8,
  "options": ["session", "wake-budget", "acknowledge", "acknowledge-flow", "reason"],
  "exit_reported": 6,
  "exit_none_reported": 0,
  "exit_refused": 2
}
```

`watch` is otherwise untouched: no flag, no line, no record and no exit status of
it changed, and `tests/e2e/watch.rs` holds every one of its five returns where it
was. What is new there is one write, made after every refusal that verb can give
and removed when it returns.

`tests/e2e/unwatched.rs` drives all of it through the compiled binary: a session
owning no run and a runs root that is not there answered in silence; an unsettled
run named with its standing word; a live watch holding a run off the list and the
same run reported once that watch returns; a watch killed and **left unreaped**
read as gone on the very next invocation, with nothing having cleaned up and no
interval having elapsed; five records that are not live watches, each refused for
its own reason; three concurrent watches recorded apart, holding the run watched
until the last of them ends; a settled run never reported, and the same run — its
document still recording that settlement — named on standard error rather than
reported once its stamp falls behind its journal (**this change**), while a
document recording **no** settlement and behind its journal *is* reported; a run
this engine drove to settlement leaving a document current for its journal so it
is excluded without any view refreshing it, proven for an attached driver and an
adopted one (**this change**); the five undecidable documents named
on standard error and changing no status; a run whose only watcher record cannot be
read reported all the same; the superseded-schema document refreshed and decided
from the run (**this change**) — a settled run excluded and its document left at
this build's schema and current, and a run still recording reported with the word
its store gives it, beside an undecidable run named on standard error — and the
measured report reproduced over the measured shape, a run the previous
release settled asked about with no view between (**this change**); roots
belonging to nobody passed over; the option
deciding against an environment naming another session, both ways round; both
refusals; and — over four hundred run roots holding a gibibyte of journals, and
then ten — the bound this verb has to meet to be asked at the end of every turn,
with the kernel asked what the process opened.

## 69. A change request the worker opened as a draft was published beside, never finished — OPEN

**Proposal (for the planner who owns the contract): state the closeout in
order — steps, then the session's own change request read, then the drafting
dispatch, then the description written onto a change request the session
already holds, then one publication that lifts and lands — and with it the
composed drafting task's sections, the `draft` node field, and the two
environment names every dispatch carries.**

The approved contract's pr-author paragraph said the drafting dispatch runs
"before the change request is opened", and the code took that literally: the
drafter saw the task and the diff, its body was handed to `publish`, and a
publication that *adopted* a change request the branch already had — a draft the
worker opened with `onevcs publish --draft`, or the change request an earlier
attempt of the node opened — wrote that body nowhere, because `onevcs` writes a
body only where it opens the change request. Nothing could edit one afterwards,
and a second plan node could not be used because the first's description was
already written by the time the second ran. The concrete case is a change whose
right proof is a demonstration change request stacked on it — the comment a
workflow posts, linked from the description — which only the worker knows to
make and only after the change exists. The first attempt at that change was
landed by hand with a `## Why` that read "the branch's commit message does not
state the broader motivation", which is what a drafter with no evidence produces.

**The closeout, in order.** The rule is about the **branch** and not about who
opened the change request: wherever `onevcs::session_change` answers an open
change request from the session's branch into its base at closeout, the closeout
takes this path, and a session with none takes the path it always took.

1. The steps run and settle exactly as before. Nothing moves before verification.
2. The session's own change request is read — `onevcs change show`, never an
   open — before anything is drafted. A host that could not be asked has not
   said the session holds nothing: that is said on standard error and the
   closeout publishes as it always has.
3. The drafting dispatch runs when the launch named a `--pr-author-graph` and the
   node carries no `body`, in the node's own worktree, with the composed task
   below.
4. Where it drafted a body and the session holds a change request, the body is
   written onto that change request — `onevcs change describe`, under the
   node's own `title` on every write, so the change request carries the plan's
   subject whatever the worker opened it under — and `change-described` reaches
   the run's journal through the session follow. Where it drafted none,
   `body-not-drafted` is recorded exactly as before and the description stays
   as the worker left it. A write the host refused is said on the settlement
   beside the publication's own words, as a drafting failure is.
5. One publication — `onevcs publish` with no body where the session holds the
   change request, and with the drafted body where it opens one — under the
   release reason `release::draft_reason` composes, or `DraftReason::Held`
   where the node says `draft: true`, or none. With none, `onevcs`'s draft
   lifecycle (entry 100) decides — the closeout lifts nothing itself: the
   adopted draft is watched until its checks settle and then lifted
   (`draft-lifted`) and landed under the resolved policy, or kept as a draft for
   its user's review; the node settles on the publication's own words —
   `merged`, `queued`, `change-open`, `change-review-draft`, or a named failure —
   with the same routing and retry budget every publication has. Its settlement
   detail says, in one sentence, that the worker opened the change request as a
   draft — or that an earlier publication of the branch left it as one, or open,
   which the session's own stream tells apart: a worker's draft records
   `change-drafted` there before the closeout — that the closeout wrote the
   drafted description onto it, and what the publication answered for it:
   lifted, lifted and merged, kept as a draft for its user's review, or left as
   the draft the plan asked for — which is what tells such a node from one that
   published afresh in `results` and `status`; the outcome word is deliberately
   the same.

**The composed drafting task.** One composition, sections in this order, every
heading a `##` so it sits beside the headings the rendered task already carries:
the opening sentence, byte for byte what it has always been; the node's rendered
task; a `## Change request` section **only where the session holds one** — the
URL, one line saying whether the worker holds it as a draft, and the description
verbatim under `### Description as the worker left it`, or one line saying the
worker left none; and, **always**, a `## Worker transcript` section naming
`onepipeline transcript <RUN> <NODE>` with this run's and this node's ids, saying
it renders every tool call the worker made and what each returned, that
`ONEPIPELINE_RUN_ID` and `ONEPIPELINE_RUNS_DIR` in the dispatch's environment are
what that command reads, and that the drafter may read it to find evidence the
worker produced. The literals are each a constant on a line of its own beside
`DRAFTING_TASK`. They were that because the consumer host read them out of this
binary to hold an out-of-band drafter of its own to the same prompt — an
arrangement **retired by entry 88**, which makes the out-of-band drafter this
crate's own: nothing outside it reads a literal of the drafting task any more,
and they stay constants because the block below is held to them.

**The `draft` node field.** `draft: bool` on a lifecycle node — `onepipeline.draft`
in a task's metadata — default `false`, omitted when false: the change request
this node publishes is left as a draft at closeout for a person to lift, opened
as one where the session holds none and held as one where the worker opened it.
The node settles `done` with outcome `change-draft` and no landing, and its
dependents proceed; it is **not** `complete-but-draft`, because nothing in the
run will ever lift it — that status is for a draft a release arrives to lift, and
it holds the run. Where the node also awaits a release, the release reason wins
and the node settles `complete-but-draft` as before. Refused by the loader,
before anything dispatches, on a node whose resolved publication opens no change
request, because there is no change request for it to be a draft of. A
`consumes` is not refused there: a `fast` `local-direct` node awaiting a release
is held unlanded as `complete-but-held` instead (entry 141).
Reserved in the schema's metadata-key list and readable at every schema version
this build reads, refused by its own name below the version that adds it,
exactly as `body` is.

**The dispatch environment.** Every dispatch of a lifecycle node's agent steps,
first and later, and its drafting dispatch, carries `ONEVCS_SESSION` naming the
session token whose worktree the dispatch runs in — the executor that opened the
session is what remembers which one, since `WorkspaceSpec::Path` is a directory
and the contract fixes it as one — and a direct node's dispatch carries none.
Every dispatch of every node carries `ONEPIPELINE_RUNS_DIR`, the absolute runs
root this run reads and writes, beside `ONEPIPELINE_RUN_ID`; the observer graph
already got both.

**One consequence stated rather than hidden.** A retry that continues a
preserved branch whose earlier attempt opened a change request reaches the new
path too: its closeout now rewrites the description from the final tree, where
before the re-drafted body was silently ignored for an adopted change request.
That is the description following the diff, and it is intended; the drafter sees
the previous description in its task and keeps what is still true.

**The block below is the source.** `tests/contract.rs` parses it out of this
file and holds the field to the plan schema and the contract's own key list, and
`src/lifecycle.rs` holds the section literals and the environment names to the
constants this build composes with.

```json
{
  "node_fields": ["draft"],
  "environment": ["ONEVCS_SESSION", "ONEPIPELINE_RUNS_DIR"],
  "drafting_task": {
    "opening": "Read this branch's diff and write the change request's body, following the repository's own template. The task this branch delivered:",
    "change_request_heading": "## Change request",
    "held_as_draft_line": "Held as a draft by the worker:",
    "description_heading": "### Description as the worker left it",
    "no_description": "(the worker left no description)",
    "worker_transcript_heading": "## Worker transcript"
  }
}
```

Driven end to end, against the real linked `onevcs` over a doubled `gh`, by
`lifecycle::the_closeout_finishes_a_change_request_the_worker_opened_as_a_draft`
— one change request and never a second, the description and title the host
carries afterwards, the lift, the composed task's sections in order, the three
session records in the journal, and the settlement's word and detail; by
`lifecycle::a_node_declared_draft_leaves_its_change_request_as_a_draft_and_settles_done`,
both ways a draft comes to be left, with a dependent that runs; by
`adoption::a_fast_node_whose_release_is_not_out_settles_complete_but_draft_and_nothing_merges_it`,
where the release reason wins over the field; by
`lifecycle::a_retry_on_a_branch_whose_change_request_is_open_rewrites_its_description`,
the stated consequence; by
`lifecycle::a_description_the_host_refuses_leaves_the_worker_s_and_says_so_on_the_settlement`,
the one refusal between the draft and the publication; by
`adoption::a_release_that_arrives_puts_a_worker_back_on_the_same_branch_and_lifts_the_draft`,
a draft an earlier publication left, named as such; by
`lifecycle::a_dispatch_that_failed_after_drafting_a_change_settles_carrying_that_change`
and
`lifecycle::a_later_step_that_failed_after_an_earlier_one_drafted_settles_carrying_that_change`,
a settlement without a publication naming where the work is; by
`lifecycle::every_dispatch_in_a_session_names_its_session_and_every_dispatch_names_the_runs_root`,
the environment read out of each dispatch's own turn record and the transcript
verb run on those two variables alone from elsewhere; by
`destination::a_draft_on_a_repository_that_opens_no_change_request_is_refused_before_any_dispatch`
and the `earlydraft` case of `plan::`'s refusals, the loader; and by
`store::a_project_reads_as_the_plan_document_of_the_same_content`, the metadata
round-trip.

## 70. A note a dispatch read is destroyed by a re-dispatch nobody issued, and the record cannot say who was shown it — OPEN

**Proposal (for the planner who owns the contract): compose an engine-initiated
re-dispatch of a node — the continuation on a preserved branch the
publication-failure paragraph decides — with every manager note a conversation
of the dispatch it replaces read, and with every note carried to it, rendered
under a `## Manager notes` section that carries the amendment's precedence
sentence; let the planner's own carried note survive that same continuation,
above the diagnosis, amending the sentence *"The planner's own note is not
carried again: a note carries exactly one dispatch and the attempt that just ran
was it"*; have `node-dispatched` carry two optional payload keys,
`notes_carried` and `notes_spent`, each omitted when empty; have the
`note-delivered` operation carry two optional fields, `shown_to` — the parties
the conversation had **already** shown the note to when it acknowledged it — and
`routed_to` — the parties it said it **will** present it to — each omitted where
empty; and add one kind to the closed set, `note-shown`, written for each routed
presentation when the relayed stream shows it happening.**

Entry 60 made the manager's note one op and ruled that reaching the running turn
and being composed into the node's next dispatch are mutually exclusive: `persist`
carries forward only what no turn took, and `amend` is the lever for a ruling that
must survive a re-dispatch. That ruling was written about a re-dispatch a
**manager** issues — a `requeue`, a `retry` — where the manager composing the new
dispatch has `amend` in hand. It was silent about the re-dispatch the **engine**
issues on its own: a lifecycle node whose publication failed preserving its branch
is dispatched again, on that branch, with a task recomposed from the plan and the
diagnosis. Nobody asked for that dispatch, and nothing the manager could have done
would have put the note into it.

**The cost is measured, and it inverted the note's durability.** A manager ruled
a judged-lint tier a toolchain failure and told a node to stop spending turns
re-running it. The note reopened the worker's turn — disposition `worker`, which
reads as success — and the worker complied. The node's publication then failed
`checks-failed`; the engine continued it on its branch; the second conversation's
task was the plan's prose plus the diagnosis, and the judge of that conversation
failed the node for exactly its compliance: *"the assistant never reran that tier,
so its clean final-tree claim is unsupported."* The evidence was per-side harness
history the run's journal does not keep: the note's text was in every judge
prompt of the first dispatch and in neither prompt of the second. Composed with
entry 60's biconditional, **a note that lands is destroyed and a note that misses
is carried**, and the receipt for the one that landed named the party that read
it.

A second half of the same incident class is on the producer's side and is adopted
here rather than proposed: `oneagentgraph` 0.3.16 stamps an `origin` on the turn
payloads this crate relays, so a reader of the merged stream can tell a turn
carrying a manager's delivered note from one the simulated supervisor improvised —
which is what let a monitor cancel a live dispatch on a stop order nobody issued.
That field is that library's to declare; this crate relays the payload untouched,
delivers its notes through `oneagentgraph::control::note`, which is the path that
release stamps as `delivered`, and holds the field against the linked library in
`src/agentgraph.rs`. Nothing about it is restated here.

**What this crate does.**

1. **The engine's own continuation carries what the conversation it replaces
   read.** When `lifecycle::execute` dispatches a node again after a preserving
   publication failure, it reads off the run's journal what stands for the node
   — the notes the last `node-dispatched` was composed with, plus every
   `note-delivered` since whose disposition says a party took it, plus every one
   whose disposition is `carried` and is therefore owed to this very dispatch —
   and composes all of it into the recomposed task under `## Manager notes`. The
   section opens with the amendment's precedence sentence, because that is the
   authority the note had in the conversation it reached: the ruling above was
   issued *against* the task's operational notes. Each entry names the addressee,
   what the conversation it was first delivered into did with it, the text, and
   the criterion where it bound one, which the section says is part of the bar.
   The task is the first message of the transcript the judge is handed, so the
   ruling the worker obeyed reaches the party that rules on the worker. The
   planner's own carried note survives the continuation too, above the
   diagnosis, and it is the **launched** node's that is kept, so a third attempt
   carries one diagnosis rather than a stack of them.

2. **The record names what a dispatch was composed with, and what it spent.** A
   `node-dispatched` the engine's continuation emits carries `notes_carried`: the
   notes above, each as the `note-delivered` operation recorded it, stamped
   `shown_to` both parties because a task reaches both. A `node-dispatched` the
   plan or a manager caused — the first dispatch of a node, a `requeue`, a
   `retry`'s replacement — carries `notes_spent`: every note a conversation of
   the node's last dispatch read that this dispatch was composed without, and,
   for a replacement, everything that stood for the node it supersedes — what
   its last dispatch was composed with and everything delivered since. Both
   are omitted when empty, so a dispatch composed with no note and spending none
   reads exactly as it did before the keys existed. A record of either that this
   build cannot read as a list of notes is **refused by name** rather than read
   past, on both threads that fold it: a continuation composed without the notes
   it could not read would be the silent loss this entry exists to end, so that
   node settles `infrastructure-failure` saying which record and what to do, and
   the reconcile loop's pass ends on the same sentence.

3. **A manager-initiated re-dispatch keeps entry 60's ruling.** A `requeue` and a
   `retry` compose from the plan and the manager's own `amend` or task, as they
   did; what changes is only that the dispatch says so, under `notes_spent`, so a
   manager reading the node's history can tell a ruling that survived from one
   that has to be re-issued rather than believing a receipt that reads `worker`.
   `tests/note/main.rs`'s
   `a_note_a_running_turn_took_is_not_carried_to_that_nodes_next_dispatch` holds
   both halves for a `requeue`: the requeued dispatch is composed without the
   note and its record names it spent; and
   `a_retry_replacement_spends_the_notes_the_node_it_supersedes_read_and_says_so`
   holds them for a `retry`.

4. **The record tells a presentation that happened from a routing that is
   intended.** A `note-delivered` is written when the conversation acknowledges
   the note, and the linked `onejudge` acknowledges a worker's reopened turn
   *before* that turn opens — so a record that said the worker, let alone the
   judge, had been shown the note would be a receipt written at submission and
   read afterwards as a receipt for arrival, which is the defect class this
   whole entry exists to end. `shown_to` therefore carries only what is confirmed
   at that instant: the supervisor, for a decision re-taken or completed with the
   note in hand, both of which the engine settles after the decision was taken;
   nobody, for a worker turn reopened to carry it, a queued note, or a carried
   one. `routed_to` carries what the conversation said it will do next — the
   worker and then the judge for a reopened worker turn, the worker for a
   re-taken decision, whichever opens next and then the other for a queued note.
   Each routed presentation is then its own **`note-shown`**, labelled with the
   node and carrying `party`, the `turn` that opened, and the note, written by
   the reconcile loop when the relayed stream shows it: a worker turn the
   producer stamps `origin: delivered` — the release adopted above stamps
   exactly the turn that opened on a note — and a supervisor turn opening under
   that reply's number or after it, which the judge takes with every delivered
   note in hand. A note composed into a dispatch's task is watched the same way,
   presented by the opening turn as the task and by the first supervisor turn.
   The watch is per in-flight dispatch and dies with it, so a conversation
   cancelled or failed between the two presentations leaves the first recorded,
   the second unrecorded, and no claim anywhere that the second party saw
   anything. A turn that opened before the note was offered is never read as its
   presentation, whatever order the loop meets the records in. A worker turn is
   a **particular** note's presentation only where its opening instruction
   carries that note's text: the producer's stamp says the turn opened on *a*
   note, and two notes in one envelope are acknowledged a turn apart and reach
   the record at one instant, so the stamp alone put the second on the first's
   turn. An instruction the payload bound cut short of the text confirms
   nothing. Each `note-shown` names its **evidence** — `delivered-origin`,
   `opening-task`, `instruction-text`, or `answering-turn` — so a reader knows
   whether the producer said so or this crate read it off the words. The block below is what
   `tests/contract.rs` holds `note::Reached::shown_at_delivery` and `routed_to`
   to, and what `note`'s own tests hold the evidence spellings to.

5. **A note recorded `carried` is watched for a presentation the seam could
   not predict.** Measured, on this very node: a correction was recorded
   `reached: carried` at 02:58:53Z, the manager believed the record and told
   their operator it had not arrived, and at 03:17:55Z the dispatch emitted
   `turn-interrupted delivered=true` and the correction's text opened the
   worker's turn 2 — a presentation made by a lever outside the note seam (an
   `interrupt` issued by hand) inside the same dispatch, with no receipt
   anywhere. Reproduced here, the mechanism is the producer's own: the linked
   `oneagentgraph` waits **30 seconds** for the conversation's acknowledgement,
   and a note offered into a live worker turn is acknowledged only when that
   turn ends — so a turn longer than that answers *"did not take the note
   within 30 seconds"*, this crate records `carried`, and the interrupt the seam
   already issued delivers the note when the turn does end. That is the
   producer's to rule on and is not restated as a defect of this record; what
   this record owes is to say what then happened. The seam routed nothing, so `routed_to` is empty and honest; but
   the dispatch's watch now holds a carried note too, and a worker turn whose
   opening **instruction carries the note's whole text** — not one cut short of
   it by the payload bound — is recorded as the worker's presentation with
   evidence `instruction-text`, and the supervisor's answering turn as the
   judge's. Text is weaker evidence than the producer's stamp, which is why it
   is named as such on the record and used only where the stamp cannot exist:
   nothing routed the note, so nothing could stamp it. A note carried to the
   node's **next** dispatch is watched the same way there, as composed into that
   dispatch's task — its opening turn and first supervisor turn record it — so a
   carried note's record is not the last word on it whichever conversation ends
   up reading it. What this cannot see is stated: a presentation made by a lever
   this engine did not pull and that does not put the text into a turn's opening
   instruction whole leaves no evidence in the stream, and is recorded nowhere.

The window this leaves is stated rather than hidden: a lifecycle node's **steps**
within one attempt are composed together, so a note delivered into step one's
conversation is not composed into step two's task of the same attempt — it is
carried to the *next attempt* of the node, as it is for a single-step node. And a
boundary retry of a dispatch that produced nothing is composed exactly as the
attempt before it: no conversation of it read anything, and it carries nothing.

`tests/note/main.rs` drives the whole of it against the real `oneagentgraph` and
a real two-party conversation: a note delivered into a live worker turn read back
off the stream as a `delivered` turn, beside the supervisor's own `supervisor`
turns and the opening `task`; a lifecycle node whose publication the host rejects
dispatched again by the engine with that note in its second conversation's
opening task and in its judge's hands, and the record naming it carried; the
requeue and the retry above, spending it by name; a dispatch a note was carried
to composing it as context and spending nothing; `shown_to` and `routed_to`
under every disposition a journey can reach — `worker`, `supervisor`,
`judged-with`, and `carried` — with `queued` held by the unit table alone, for
the reason `note::Reached` states over that variant; a note delivered into a
live worker turn recorded as shown to the worker by that turn and to the judge
by the turn that answered it, in that order; and a conversation **interrupted
between the two** — the worker's reopened turn held and the dispatch cancelled
and reaped — leaving the worker's presentation recorded and the judge's
unrecorded, with no `note-shown` and no `shown_to` claiming otherwise; a note
recorded `carried` while the dispatch was live whose text the supervising side
then read into the worker's next turn, recorded as shown to the worker from the
instruction's text and to the judge from the answering turn; and a note carried
to a node's next dispatch recorded as shown by that dispatch's opening turn;
and two notes in one envelope, opening two turns, each recorded on its own turn
and neither given a judge's receipt when the dispatch is reaped before one.

```json
{
  "node_dispatched_keys": ["notes_carried", "notes_spent"],
  "note_delivered_fields": ["shown_to", "routed_to"],
  "event_kinds": ["note-shown"],
  "note_shown_evidence": ["delivered-origin", "opening-task", "instruction-text", "answering-turn"],
  "heading": "## Manager notes",
  "shown_at_delivery": {
    "queued": [],
    "worker": [],
    "supervisor": ["supervisor"],
    "judged-with": ["supervisor"],
    "carried": []
  },
  "routed_to": {
    "queued": ["worker", "supervisor"],
    "worker": ["worker", "supervisor"],
    "supervisor": ["worker"],
    "judged-with": [],
    "carried": []
  }
}
```

## 71. The write-back's copy is bounded by a fixed minute, which a plan outgrows — OPEN

**Proposal (for the planner who owns the contract): bound the settlement
write-back's `project copy` by the sixty-second floor every other store command
keeps **plus a per-item budget multiplied by the number of items it projects**,
and make the per-item figure a launch-level setting named by
`--writeback-item-budget`, `ONEPIPELINE_WRITEBACK_ITEM_BUDGET`, and a
`writeback_item_budget` key at launch-config schema 5, with the shipped default
of twelve seconds per item beneath all three.**

The contract's write-back is best-effort and off the reconcile loop, so a run
settles identically whether or not its projection landed, and what keeps the
board in step with a run is only the worker that projects it. That worker bounds
every store command it spawns with one constant — sixty seconds of wall clock,
after which the child is killed and the projection is reported as
`<command> exceeded 60 seconds`. It is a liveness backstop for an unreachable
store, and it is the right shape for two of the three commands: the project is one
item however large the plan, and a page of its tasks is one page. The copy is
not. It writes one item per node of the plan, so its duration is linear in plan
size, and a fixed bound is one that plans outgrow.

Measured: `root-causes-539-fixes` settled 18/18 with every node landed, and its
settlement never reached the board. Its own surface read *reason: project-copy
exceeded 60 seconds*; the run held 34 items. Write-back being off the reconcile
loop is what made this invisible — the run was green, and the only signal was
one line on a detached driver's stderr that nobody opens. A green run already
proves nothing about the board, and a fixed minute is the mechanism that makes
that true more often as plans grow.

What this crate does today is the block below, and the block is the source. The
copy's deadline is `floor + budget × items`, where the item count is the number
of lineages the copy carries — the same list the `Unprojected` surface names as
`items:` when the copy fails. It was `max(floor, budget × items)` until a
seven-item copy onto the `plans` board measured 71 to 72 seconds against the 70
that allowed it (#521): every copy also spends the fixed round trips a read does,
so the floor is added under the per-item figure rather than traded against it,
and the shipped default moved from ten seconds per item to **twelve**, which lands
a copy at the measured 10.2 seconds per item with at least a sixth to spare at any
size. The floor stays sixty seconds, stays the whole deadline for the project read
and each item read, and stays what it was: a liveness backstop rather than a
latency target. The
store is linked, so a call that outlasts its deadline is **cancelled** rather than a
child killed: its future is dropped where it waits, and the engine that drove it —
with any plugin process it started — is dropped before the attempt is recorded, so
no write the cancelled copy started lands after the record says it was refused. The
refusal names the seconds the copy was allowed, the floor, the item count and the
per-item budget it was computed from. Since entry 73's targeted update, a copy is made only to
create added items, and each targeted update of an existing item is bounded the same way as a
write of one item — `floor + budget × 1`, refused as `task-update exceeded …` in the same
words — so the line on the driver's stderr and the
surface built from it read as the arithmetic they are. Nothing else about how the
failure is reported changes.

The budget is nameable three ways, in the order entry 41 states and for the same
reason: the flag, then the environment variable, then the launch config field,
then the shipped default. It is resolved at launch and retained in the launch
record beside the pacemaker interval. `adopt --writeback-item-budget SECONDS`
replaces it under the ownership lock before the new driver projects anything,
including before a detached driver is spawned. An adoption naming no budget
keeps the recorded value and ignores the environment. The additive SDK entry point
`verbs::adopt_with_writeback_item_budget(paths, how, budget)` accepts an optional
whole-second budget; `verbs::adopt` and `verbs::Adopt` keep their existing shapes.
A record written before
the field existed reads and resolves to the default. The value is a positive whole
number of seconds. **Zero is refused wherever it is read** — flag, variable, or
config key — by the spelling that carried it, because zero is no budget at all:
multiplied through, it leaves the floor as the whole deadline for every plan
however large, which is the outgrown minute this setting exists to end, so a
launch that wrote it asked for something it would not get; it never falls
through to the rung below. `writeback_item_budget` is
a launch-config key versions 1 to 4 never had, so the version this build writes
moves to **5**, the versions it reads keep 4, 3, 2 and 1, and a document
declaring an earlier one while carrying the key is refused **by that field's
name** — exactly as a version-3 document carrying `envelope_reviewer` is. A key
present and blank is refused by name too, as the two hook keys are: it arrives
with this version, so no config on disk carries one. The setting arrives with a
**minor** version bump, cut by `release-plz` from the `feat` commit that
introduces it, exactly as entries 41 and 45 did.

`tests/contract.rs` parses the block out of this file and holds it against the
types: the flag must be one `start` takes, the config key must parse at the
version stated and at no earlier one this build reads, the environment name must
be the constant the engine reads, the precedence must be the order the driver
resolves, and the default and the floor must be the constants the code carries.
`tests/e2e/writeback_budget.rs` reads the three spellings out of the same block
and drives them against the compiled binary and a real store served through
`crates/testfakes`' `scripted-source`, which holds the copy's writes: a copy held
past the floor that still lands because the item count lifted its deadline above
it, a seven-item copy held at eleven seconds per item that lands inside the floor
plus seven items of the shipped budget, a copy held past what a deliberately tiny
budget allows — which adds one second to the floor — cancelled and reported with
the computed budget, the item count and the floor in the refusal, and nothing it held landing on the board afterwards, and the
precedence between the three spellings observable on the launch record an `adopt`
replays.

```json
{
  "sdk_verbs": ["adopt_with_writeback_item_budget"],
  "budget": {
    "flag": "--writeback-item-budget",
    "environment": "ONEPIPELINE_WRITEBACK_ITEM_BUDGET",
    "config_key": "writeback_item_budget",
    "config_schema_version": 5,
    "precedence": ["flag", "environment", "config_key"],
    "default_seconds": 12,
    "floor_seconds": 60,
    "deadline": "floor_seconds + budget × items",
    "examples": [
      {
        "items": 7,
        "budget_seconds": 12,
        "deadline_seconds": 144,
        "refusal": "project-copy exceeded 144 seconds (the 60 second floor + 7 items × 12 seconds per item)"
      },
      {
        "items": 34,
        "budget_seconds": 12,
        "deadline_seconds": 468,
        "refusal": "project-copy exceeded 468 seconds (the 60 second floor + 34 items × 12 seconds per item)"
      },
      {
        "items": 1,
        "budget_seconds": 1,
        "deadline_seconds": 61,
        "refusal": "project-copy exceeded 61 seconds (the 60 second floor + 1 item × 1 second per item)"
      }
    ]
  }
}
```

## 72. A write-back the store refused is retried on a timer no retry can answer — OPEN

**Proposal (for the planner who owns the contract): narrow *retried* in "Write-back
is best effort and retried off the reconcile loop" to the failures a retry can
change. A projection attempt the store **refuses** — by its own failure document's
`class` — is reported once, is not retried on a timer, and is attempted again only
when the run publishes a snapshot different from the one refused. Every other
failure keeps the retry schedule it has today.**

The contract's sentence, under *Live edits write through*, is "Write-back is best
effort and retried off the reconcile loop: a slow or unavailable store is reported
and never changes an edit ruling, a node settlement, or a scheduling decision." The
worker read *retried* as every failure alike: it re-queued the snapshot and waited
out an interval growing from a quarter of a second to a one-minute ceiling, for as
long as the run lasted, whatever the store had said.

Measured on this host on 2026-09-13: the refusal it kept meeting was the store's
`status unknown is disabled for source plans`. A settlement projects `failed`,
`provider-failed`, `parked` and `skipped` (entry 50), whose category is `unknown`,
and the `github-projects` source disables `unknown` by default. That refusal arrives
after every read the attempt made and after the store's undo journal has restored
anything it wrote, so it changes nothing on the board and costs the whole attempt:
about 94 GraphQL points — `project show` 3, `task list` 5, `project copy` 86. One run
holding one failed node spent about 5,600 points an hour on it. The runs'
`writeback-project-copy.stderr` show `root-causes-855-fixes-2` doing that for about
11 hours, `agents-md-durable-and-terse-v2` for about 6, and
`adopt-216-fix-releases` for about 3, starving every other reader of the same
token's hourly allowance.

What this crate does now is the block below, and the block is the source. The
distinction comes from the store and from nothing else. The store is linked, so every
failure of an attempt arrives as the store's own typed value — an `EngineError` for a
call the engine refused, a `SourceFailure` for each source a partial answer names, and a
`Failure` on each delivered ticket a copy could not keep in step — and its class is the
store's own classifier's, `onetaskgraph_core::classify`: a rate limit and a source that
could not be reached are `transient`, and a source that refused, a configuration it will
not run on, a credential it rejected, data it cannot represent, and every failure the
engine decides on its own are `refused`. A failure wrapping another is classed by the one
it wraps. The worker matches those types exhaustively, so a failure the store adds is a
compile error here rather than a class guessed at run time, and no message is ever read
to decide. An attempt is **refused** when any of its calls — the project read, an item read by
its own id, or the copy, which only an attempt creating an item makes, and the targeted update
of an existing item or the write of one project key, which every other write is — fails with a
refused failure, or answers in part with every source it names refused; a write whose delivered
tickets could not be kept in step is refused only where every failed ticket's failure is. A `show` answering nothing with
no failure beside it is an item that is not there, which the store's own CLI decided and
the worker now decides the same way: refused, kind `no-such-item`. On a refused attempt
the worker raises the `Unprojected` surface and prints its one stderr line, each carrying
the store's `class` and `kind` beside the reason and saying the projection will be
attempted again when the run's graph next changes; it schedules nothing; and it remembers
the refused snapshot, so that publishing the same one again attempts nothing.

Everything else is retried exactly as before: a `transient` failure — a rate limit
included — a partial answer with any source that is not refused, and every failure that
carries no class at all: a call cancelled at its deadline, or a shadow store this worker
could not write. **A rate limit that names its wait is waited out in full.** The store's
`SourceError::RateLimited` carries the `retry_after_seconds` its source gave — read off the
typed value, and off `Failure::retry_after_seconds` for a delivered ticket — and until that
wait has passed the worker hands the store no call of any kind: not on the schedule, not for
a snapshot published meanwhile, and not at closeout, which otherwise suspends the schedule.
Where a partial answer names several waits, the longest is taken. A rate limit naming none is
asked again on the schedule. The wait binds every process that projects the run, not only the
driver that met it: it is kept in `<run dir>/writeback-wait.json` — `{"schema_version": 1,
"not_before_unix_ms": <instant>}`, written atomically by whichever process met the wait — and
a stop's release, in the stopping process, asks the store nothing before that instant: it waits
the rest out where that ends inside the release's own deadline, and otherwise leaves the claim
standing and says so on standard error. The driver an adoption starts serves what is left of the
wait before its first projection. A file there that cannot be read as a wait — unreadable,
malformed, or of a version this build does not read — may still hold one that has not passed,
so it is never read as no wait: a stop's release says why, names the file, and leaves the claim
standing; a driver says so once on standard error and asks the store nothing, looking again
until the file reads or is repaired. The file is neither the landed baseline (entry 93) nor the
projection record (entry 73), and changes neither. The attempt after the wait carries what has still not landed,
and nothing more. Closeout attempts a terminal snapshot published after a refusal, because
it is a different snapshot, and does not re-attempt the refused one; stopping stays
prompt; no store read feeds back into scheduling, and no store call delays closeout, a
settlement, or an edit ruling.

One consequence is the store's call rather than this crate's, and is named so nobody
mistakes it for a regression: `onetaskgraph` classes a `local-md` source whose root has
gone as a `config` failure, which is `refused`. So a store taken away mid-run is reported
once and attempted again on the next change to the graph rather than asked every minute
until it returns, and a terminal projection refused while it is gone is not re-attempted
inside closeout.

`WRITEBACK_CLASSIFIED_COMMANDS`, `WRITEBACK_TARGETED_WRITES` and `WRITEBACK_REFUSED_CLASS` are published from `cli`
beside entry 71's constants, and are part of this proposal for the same reason: a gate
outside the crate has to be able to reach what it holds. `tests/contract.rs` holds the
block against them; `writeback::tests` holds it against the classifier the worker reads
through, building each failure as the store's own typed value, and holds every engine
failure's class and kind to the store's own failure document for it. `tests/e2e/store.rs`
drives the compiled binary against a real store that itself refuses — a destination
project it no longer holds, and a source whose root has gone — and holds that a refused
projection is not attempted again across a window the old schedule would have retried
in, and is attempted again when the graph next changes. For what an offline store cannot
be made to answer, the store is served through `crates/testfakes`' `scripted-source`: the
real `local-md` plugin, hosted over the store's own plugin protocol, answering one scripted
call with the source error a hosted source answers — a refusal of a page of tasks and of
the copy, a rate limit and an unreachable source each retried on today's schedule, and
closeout over a refusal.

```json
{
  "failure": {
    "classified_by": "onetaskgraph_core::classify",
    "matched_on": ["EngineError", "SourceError", "SourceFailure", "Delivered"],
    "stops_the_timer": "refused",
    "transient": ["rate-limited", "unavailable"],
    "rate_limit_wait": {
      "read_off": ["SourceError::RateLimited.retry_after_seconds", "Failure::retry_after_seconds"],
      "no_call_before_it_passes": ["the retry schedule", "a snapshot published meanwhile", "closeout"],
      "several": "the longest",
      "none_named": "the retry schedule",
      "kept_in": "<run dir>/writeback-wait.json",
      "honoured_by": ["the driver that met it", "a stop's release", "the driver an adoption starts"],
      "release_past_its_deadline": "the claim is left standing and said",
      "unreadable": "no store call until it reads or is repaired"
    },
    "commands": ["project-show", "task-show", "project-copy"],
    "targeted_writes": ["task-update", "project-metadata-set"],
    "empty_show": {"class": "refused", "kind": "no-such-item"},
    "partial_answer": {
      "member": "errors[].error",
      "refused_when": "every"
    },
    "delivered": {
      "member": "delivered[].failure",
      "refused_when": "every"
    }
  }
}
```

## 73. A write-back copies every node of the plan to change one — OPEN

**Proposal (for the planner who owns the contract): make the settlement write-back
**incremental**. An attempt carries only the lineages whose projection differs from what the
run last put on the board — the landed baseline entry 93 states — each as one targeted update
of its item naming only the fields that differ (`onetaskgraph`'s `Engine::update_task`), with a
member copy used only to create an item that does not exist yet, and **never** the whole
project: not on a driver's first projection, not
on one an `adopt` started, and not after an attempt that failed. Every attempt is appended to
one record in the run's directory, so what a projection carried, which store calls it made,
how it ended and what it spent is read off the run.** It changes no sentence of the contract's
*Live edits write through*: "Every accepted graph edit updates the onetaskgraph project's
tasks" stays true of every task the edit changed, and the proposal is that a task the edit did
not change is not one it writes.

What the worker did: every change the reconcile loop folds hands it a new snapshot, so a node
going ready, running and done fires three projections. Each ran `project show`, walked the
project's `task list`, rebuilt the whole shadow project and ran `project copy` over **every**
node. Measured on 2026-09-13 against the live `plans` board, one attempt for a ten-item
project cost about 94 GraphQL points — `project show` 3, `task list` 5, `project copy` 86 —
about nine per item whatever changed. A run's board cost grew as roughly 3 × N × 9N points,
so a twenty-node plan spent about 10,000 against an hourly allowance of 5,000, and a person's
`just plans`, `just check-plan` and `just copy-plan`, and a second run on the same token, were
left nothing. Nothing in the run said so: the only account of the spend was an agent's guess.

The first cut of this entry still copied the whole project where nothing had landed in the
driver and after a failed attempt. This host's records show what that cost: one run
(`human-readable-branches`) made 63 attempts, 45 of them whole — 18 because a driver started or
was adopted, 27 because the attempt before had failed — and 35 failed, 20 on a rate limit and
15 whole copies killed at their deadline, each followed by another whole one. A whole attempt
reported 48–58 points and a member attempt 14–21: a failure made the next attempt more
expensive, against a limiter that was already refusing.

What this crate does now is the block below, and the block is the source.

The user put the last step in their own words: *"what if we made a more general update command
that could make multiple targeted updates rather than overwriting everything?"* Even a member
copy of one lineage re-read the item and its edges and rewrote its title, whole body, state,
origin field, status field and edges — 9 GitHub requests for one changed status on
`onetaskgraph`'s loopback board (`copy-cost.txt`) — where a targeted update of the same change
sends what differs.

**Which lineages are carried.** A lineage is carried when its projection, as the worker renders
it from the snapshot alone, differs from what the landed baseline says landed — its title, the
digest of its body, its word, its engine-owned metadata, its tickets or its edges. The one
field a copy writes that the baseline does not keep is a node's GitHub repository, and no edit
changes that alone — a `retry` moves the head and a `requeue` the word — so a lineage whose
repository moved differs in a field the baseline keeps, whichever driver asks. The baseline is seeded from the launch's own read before the first projection, so a fresh launch's
first projection carries the claim — every lineage, since the seed records no word — and
nothing it did not change; a driver an `adopt` started compares against the file the driver
before it left. After a failed attempt the next carries what has still not landed — the union
of the changes the failure lost — and, after writes that landed every item but a deliverer
whose tickets the store could not keep in step, nothing that did land. An attempt with nothing
to carry at all — no lineage differs, none is unknown, and no engine-owned project key the
baseline holds changed — opens no store and asks it nothing: its line names no items, `calls`
`{}` and `actions` `null`.

**What each carried lineage is sent.** An item that exists is sent one `update_task` naming
exactly the fields where the lineage's rendering (entry 80's shadow task, `task_document`)
differs from what landed: `status` — the projected word, with the category a `local-md` store
reads it as, `unknown` for `failed`, `provider-failed`, `parked` and `skipped` — `metadata_set`
for each engine-owned key whose value moved, `metadata_remove` for each one no longer projected
(a retry's new head carries no settlement or landing keys of its own yet), `content` and `title`
where the text moved, `delivers` where it moved — the store re-evaluates each ticket as `task
status` does — and `depends_on`, the whole declared set with each far end the item its lineage's
root keys, where the set of edges moved (a `deps` reordered moves none). Labels, repositories, project membership and every key the
engine does not own are never named, so a person's edit to any field stands until the run next
changes that same field. The baseline advances per item as each update lands, recording the
fields the store says it wrote. An item that does not exist — an `add`ed node — is created by
one member copy naming only the lineages being created, over a shadow store holding only their
documents and the project's origin. Since onetaskgraph 0.11.0, `CopyScope::MembersOnly`
resolves the existing counterpart without reading or writing the project item. A missing
counterpart is refused before any write. A typed refusal naming a missing routed member
project triggers a full member copy for that project's initial creation, restating the
existing home from one read; every other error propagates unchanged. An engine-owned project key (`onepipeline.goal`, `.concurrency`,
`.name`, `.schema_version`) whose value differs from the baseline is written with
`set_project_metadata`, one key per call; the project's title, description and labels are never
written.

**What a projection reads.** Nothing the baseline answers: no page of tasks, no item it holds,
and no project — except the one project read of an attempt that creates an item. Where each
item is — the destination id an update is sent to and an edge names — is the baseline's.
A lineage the baseline does not hold — a run an older build started, whose directory holds no
baseline — is read once by its own id and compared against that read: the id the previous
driver's shadow document recorded for the head or the furthest-along attempt before it, else
the task the root was read out of at launch. One the run knows no id for is created by the
copy. A read's failure is classified by entry 72's rule. Entry 71's deadline bounds a copy by
the items it creates and a targeted update by its one item, and the `Unprojected` surface's
`items` counts the lineages the attempt carries.

**A stop's release** carries only the unstarted lineages the baseline says are `queued`, sending
each a status-only update to `todo`, and advances the baseline by what landed; it creates
nothing.

**The store always offers a member copy**, because it is linked. An engine that drove the
store's binary decided once per run, off the version the binary reported, whether to copy by
member, and wrote the answer to `<run dir>/writeback-store.json`; a store it read as older was
projected whole, recorded `store-lacks-members`. This build neither decides it nor writes that
file. A run directory an older engine left it in is adopted as any other — the file is not
read — and a line that older engine wrote giving `store-lacks-members` still reads.

**The record** is one JSON object per attempt, landed or failed, appended to
`<run dir>/writeback-projections.jsonl` and never rewritten; `example` is one line of it. Its
type is `views::ProjectionRecord`, re-exported beside the other stored shapes a reader names, and
its flat line admits no contradiction: a member copy names no `whole_because`, a failed attempt
carries no `actions` or `spent`, and `class` and `kind` come together. Every line this build
writes is `scope: members`, `items` naming the lineage roots it carried. `calls` counts how
many times the attempt called each store operation — the one that failed included — keyed by a
closed set of names, an operation not called left off, so an attempt that called nothing
writes `{}`. `spent` is the sum of every call's reported spend — requests added, each budget
added to the one of the same name and unit, `lower_bound` true where any summand's was — and is
`null` wherever no call reported any, which is every attempt against a destination that meters
nothing, a local Markdown one included; the copy and each targeted update report one.
`updated_fields` counts how many items each field was written on by an attempt's targeted
updates, as the store's `TaskUpdated::written` says, and is written by exactly the attempts that
made one — a `task-update` call names it, and it names none without one. `actions` counts, for a
copy, what its report says it did to each item, the project item included, and for each
targeted update one item `updated` where the store wrote any field and `unchanged` where it
wrote none; it is `null` for an attempt that wrote no task. `delivered` is the copy report's own list of what the store did to each ticket a
carried task delivers, verbatim, on a landed attempt and on a failed one alike, and absent
wherever the report named no ticket.

**The record is versioned.** Every line names its `schema_version`, and `schema.current` is
`WRITEBACK_PROJECTIONS_SCHEMA_VERSION`: version 4. Version 2 added `delivered`; version 3 added
`actions.reopened`, the count entry 80 derives; version 4 added `calls`, which every line at it
names, and defined `updated_fields`. A line naming no version is version 1 and still reads, as
do versions 2 and 3 — `whole` and every `whole_because` included — and each is written back at
version 3, the last version that counted no calls, with `reopened` read as zero. A line naming a
key a later version added — by the key's own name, zero or empty included — a version 3 or 4
line naming `actions` without `reopened`, a version 4 line naming no `calls`, one naming
`updated_fields` without a `task-update` call or a `task-update` call without `updated_fields`,
a count of zero, and a version this build has never written, are refused. `example_delivered`
is the golden line carrying a report's `delivered` entries, one member this build never names
included, and a reopen, and it writes back as itself.

`tests/contract.rs` holds this block against the published constants and the record type: the
record's path, the reads, every field and its admitted values, and the example lines read and
written back byte-equal. `writeback::tests` holds the decision against a baseline — what is
carried, what is read by its id, and what a release carries — and the furthest-along id a
lineage the baseline does not hold is read at. `tests/e2e/writeback_projections.rs` drives the
compiled binary against the real store the engine links, served through `crates/testfakes`'
`scripted-source`, which records every call it is handed: a fresh launch's first projection
carrying the claim as targeted updates and reading nothing the launch read; a later transition of one
node carried alone as one update, an unnamed node's item left byte for byte as a person edited it; the
attempt after a failure and after a refusal carrying what had not landed and every change the
failure lost reaching the board; an `adopt` carrying only what differs from the file the
previous driver left; a run directory holding no baseline adopted and projected with each
lineage read once by its own id; a stop's release; and a copy's own `spent` and action counts
recorded exactly. No line of any of them is `whole`, no line's `calls` names `task-list`, and
`project-copy` and `project-show` appear only on an attempt that creates an item.
The one page read a store is asked during a write-back is the copy's own origin lookup before
it creates an item, which entry 93 states: once per item created, inside that attempt's
`project-copy`, and in no attempt that creates nothing.

```json
{
  "projection": {
    "record": "<run dir>/writeback-projections.jsonl",
    "one_line_per": "attempt",
    "rewritten": false,
    "schema": {"current": 4, "read": [1, 2, 3, 4], "absent_means": 1, "added_at_2": ["delivered"], "added_at_3": ["actions.reopened"], "added_at_4": ["calls", "updated_fields"], "earlier_written_back_at": 3},
    "fields": {
      "schema_version": {"type": "integer", "is": "the schema version the line is written at"},
      "at": {"type": "string", "format": "RFC 3339, UTC", "is": "when the attempt started"},
      "project": {"type": "string", "is": "the qualified project id"},
      "scope": {"type": "string", "values": ["whole", "members"], "written": ["members"]},
      "whole_because": {"type": ["string", "null"], "values": ["first", "after-failure", "store-lacks-members"], "written": [], "null_when": "scope is members"},
      "items": {"type": "array", "of": "string", "is": "the lineage roots the copy carried"},
      "outcome": {"type": "string", "values": ["projected", "failed"]},
      "class": {"type": ["string", "null"], "values": ["refused", "transient"], "null_when": "the attempt did not fail with the store's failure document"},
      "kind": {"type": ["string", "null"], "null_when": "class is null"},
      "reason": {"type": ["string", "null"], "null_when": "outcome is projected"},
      "duration_ms": {"type": "integer", "is": "wall-clock time of the whole attempt, reads included"},
      "actions": {"type": ["object", "null"], "members": ["created", "updated", "unchanged", "orphaned", "reopened"], "derived": {"reopened": "by this crate, under entry 80's rule; the rest are the copy report's own counts plus, per targeted update, updated where the store wrote a field and unchanged where it wrote none"}, "null_when": "the attempt wrote no task"},
      "spent": {"type": ["object", "null"], "is": "every call's reported spend, summed: requests added, each budget added by name and unit, lower_bound true where any summand's was", "null_when": "no call reported any"},
      "delivered": {"type": "array", "of": "object", "is": "the copy report's delivered entries, verbatim, on a landed or a failed attempt", "omitted_when": "the report named no delivered ticket"},
      "calls": {"type": "object", "keys": ["project-show", "task-list", "task-show", "project-copy", "task-update", "project-metadata-set"], "is": "how many times the attempt called each store operation, the one that failed included; an operation not called is left off", "omitted_when": "the line is one an earlier build wrote, at version 3 or before"},
      "updated_fields": {"type": "object", "keys": ["title", "content", "status", "priority", "metadata", "delivers", "depends-on"], "is": "how many items each field was written on by the attempt's task-update calls, as the store's TaskUpdated::written says", "omitted_when": "the attempt made no task-update call"}
    },
    "whole_because_read_only": {
      "first": "nothing had landed in that driver yet, including a driver an adopt started; written by builds before version 4",
      "after-failure": "the attempt before that one failed; written by builds before version 4",
      "store-lacks-members": "written by an engine that drove the store's binary, for a store reporting a version older than 0.2.30"
    },
    "example": {"schema_version": 4, "at": "2026-09-13T12:00:00Z", "project": "plans:writeback-quota-plan",
                "scope": "members", "whole_because": null, "items": ["op-refusal-not-retried"],
                "outcome": "projected", "class": null, "kind": null, "reason": null,
                "duration_ms": 1830,
                "actions": {"created": 0, "updated": 1, "unchanged": 0, "orphaned": 0, "reopened": 0},
                "spent": {"requests": 3, "budgets": [{"budget": "graphql", "unit": "points", "amount": 3, "lower_bound": false}]},
                "calls": {"task-update": 1},
                "updated_fields": {"metadata": 1, "status": 1}},
    "example_delivered": {"schema_version": 4, "at": "2026-09-15T12:00:00Z", "project": "plans:delivers-plan",
                          "scope": "members", "whole_because": null, "items": ["build"],
                          "outcome": "projected", "class": null, "kind": null, "reason": null,
                          "duration_ms": 412,
                          "actions": {"created": 0, "updated": 1, "unchanged": 1, "orphaned": 0, "reopened": 1},
                          "spent": null,
                          "delivered": [{"ticket": "tickets:board/build", "deliverer": "plans:delivers-plan/build",
                                         "outcome": "written", "from": "todo", "to": "queued",
                                         "pruned": ["plans:delivers-plan/gone"]}],
                          "calls": {"project-copy": 1, "task-show": 1}}
  },
  "retired": {
    "record": "<run dir>/writeback-store.json",
    "read": false,
    "written": false,
    "a_run_directory_holding_it": "adopts"
  },
  "member_projection": {
    "reads": ["project-show", "task-show"],
    "task_show_per": ["lineage the landed baseline does not hold, by the id the run knows for it"],
    "project_show_per": "only initial creation of a missing routed member project, after MembersOnly refuses",
    "never_reads": ["task-list"],
    "carries": "the lineages whose projection differs from the landed baseline (entry 93)",
    "existing_item": {"call": "task-update", "names": "only the fields whose projection differs from the baseline", "never_names": ["labels", "repositories", "project membership", "a metadata key the engine does not own"]},
    "created_item": {"call": "project-copy", "copy_scope": "CopyScope::MembersOnly", "names": "only the lineages being created"},
    "project_keys": {"call": "project-metadata-set", "per": "engine-owned key whose value differs from the baseline"},
    "never_written": ["the project's title", "the project's description", "the project's labels"],
    "carrying_nothing": "no store call at all: items [], calls {}, actions null",
    "release_carries": "the unstarted lineages the landed baseline says are queued, each a status-only update",
    "creation_lookup": "Engine::copy's origin scan (query_tasks) before it creates an item: at most once per item created, inside project-copy; none in an attempt that creates nothing"
  }
}
```

## 74. The failure hook's `unfinished` rule named only a parked or cancelled node, so a run could end firing neither hook — RESOLVED

**Ruling: widen `unfinished` to any node that is not `done`. The failure hook
fires with reason kind `unfinished` at a driver's let-go whenever the graph holds
a node that is not `done` — parked, cancelled, blocked or still pending — holds
no failed or skipped node, and has no decision outstanding. `awaiting-planner`
still withholds, a `complete-but-draft` node still means the run has not ended,
and the payload, the kinds and the views are unchanged.**

The run-end hooks arrived as an approved addition to the driver contract, and as
approved they stated the `unfinished` reason as a graph that "holds no failed or
skipped node, holds a `parked` or `cancelled` node, and no decision is
outstanding". The same addition promises that the two hooks together cover every
way a run ends. Built as written, those two sentences disagree over a graph the
engine really lets go of: a node whose upstream never settles `done` without
anything in the graph being failed, skipped, parked or cancelled. A consumer of a
cross-DAG `run:<id>#<node>` reference whose upstream run failed, or does not
exist yet, is the ordinary case — that edge leaves its consumer blocked, never
failed, by the contract's own cross-DAG rule, so nothing is movable, no decision
is outstanding, the driver lets go, and the run reads `unattended`. Neither hook's
condition held, so a run that had plainly ended fired nothing, and a consumer
wiring its failure hook to surface such a run would never hear of it.

The manager ruled for the wider reading, and `docs/contract.md` states it in those
terms in its run-end hooks paragraph. Nothing else about the addition moved:
success still needs every node `done`, a paused run still fires nothing and
journals `run-hook-withheld`, and `nodes` still lists every node not `done` in
plan order — which for this reason is the blocked consumer. The journey
`run_end_hooks::a_run_that_ends_over_a_node_its_upstream_never_released_fires_failure_as_unfinished`
drives exactly that let-go against the real binary.
## 75. The envelope and the filter are the bus's types, and three corners of them are not what this crate did — RESOLVED

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] this entry is the
dated record of a ruling, decided against `onemessagebus` 0.7.0, and not a live contract:
it says what moved and why, which is a restatement by nature. The live shape it describes
has its gate in `tests/contract.rs` — `the_wire_types_resolve_where_they_did_and_are_the_vocabularys_own`
holds each re-exported path to the type `src/vocabulary.rs` declares it as,
`a_siblings_reserved_labels_source_word_phases_and_matcher_fields_are_this_crates` holds
each producer's reserved labels, source word, phases and matcher fields to this crate's,
and
`the_marked_copy_of_the_bus_contract_is_reconciled_against_the_released_bus` holds
`docs/contract.md`'s marked copy of the envelope *shape* to the release `Cargo.lock`
resolves, its matcher fields to the linked `Matcher` document, and its sources to the
vocabulary's own `Source` set. -->
**Ruling: the envelope and filter types are `onemessagebus-agent`'s, re-exported
here at the paths this crate always published them at, with `onemessagebus`'s own
`docs/contract.md` the one source of the text `docs/contract.md` keeps as a marked
copy. Ruled by the planner's task that moved this crate's wire layer onto the bus
(`onepipeline-adopt-bus-wire`), and on four questions that task's worker asked over
the ask seam: keep `journal::merge_order` as the one merge, holding it equal to
the bus's `Merge` wherever the two agree; decode journal lines through the bus
`Reader` and classify what it refuses as before; keep `ArtifactId` as this crate's
own; and take the bus's byte order and its refusal of an unknown top-level field
as the wire's rule, proven over a committed journal written before the change.**

**Superseded in part, and this is where it is said.** The agent profile crate the
ruling named no longer exists: `onemessagebus` 0.9.0 deleted
`crates/onemessagebus-agent` (onemessagebus#132), and the agent stack's vocabulary
— the three sources, the four phases, the six reserved labels, the matcher fields,
and the `agent.event-envelope`, `agent.event-filter`, `agent.artifact-ref` and
`agent.labels` schema families — is now **this crate's own**, declared at
`src/vocabulary.rs` over the same `onemessagebus` core and published as
`schemas/events.json`. `docs/contract.md` states it directly, so nothing below
needs re-ruling: every path the ruling fixed still resolves, the bytes on the wire
are unchanged (`tests/recorded/bus/` holds four streams from the profile crate's
last tag and round-trips them), and only *who declares the words* moved. What is
no longer true of the corners below is that a relayed `onevcs` envelope is the same
Rust value on both sides of a relay: each producer now declares its own vocabulary,
so `src/vcs.rs` crosses one at its JSON form, exactly as `src/agentgraph.rs`
already did, and reports one that does not cross rather than dropping it.

Numbered 74 when it was written. The run-end hooks reached `main` first and took
74, so on the merge of that change this entry became 75 and the next became 76.
Any record from before that merge that cites entry 74 for the bus means this one.
The three run-hook kinds that merge added are registered like every other kind:
`agent.pipeline.run-hook-fired@2`, `agent.pipeline.run-hook-finished@2` and
`agent.pipeline.run-hook-withheld@2`, each held to envelopes the run-end hook
journeys wrote. `run-hook-fired` is recorded once for each hook, because its
`reason` is `null` for success and lists the unsettled nodes for failure.

What moved, and what it replaced. `event::{Envelope, Labels, Source, Phase,
ArtifactRef}` are `onemessagebus_agent::event`'s, `event::EventKind` is
`onemessagebus::Kind`, and `filter::{EventFilter, Matcher}` are the agent profile's
filter and matcher. `ENVELOPE_VERSION` and `ENVELOPE_VERSIONS_READ` are the agent
profile's write version for `pipeline` and its registry's read-set for
`agent.event-envelope`, and the fold asks that registry's `read_at` whether a record
is at a version this build reads — so a record at version 3 is reported exactly as
it was. Every `PipelineKind` payload is a registered bus message,
`agent.pipeline.<kind>@2`, in the registry this crate constructs when it starts. A
relayed `onevcs` envelope is the bus value itself, so the arm-by-arm conversions of
its phase, source and labels are gone. Each payload document admits a closed word only as the
type that owns it spells it — a settlement's status and landing, a reply's author,
a release note's delivery, a criterion's answer, a drafting dispatch's ending, and a
shown note's addressee, delivery, party and evidence — and a debug build of the binary
checks every record an emitter writes against its document before appending it, so an
emit site that drifts from its document fails the journeys that drive that build. What stays this crate's: `PipelineKind`,
`Filters`, `LaunchConfig`, `DEFAULT_PROFILE`, `MONITOR_PROFILE`, and the shipped
profiles' contents.

Where the result is not what this crate did before, each one named so nobody reads
it as a regression:

- **The merge is seq-first; the bus's is not.** `onemessagebus::Merge` stably sorts
  every record by `(ts, stream, seq)`. `journal::merge_order` keeps each stream in
  its own `seq` and interleaves streams by `ts`. The two agree on every store whose
  producers stamp each stream's clock in `seq` order, and part where a stream's
  clock steps back against its own `seq` — the one ordering promise an envelope
  carries, and the one `src/checkpoint.rs`'s coverage marker and `src/summary.rs`'s
  open instant are proved over. So the in-memory merge stays this crate's, and
  `journal::tests` holds both halves: three interleaved streams merge as the bus
  merges them, and a stream whose clock stepped back keeps its own order where the
  bus's does not. The bus-side sort is recorded against `onemessagebus`.
- **Journal lines are decoded by the bus `Reader`.** It reports an unterminated
  final line as torn and refuses every other line that is not an envelope, blank
  lines included; this crate then classes a refused line as blank (no loss), a
  fragment with a whole record glued after it (the record is recovered), a record
  that stops early, or a line this build cannot read. The integrity report places a
  torn tail where the reader does.
- **An unknown top-level key, or a `member` label that is not text, refuses the
  line.** The bus's envelope refuses a key it does not declare and its `Labels` reads
  `member` into a text slot, where this crate's derive ignored the one and carried the
  other among the extras; such a line is now a line this build cannot read, and the
  views' "a side this build cannot read" attribution has no input left to name. No
  producer writes either: every v2 pipeline record on the operator's host validates
  against its registered payload document; `tests/replay.rs` reads a journal the
  release before this one wrote on that host — relayed envelopes stamped with both
  `member` and `persona` included — and renders it exactly as that release did,
  against a rendering taken from the tree before the change; and
  `tests/e2e/compatibility.rs` does the same for its committed version-1 journal.
- **A relayed envelope is written in its producer's byte order.** The bus's `Labels`
  carries `member` in a slot of its own ahead of `persona`, as `oneagentgraph` and
  `onevcs` write it; this crate's copy kept it among the extras, after `persona`.
- **The matcher names `phase`.** It is the agent profile's one reserved top-level
  dimension; a spec naming it was refused here before.
- **A filter's refusal is the bus's sentence**, naming the list and the position as
  `include[0]`, and `EventFilter::{parse, read, validate}` answer the bus's
  `FilterError`; a `Filters` block still validates every filter it carries where it
  is read.
- **A torn session stream is read for its whole records, and the tear is not
  reported — proposal (for `onevcs`).** `onevcs` 0.24.0 reads its stream through
  the bus reader, so the whole records before a torn final line are handed back
  rather than the batch being refused (half of entry 17's proposal), and the torn
  line is held back until its newline lands. Its library seam hands back the
  records and nothing about the line it held back. So a session whose last record
  is torn now answers `SessionTip::Unmoved` where it answered `Unknown`: the
  property lost is that a reader deciding on the **absence** of a record cannot
  tell *nothing was written* from *a record was torn* at that seam. This crate
  takes the narrowing as forced — it reads the stream through that seam and writes
  no second reader of the file beside it — and it is confined to the tip read:
  `src/lifecycle.rs`'s republication comparison is unchanged.
  `a_session_tip_tells_a_branch_that_did_not_move_from_one_nothing_could_read` and
  `a_session_stream_that_is_not_whole_is_read_for_what_it_holds` in `src/vcs.rs`
  hold the new answer. What would restore it: `EventStream` exposing the reader's
  own `Torn` report — whether the read stopped before an unterminated final line,
  and where it begins — beside the records it hands back, so `session_tip` answers
  `Unknown` for a stream holding a torn tail and `Unmoved` only for one that holds
  none.
- **Three shapes of the public surface moved with the types.** An envelope carries
  its phase as `dimensions.phase`; `ArtifactRef.id` is a `String`, while `ArtifactId`
  stays this crate's own newtype, as it stays `onevcs`'s; and
  `Envelope::written_at_a_known_version` is no longer a public method, because an
  inherent method cannot be declared on another crate's type.
<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

```json
{
  "wire_types_from": "onemessagebus-agent",
  "bus_release": "0.4.0",
  "payload_schema": "agent.pipeline.<kind>@2",
  "merge": "journal::merge_order",
  "line_reader": "onemessagebus::Reader"
}
```

## 76. The bus reader decodes a line twice, and a summary rebuild pays that for the whole store several times a dispatch — OPEN

**Proposal (for `onemessagebus`): decode an envelope line in one typed pass.
Proposal (for this crate): stop the summary maintainer reading the whole store
again for a relayed record stamped behind the newest instant. Recorded on the
manager's ruling over the ask seam during `onepipeline-adopt-bus-wire`. That ruling
kept the wire adoption as it is and sized one journey's backstop wait rather than
change either algorithm in that task.**

Numbered 75 when it was written, and renumbered 76 when the run-end hooks took
entry 74 (see entry 75).

What happens today. `onemessagebus` 0.7.0 reads an envelope in two passes. It first
parses the line into a `serde_json::Map`. It then runs `serde_json::from_value`
again for each key it takes, and once more for the dimensions left over (`impl
Deserialize for Envelope<V>` in its `envelope.rs`). It reads that way so it can
refuse an unknown top-level key by name.

Measured in a debug build over one 1,900-record journal:

- one `Reader` read takes 70 ms;
- the decoder this crate had before the adoption took 28.6 ms over the same records;
- parsing each line into a bare `Value` alone takes 38 ms.

`journal::read` adds nothing measurable around the reader. `Reader` and `Envelope`
are type aliases over the bus's generics, so the decode is compiled into this crate
at its own optimisation level, and a profile override on the bus crates does not
reach it.

`summary::Maintainer` multiplies that cost. It rebuilds from a whole read of the
store when a record lands stamped behind the newest instant any stream has reached,
or behind a `seq` its own stream has already settled. Its documentation calls both
rare. Relaying `oneagentgraph` makes them routine. In
`loopcost::an_idle_pass_does_not_grow_with_the_run_it_is_idling_on`, five records of
every dispatch arrive behind: `turn-activity`, `turn-message`, `oneharness-session`,
`turn-completed` and `member-settled`. So the 100-node run rebuilds 503 times. The
tree before the adoption rebuilt exactly 503 times too; what grew is the read each
rebuild makes.

What it cost. Timings for that journey:

| tree | macOS | Windows | this host |
| --- | --- | --- | --- |
| before the adoption | 99–110 s | 146–160 s | 104 s |
| the adoption | 125–139 s | timed out at 120 s, 77 of 99 queued dispatches done | 136 s |

A second cause was this crate's own and is fixed. The fold asked `Registry::read_at`
of every record, and that call rebuilds and sorts the read set each time. The read
set is now taken once per process, which brings this host to 116 s. What is left is
the decode above. The journey's wait for its queued node is now sized to the hundred
dispatches it waits for (`QUEUED_DISPATCHES` in `tests/e2e/loopcost.rs`), and every
bound the journey asserts is unchanged.

What would close it:

- **For `onemessagebus`:** an `Envelope` decode that reads its declared keys straight
  from the line, and passes only the keys it does not declare on to the dimensions
  and to the unknown-key refusal. The refusal stays; the second pass goes.
- **For this crate:** a `summary::Maintainer` that places a record stamped behind the
  newest instant without reading the store again, so a relayed burst costs its own
  records rather than the whole run. That is ordering-sensitive work over the merge
  `journal::merge_order` states, and it is for a node of its own.

## 77. The planner channel is the bus's, and the corners where that is not what 0.28.2 did — RESOLVED

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] this entry is the
dated record of a ruling, decided against `onemessagebus` 0.7.0 and
`onemessagebus-agent` 0.4.0, and not a live contract: it says what moved and why, which
is a restatement by nature. The live shapes it describes are gated elsewhere —
`tests/contract.rs` holds the monitor's refusals to `docs/contract.md`'s words and both
reply goldens to the crate's and the profile's schemas, and
`tests/e2e/recorded_channel.rs` holds this build's answers over channel directories
0.28.2 wrote to the answers 0.28.2 gave. -->
**Ruling: the planner channel is `onemessagebus-agent`'s `planner-channel` layout
over the `onemessagebus` core's local transport, and this crate's channel verbs,
reply envelope and record bytes stay as they were. Ruled by the planner's task that
moved the channel onto the bus (`onepipeline-adopt-bus-channel`), and on four
questions that task's worker asked over the ask seam: a launch's bus configuration
is recorded at launch-config `schema_version: 7`, which reads 1 to 6; `correlation`
is normalized, with ids and timestamps, wherever a channel directory is compared
byte for byte with 0.28.2's; a verdict is bound to one question, as entry 63 now
records; and the envelope reviewer takes a bar under which its passes are kept,
while the node validator keeps none.**

**Since: the layout is this crate's.** onemessagebus#126, accepted by that
repository's owner, moves the `planner-channel` layout out of `onemessagebus-agent`,
and the planner's task that carries the engine's half of that move
brought it here as `onepipeline::channel::layout`, over the core's public `Layout`
trait, with the same queues, policies, grants, preparation and schema ids, and the
bus's recorded channel directories and its 0.28.2 journey beside it. Everything this
entry rules still holds; only whose crate declares the layout moved, and
`docs/contract.md` says so.

What moved. The channel directory's queues, cursors, projection and exclusive
sections are the bus's `Queue` over `LocalTransport`. A question the retired onemessagebus server
raises is asked with `Bus::ask` under a durable `Asker` and waited on with
`Pending::wait`. The per-author allowlist is the profile's, and a bus configuration
may narrow it. The reply envelope is the registered message
`agent.reply-envelope@3`, read at its version through `Registry::read_at`. The node
validator and the envelope reviewer are the bus's `CommandValidator`. A note no
running turn took is also sent to the node's carry store,
`notes/<node>.carried.jsonl` under the run's directory, and the dispatch composed
with it drains that store through `Inbox::adopt_carried`; what the dispatch is
composed with is still the journal's, in the journal's order. `watch` blocks in
`Transport::wait_for_change` over a fingerprint of everything a pass decides from,
and reads the run again only when that moved, where it used to read the run once a
second.

Where that is not what 0.28.2 did:

- **Ask and reply records carry `correlation`.** The correlation the bus mints for
  a question is written on its ask — the surface record the retired onemessagebus server queues on
  `surfaces.jsonl` — and on the reply record on `replies.jsonl` that answers it.
  0.28.2 wrote no such field, so the byte comparison with 0.28.2's channel
  (`recorded_channel::a_channel_this_build_writes_is_byte_for_byte_the_channel_the_release_writes`)
  normalizes that minted correlation as an id on both record kinds, beside the
  instants.
- **A listener reads its own question's answer.** It also reads a verdict on any
  other question its asker raised, and a verdict bound to no question — and never a
  verdict on another asker's question. 0.28.2 handed a verdict to whichever reader
  polled first (entry 63).
- **An unanswered question is answered with the wait.** A question nobody answers
  within the reply window is answered on the retired onemessagebus server's stdout with
  `{"answer": "timeout", "correlation": C}`. That answer carries no completion and
  appends no reply; the question stays queued, and a frame `{"correlation": C}`
  waits for its answer again.
- **A validator's exit is read as the bus reads it.** Exit `0` passes and exit `1`
  refuses with the command's stderr as the reason. Any other exit, a signal, or a
  command that cannot be run gives no verdict, and the edit or envelope is refused
  naming the command as having checked nothing. The document on its stdin is
  followed by a newline.
- **The channel directory holds lock files.** The transport takes each queue's
  exclusive section on `.lock/<queue>.lock` inside the channel directory. A process
  that writes the directory without taking those locks is not excluded by them.
- **A bus configuration is refused where this crate would not honour it.** A
  transport other than `local`, a `transport.dir` or other transport option, a
  profile other than `planner-channel`, a `queues` block, a codec other than
  `onejudge`, an `onejudge` codec asking on a queue other than `surfaces`, its
  `run_env` or `about_env`, and an `authors` block that widens a grant are each
  refused at the launch, naming the key and its value, before any run exists. The
  run's channel is its run root's, its queues are the layout's, and the retired onemessagebus server
  takes its run and each question's node from its own argument and frame.
- **A surface this crate raises itself is not offered to the validators.** The
  engine's own reports and the `surface` verb append unjudged. A configuration's
  validators judge the questions the retired onemessagebus server raises and the replies `reply`
  submits.
- **The envelope reviewer's passes can be kept.** Under a bar named by
  `--envelope-reviewer-bar`, `ONEPIPELINE_ENVELOPE_REVIEWER_BAR` or
  `envelope_reviewer_bar`, a pass is kept under `validator-passes/` keyed on the
  document and on what the bar prints when the pass is looked for. A refusal and a
  review that gives no verdict keep nothing, and a bar that prints nothing keeps
  nothing and says so on stderr.

<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 80. A retry minted a destination item per attempt, where the work has one — OPEN

**Proposal (for the planner who owns the contract): a node's destination item is reused for
the life of the work. A `retry` projects the replacement onto the item the superseded lineage
already holds instead of creating one; a `retry` or `requeue` of a cancelled node writes an
open word onto that same item, which the store reopens; and a plain `cancel` or `drop` keeps
its paired close. The item is keyed by the **lineage root** and says what the lineage **head**
says, under three reserved keys.** It changes no sentence of the contract's *Live edits write
through*: "Every accepted graph edit updates the onetaskgraph project's tasks" stays true of
the one task each lineage has, and the proposal is that a retry updates that task rather than
adding one beside it.

What the worker did: `task_document` rendered one shadow task per node of the snapshot, keyed
by node id, and every node the plan or an edit ever held stayed in the snapshot — a superseded
one included, recorded `cancelled`. So a retry of `X` under `X-2` wrote two shadow tasks: `X`
under `cancelled`, which the store paired with closing the issue as not planned, and `X-2` with
no origin, which the copy **created**. On the `plans` board `otg-1312` reached `otg-1312-7`,
seven issues for one piece of work, each created seconds after its predecessor's paired close;
every one was a card a person had to reconcile, and every dead sibling one more item a whole
re-projection after `--adopt` spent the board's allowance on. The user's decision, in their
words: "if we later start/retry a cancelled node it should reopen. always reuse existing
issues."

What this crate does now is the block below, and the block is the source.

**Lineage.** A lineage is a node and every retry replacement of it, in order, read off the
run's `superseded` record and nothing else — never a title, never an id's suffix. Its **root**
is the id the plan authored or an `add` stated; its **head** is the one node in it nothing
superseded. **One shadow task per lineage**, whose file and member id are the root's, so a
retry changes that member's rendering rather than adding a member. Its front matter and body
are the head's own: title (the root id where the head carries none), the head's projected
status word, the head's `task` as the body, the head's `deps` — each mapped to the shadow task
of *its* lineage's root, since a dependency may itself have been retried — the head's
`delivers` and the head's `repo`. Its metadata: `onepipeline.id` is the root, `onepipeline.node`
is the head, `onepipeline.supersedes` is the superseded ids in lineage order, root first,
written only where the head is not the root; `onepipeline.<field>` are the head's node fields;
`onepipeline.settlement`, the landing and change keys are the head's own, absent where the head
recorded none. A superseded node is projected as **no shadow task of its own**, and a shadow
task the snapshot did not write is taken out of the shadow store, so a whole copy carries
nothing an earlier build left there. What diverges beyond entry 50's keys is
the 2 lineage keys beside `onepipeline.id`. The shadow task is the rendering: an item that
already exists is sent a targeted update of exactly the fields where that rendering differs from
what landed (entry 73) — on a retry, `onepipeline.node` and `onepipeline.supersedes` set, the
old head's settlement and landing keys removed, and the title and body only where the head
restated them — and its edges name each far end by the item that far lineage's root keys; only a
lineage created by a copy has its shadow task written. Both are projection-only, exactly as
`onepipeline.settlement` is: the plan reader reads past them, so a project a run wrote onto —
its own, where the plan's store is the destination — launches again reading the head's
definition under the root's id rather than refusing a node field named `node`.

**Reading the destination.** No projection reads a page of tasks any more: where each lineage's
one item is, is the landed baseline's (entry 93), written as each write lands. A lineage the
baseline does not hold — a run an older build started, whose directory holds none — is read once
by its own id, and the id is the **furthest-along** one the run knows: the origin the previous
driver's shadow document recorded for the lineage's head or the latest attempt before it — which
is where a board an older build wrote keeps one item per attempt — and the task the root was
read out of at launch only where none is recorded. The other items under that root are left
exactly as they are, since nothing here deletes or cleans up. An adoption projects each lineage
once, onto its one item — never once per superseded id — and an update names the root's item.

**The record.** `items` names lineage roots. `actions` gains `reopened`: the carried items whose
targeted update the store says wrote `status`, whose word as the run knew it — the word the
landed baseline says last landed, or, for a lineage it does not hold, the word the one read by
id answered — was `done` or `cancelled`, and whose projected word is neither. It is derived by
this crate; the store's vocabulary is not extended, because an action word an older build has
not heard of makes it drop the whole report and then re-create items. Entry 73's record moves to
`schema_version` 3 under its own rule and holds the shape and the golden lines. Reopening the
issue is the store's paired write on an open word; this crate writes the word and counts the
reopen.

**`retry` inherits `delivers`.** A replacement stating no `delivers` inherits the superseded
node's, on a condition of its own — so a replacement that restates `deps` but not `delivers`
still inherits — and the ticket the store resolves over the lineage's item never returns to
`todo` on a retry.

Nothing about a `cancel` (`parked`) or a `drop` (`cancelled`, paired-closed) changes, and a node
that is neither retried nor requeued is projected exactly as before. A running node the planner
cancels settles `cancelled` and its item reads **`parked`** — the park outranks the settlement in
`graph::derive`, and it is an open word — so within one build a cancel closes nothing and a
retry or requeue of that node lands `queued` on the same item at the id it held, mints no item,
and reports `reopened: 0` for it. The reopen count applies to an item the run knew as `done` or
`cancelled`: what it landed for a superseded node, what an older build wrote there, or what a
person closing the card left on an item the run read cold.

`writeback::tests` holds one shadow task per lineage with the head's fields and the three keys,
the root member carried on a retry, the furthest-along id a lineage the landed baseline does not
hold is read at, and the targeted update a retry sends the root's item. `tests/contract.rs` holds the record's `reopened`, its version and entry 73's golden lines.
`live_edit::retry_cancel_requeue_and_drop_are_projected_after_their_rulings`,
`writeback_projections::a_retry_or_requeue_of_a_cancelled_node_reopens_its_one_item`,
`writeback_projections::an_adoption_of_a_run_an_older_build_started_reads_the_furthest_along_item_by_its_id`
and `delivers::a_retried_deliverer_keeps_its_ticket_claimed_across_the_retry` drive the compiled
binary against the real `onetaskgraph` store it links, served through this suite's
`scripted-source`;
`store::a_retried_project_launches_again_reading_the_lineage_head_under_the_roots_id` relaunches
a project the retry was written onto.

```json
{
  "lineage": {
    "read_off": "the run's superseded record: each superseded node and its replacement",
    "never_read_off": ["a title", "an id suffix"],
    "root": "the id the plan authored or an add stated",
    "head": "the one node in the lineage nothing superseded",
    "shadow_tasks_per_lineage": 1,
    "file_and_member": "root",
    "renders": "head",
    "title_when_head_has_none": "root id",
    "deps": "each far end the item its own lineage's root keys, or that root's shadow task where the copy creates it",
    "keys": {
      "onepipeline.id": "root",
      "onepipeline.node": "head",
      "onepipeline.supersedes": {"is": "the superseded ids in lineage order, root first", "written_when": "the head is not the root"}
    },
    "superseded_node": "no shadow task of its own",
    "stale_shadow_task": "removed before the copy",
    "existing_item": "one targeted update of the fields the rendering differs from what landed",
    "read_on_relaunch": "the plan reader reads past both keys, as it does onepipeline.settlement"
  },
  "destination": {
    "item_of_a_lineage": "the landed baseline's destination (entry 93)",
    "a_lineage_the_baseline_does_not_hold": "read once by the furthest-along id the run knows: the previous driver's shadow document for the head or the latest attempt before it, else the root's launch task",
    "several_under_one_root": "the rest left as they are",
    "word_known_by": {"held": "the landed baseline (entry 93)", "not_held": "task-show"}
  },
  "reopened": {
    "counted_when": ["the targeted update wrote status", "the word the run knew was done or cancelled", "the projected word is neither done nor cancelled"],
    "derived_by": "this crate",
    "store_vocabulary_extended": false,
    "record": {"key": "actions.reopened", "from_schema_version": 3, "stated_in": "entry 73"}
  },
  "retry": {"delivers": "a replacement stating none inherits the superseded node's, on its own condition"},
  "unchanged": {"cancel": "parked", "cancelled_running_node": "parked", "drop": "cancelled", "untouched_node": "as before"}
}
```

## 81. The binary reached most of what it does through private code, and a listing could not say which runs were one piece of work — RESOLVED

**Ruling: the CLI is argument parsing over the SDK. `onepipeline::verbs` is
public and carries one typed function per post-launch verb with a renderer
beside each; every post-launch arm of the binary is parse → call → render →
exit code over that call; `tests/parity.rs` is the gate. A listing groups runs
by project by default, through `views::Projects`, and `RunSummary` carries the
plan's `name` at summary schema 6. `docs/contract.md` carries both paragraphs,
directly under the Views paragraph.** The five refinements the implementation put
to the planner were accepted as stated: the channel's record types public, a
fallible watch sink whose error ends the wait, the extra fields on `Monitored`,
`Stopped` and the `Adopted` enum, `telemetry` answering a `Result` and
`runs --mine` keeping an all-other-sessions group empty, and `Receipt`'s
process-local `advice`.

What diverged. `next`, `reply`, `surface`, `attest`, `stop`, `adopt`, `runs`,
`status`, `host`, `monitor`, `watch`, `unwatched`, `results`, `goals`,
`transcript` and `telemetry` were private functions in `src/driver.rs` that
printed text, and the public `views` functions returned rendered strings rather
than the facts behind them — so a browser view could show a run but its manager
had to leave it for a terminal to act, and a UI that grew its own copy of the
verbs would drift from the CLI the way every duplicated surface here has. And a
manager supervising a plan read run ids: the relation *these four runs are the
same piece of work* lived only in their memory, although the engine recorded the
project on every launch record and summary document.

What the code does now is what the two contract paragraphs state, and the
paragraphs are the source. What this entry records beside them:

- **The row's `name`** is read off `plan.json` through the published loader,
  once per journal writer — that document is the run's launch record and is
  never rewritten — and a plan this build cannot read leaves the row unnamed
  rather than refused. Entry 56's inventory moved to version 6 with it.
- **A group header opens with `== `**, which no run line can start with — a run
  id is one path segment, and `status` and `goals` open a run's own line with it
  — so a reader grepping a run's lines out of a grouped listing finds the bytes
  the flat listing always printed; `tests/e2e/harness.rs`'s `rows` is how the
  journeys read past it.
- **A retained driver starts in a process group of its own**
  (`sys::in_own_process_group`: `setpgid` on Unix, `CREATE_NEW_PROCESS_GROUP`
  on Windows), for `start --detach` as well as `adopt --detach`, so it survives
  its launcher's exit and a `SIGINT` to the launcher's foreground group — which
  is what an API server restarting or being interrupted looks like. A `stop`
  still reaches it: a teardown walks descent, never the group.
- **What the SDK still says on standard error.** A forced stop names the owner
  it overrides, an adoption names the dispatches the dead driver abandoned, and
  `next` reports a check-in clock it could not restart — each as the verb has
  always said it, from inside the call. The parity gate holds stdout and exit
  code; a typed field for each of those is the next refinement, and is not
  proposed here.
- **`attach` says the settlement before the run-end hook fires** through a
  callback, so an attached `start` prints it the moment it is decided as it
  always has; an attached `adopt` through the SDK answers it once the call
  returns, which is after the hook.

`tests/contract.rs` holds the contract's list of verb functions to `src/verbs.rs`
in both directions, the grouped-listing types and `GROUP_HEADER` to the contract,
and entry 56's inventory to the document; `tests/parity.rs` holds the binary to
the SDK over the recorded run; `tests/e2e/listing.rs` drives a root holding runs
of two projects and one of none through the binary; `tests/e2e/driver.rs`
shows a retained driver still driving after the process that adopted it has
exited and its group has taken a `SIGINT`.

## 82. A full repository identity was dispatched into, and the refusal cost the node — RESOLVED

**Ruling: the scheduler reads the identity's capacity before a queued lifecycle node
comes forward and holds it under a fifth hold reason, `workspace`; a refusal that races
the read returns the node to queued under a new kind, `node-requeued`; and two additive
schema-3 node fields, `pool` and `overflow`, pass through to the session request.** The
ruling is the planner's plan for adopting `onevcs`'s worktree pool — 0.26.0, pinned at
0.27.0, the release it was published beside — and `docs/contract.md`
carries each half: the schema-3 field list and the reserved-key list, the hold and its
surface beside the decision-point paragraph, the attach paragraph's "nothing else able
to move", and the kind list with the requeue beside the dispatch-retry sentence.

`onevcs` 0.26.0 keeps warm worktree slots per identity and admits sessions past them up
to an overflow bound, both sized by the host in `$ONEVCS_HOME/workspaces.yml`, so that a
host can — in the user's words — "trade off disc wear for not blocking work" and "have a
small overflow to prevent blocking work". A finite overflow means an identity can be
**full**, and a session open against a full identity is refused with
`Error::PoolExhausted` rather than made to wait. Before this entry that refusal reached
this crate as any other session refusal did: retried across the whole boundary budget
with backoff, and settled `infrastructure-failure` — a node failed, its dependents
skipped, for a host being busy — and a scheduler that stalled silently instead would
have read as a hung run.

What this build does is the block below, and the block is the source.

**The read.** Where `start_ready` would dispatch a lifecycle node it first asks
`onevcs::workspace_capacity` with the same `SessionRequest` `vcs::request_for` composes
for it. `admitted: false` holds the node this pass — **skipped**, not broken past, so a
node of another identity behind it still starts — under `HoldReason::Workspace`, whose
`node-held` entry carries the identity and the reading. Within one pass the loop counts
its own dispatches per identity: the first reading of an identity is trusted whole, since
a pinned branch an open session already holds is admitted without a slot and only the
reading knows that, and past the first dispatch what is left is the headroom the reading
counted less what this pass already took, so two nodes of one identity do not both leave
on one reading of one free slot. The read is advisory and `open` is authoritative: a read
that fails holds nothing. It sits beside the executor's host-wide `capacity()` and is
never folded into it.

**The surface and the pacing.** A held node raises `workspace-wait`, non-blocking, source
proposal, workstream the node, on the cadence `release-wait` uses
(`ONEPIPELINE_RELEASE_SURFACE_SECONDS`), naming the identity, the numbers, the sibling's
`onevcs pool status <identity>` that names the holders, and that nothing times it out.
While any node is held the identity is re-read on every pass and on a paced timer,
`ONEPIPELINE_WORKSPACE_POLL_SECONDS` (a minute, and never longer), because a session
another run closes is not an event this run sees. The hold clears the pass the identity
admits it. `status` renders the hold beside the release hold; `holds_now` reports it and
`HoldReason::of_payload` reads it back.

**The refusal that races the read.** `PoolExhausted` at session open is classified off the
typed value in `vcs::session_refusal` — a head marker on the `Error::Sibling` message,
exactly as the session-open conflict is composed and read — and `engine::attempt` ends
the attempt loop on it at once: no backoff, no boundary attempt spent, no
`no-agent-progress`, no `infrastructure-failure`. The dispatch thread reports it as a
message of its own, and the loop takes the node out of flight **without a settlement**,
journals `node-requeued` against it carrying `reason: workspace-exhausted` and the
sibling's own `detail`, and holds it under `workspace` on the refusal's own reading until
the next paced read — a refusal is the newest thing known about the identity, so a pass
that re-read straight away would either dispatch into the same refusal or restate it. A
run whose only remaining nodes are held this way is neither terminal nor
`awaiting-planner`: it is waiting on the host.

**On any attempt of any node.** A re-dispatch inside a node's publication-retry loop —
the attempt after a `checks-failed` or a `push-rejected`, pinned to the branch the
attempt before preserved — is refused the same way and costs the same nothing. A node
handed back to the queue is otherwise dispatched from the plan's own node, which is not
pinned to that branch, so what the loop had in hand travels through the queue with it: a
continuation carrying the pinned node, the attempt, the budget and the endings behind it,
kept beside the `workspace` hold and handed to the dispatch that leaves on it. That
dispatch resumes the retry loop where the refusal interrupted it — the same attempt on
the same branch, recorded as the re-dispatch it is (`attempt`, `attempts`, the reason it
answers) and composed with the notes the record holds *then*, so a note delivered while
the node waited is owed to it rather than to the attempt after. The `node-requeued` of
such a refusal carries, beside `reason` and `detail`, the `branch` the wait is against
and the `attempt` it interrupted; a first attempt's carries neither, having no pin. No
`PoolExhausted` refusal writes a settlement or spends a boundary attempt, and a `retry`
is never what continues a node the host was merely too busy for. An earlier dispatch of
this adoption narrowed exactly this case to an `infrastructure-failure` naming the
branch; the planner declined the narrowing, and this is what replaced it.

**The fields.** `pool: Option<u32>` and `overflow: Option<onevcs::Bound>`
(`onepipeline.pool` / `onepipeline.overflow` in task metadata) are copied onto
`SessionRequest.pool` / `.overflow` and carried by the per-step request, and are refused
by name below schema 3 the way `draft` is. Their meanings are the sibling's: `pool: 0`
still counts against `overflow`, and `overflow: unlimited` opts the open out of the cap.

Driven end to end by `tests/e2e/lifecycle.rs` against the linked `onevcs` under a scratch
state root with a `workspaces.yml`: two lifecycle nodes on a pooled identity admitting one
session, the second held with the numbers, surfaced, rendered by `status`, and dispatched
once the first's session closes; a node of a second identity starting behind the held one
in the same pass; a node whose read fails dispatched as before; and the refusal, made
deterministic by a dispatch-env hook that opens a real session on the identity's last
slot before the driver's own open, requeued on the record and dispatched once the outside
session closes; and the same refusal met by the re-dispatch a `push-rejected` earned,
requeued naming the preserved branch and the attempt, held and shown by `status`, and
then made again on that branch — which the merge path lands — once the outside session
closes, with no settlement between. `tests/e2e/plan.rs` refuses the fields below schema
3, and `pool::tests` and `engine::tests` hold the block below against the types.

```json
{
  "node": {
    "id": "service",
    "repo": "github.com/owner/service",
    "persona": "engineer",
    "task": "## What\nShip it.",
    "title": "feat: ship it",
    "pool": 1,
    "overflow": 0
  },
  "field_values": {
    "pool": "a non-negative integer; 0 places the session fresh under runs/ and still spends the overflow",
    "overflow": "a non-negative integer, or \"unlimited\" to opt the open out of the cap"
  },
  "refused_below_schema": 3,
  "hold": {
    "kind": "workspace",
    "identity": "github.com/owner/service",
    "pool": 1,
    "slots": 1,
    "idle": 0,
    "maintaining": 0,
    "overflow": 0,
    "overflow_in_use": 0
  },
  "surface_kind": "workspace-wait",
  "surface": {"blocking": false, "source": "proposal", "workstream": "the held node"},
  "requeue": {"kind": "node-requeued", "reason": "workspace-exhausted", "fields": ["reason", "detail"],
              "pinned_fields": ["branch", "attempt"]},
  "poll_env": "ONEPIPELINE_WORKSPACE_POLL_SECONDS",
  "surface_cadence_env": "ONEPIPELINE_RELEASE_SURFACE_SECONDS"
}
```

## 83. The worktree pool is maintained on a schedule this crate keeps no state for — RESOLVED

**Ruling: a launch names a persistent maintenance schedule, `--maintenance-config FILE`
or the launch config's `maintenance_config` at `schema_version: 9`; an idle driver
sweeps every registered identity on it through `onevcs::pool_maintain`, the sibling's
recorded `last_maintained` decides what is due, and one new kind, `pool-maintenance`,
records a sweep that did something.** The ruling is the planner's plan for adopting
`onevcs` 0.27.0's `pool_maintain`, and `docs/contract.md` carries each half: the flag in
the driver invocation, the pool-maintenance paragraph and its two documents beside the
dispatch-env hook, the schema-9 sentence beside the bus's, and the kind in the closed
list.

`onevcs` 0.27.0 carries `pool_maintain`: run the host's own `maintain` command — the argv
and its bound, per identity, in `workspaces.yml` — in each idle slot, one slot at a time
under an identity lock, and stamp the attempt on the slot as `last_maintained`. That
library holds **no schedule**: in the user's words, "it's weird for onevcs to have cron
config if it's not doing anything with cron". And a schedule kept here per run would be
wrong the other way — "it should be a persistent schedule and recorded time last done not
every x time within a run as maintenance intervals will usually be longer than dag run
times": a per-run timer sweeps on every run of a busy host and never on a quiet one. So
the schedule is a pure function of a host file and the sibling's stamp, and this crate
keeps **no state**: late is fine, nothing runs twice, two drivers on one host are safe by
the same fact, and between runs nothing runs and nothing needs to.

What this build does is the block below, and the block is the source.

**The file.** `version: 1`, a `default` carrying `every`, and `rules`, first match wins,
each carrying `match` and `every` — and `every` is the *only* key either carries: no
`at`, no cron shape. `every` is parsed through the linked `onevcs::Span` and `match` is
`onevcs::rules::RuleMatch`, resolved per identity through `onevcs::first_matching`, so
the span grammar and the match vocabulary have one implementation each. External input,
refused before a run is minted and naming the key at fault: an unknown key, a `version`
other than 1, a rule naming no match field, a malformed span. Read by two rungs on the
hooks' terms — the flag beats the config even when blank, and a blank rung names none —
resolved against the launch directory as `bus_config` is, retained in the launch record
as the parsed document (`onepipeline::maintenance::MaintenanceConfig`), omitted when
absent, and replayed by `adopt`, which takes no flag.

**The idle branch.** A pass is idle when it dispatched nothing, nothing became ready, the
run is below its own concurrency ceiling, and the local executor reports `slots_free >
0` — the executor's own probe, cores less the one-minute load. `ONEPIPELINE_LOAD1`
states a load average in place of the host's: a **journey lever**, so the suite can hold
a shared host still and drive `slots_free == 0` directly, and the same lever for a host
whose `/proc/loadavg` is not this process's measure, a container reading its host's
load beside its own cgroup's parallelism. On an idle pass, with a schedule named, no
sweep of this driver's running, and the in-memory pace elapsed since the last one
started, the driver starts **one** thread. The pace is `ONEPIPELINE_MAINTENANCE_PACE_SECONDS`,
six hundred seconds unset and never persisted: a sweep on a schedule measured in days
answers `not-due` almost every time it is asked, and each ask surveys every identity's
records on this host — cheap, but not worth paying on every idle pass of a loop that
otherwise waits on its channel alone. The thread visits every registered identity in
sorted order — read off the sibling's own `onevcs repos`, spawned the way
`destination.rs` spawns that library's resolution verbs, which the planner ruled the
enumeration keeps: the registry's loader is not on the library surface at this pin, and
a direct read of `registry.json` through the document types would bind this crate to one
on-disk shape where the sibling migrates the document on its own first contact. Only the
identity column is read and every other column is free text; a listing that cannot be
run, refuses, or cannot be read as one is a **stated failure** of the sweep naming the
sibling, recorded as the sweep's `error`, and never an empty identity set read as nothing
to maintain. Each identity is resolved to its `every` (rule, else default) and asked
through `onevcs::pool_maintain(Scope::Repo(identity), Some(every))`. A second idle tick while
the thread runs does nothing; a pace that came due on a pass that was not idle is
re-asked a minute later rather than on every pass. The thread is bounded by construction
— every command runs under the identity's own `timeout` — and a driver closing out joins
it, whichever way the loop ends. While it is live the run root carries
`maintenance.json`, which is what lets `status` — another process — name a maintenance in
progress; the driver that next adopts the run takes a dead driver's marker back before
its first pass.

**The record.** The thread hands its reports back over the loop's own channel, and the
loop journals **one** `pool-maintenance` per sweep — carrying `started_at` and, per
identity it records, `identity`, the `every` it was maintained on and the sibling's own
`outcome` as `onevcs` serializes its `IdentityOutcome`, or the `error` that stood in for
one — only when some slot ran or some identity was `claimed` or failed. Nothing is written
when every identity answered `no-maintain-command`, `no-slots` or `not-due`, and an
identity that answered one of those is not written into a record another identity
earned. `results` names the last record, reading each outcome back through the sibling's
type; `status` names a sweep in progress while the marker is there and the driver is
live.

Driven end to end by `tests/e2e/maintenance.rs` against the linked `onevcs` under a
scratch state root with a pooled identity, a real idle slot, and a `maintain` command
that writes a marker into the slot's worktree: an idle driver maintains the due slot
once, the sibling's `pool status` carries the stamp, further idle ticks inside `every`
sweep the registry again and run nothing, a fresh driver inside `every` runs nothing and
one after it maintains again; two drivers idle at once maintain it once between them,
the other answered `claimed`; maintenance is withheld at the concurrency ceiling, with
no free slot, and under no schedule; idle passes inside the shipped pace sweep no second
time, read off the driver's own pass counts and the sibling's call record; a rule's
`every` beats the default through the sibling's matcher; and the flag, the key, the blank,
the refusals, the schema boundary and `adopt`'s replay are driven through the real
`start`. `tests/contract.rs` holds the block below against the public types, and
`maintenance::tests` holds the file's refusals and the record's shape.

```json
{
  "flag": "--maintenance-config",
  "config_key": "maintenance_config",
  "config_schema_version": 9,
  "schedule": {
    "version": 1,
    "default": {"every": "7d"},
    "rules": [
      {"match": {"host": "github.com", "owner": "nickderobertis", "name": "onevcs"}, "every": "3d"}
    ]
  },
  "schedule_version": 1,
  "refused": ["an unknown key", "a `version` other than 1", "a rule naming no match field", "a malformed span"],
  "idle": ["dispatched nothing", "nothing became ready", "below the run's concurrency ceiling", "slots_free > 0"],
  "pace_env": "ONEPIPELINE_MAINTENANCE_PACE_SECONDS",
  "default_pace_seconds": 600,
  "load_env": "ONEPIPELINE_LOAD1",
  "marker": "maintenance.json",
  "event_kinds": ["pool-maintenance"],
  "record_fields": ["started_at", "identities"],
  "identity_fields": ["identity", "every", "outcome"],
  "unrecorded_outcomes": ["no-maintain-command", "no-slots", "not-due"]
}
```

## 84. What agents ran under a run was knowable only on a host that configured oneharness exactly as this one did — OPEN

**Proposal: the engine stamps every dispatch it starts through oneharness's own
environment, the run keeps one small pointer file every oneharness turn under it appends
to, and a verb reads that file and nothing else.** The amendment is one contract
paragraph and the `oneharness_history` block beside it — the three variables the engine
overlays, the label keys and scope words, the key-wise merge rule, the opt-out, the
pointer file's name and the read that consumes it — with `tests/contract.rs` holding the
crate's constants to that block; and three sentences elsewhere in the contract: `agents`
in the SDK verb list, `oneharness_sessions()` among what `RunPaths` promises, and
`attempt` on the executor seam's `DispatchRequest`. Every one of those is this entry's to
record, and none is resolved from here.

Before this entry, which agents ran under a node was knowable only where the target
repository had wired it: the `role` labels an operator's transcript view groups by came
from ai-orchestrator's own `oneharness.*.toml` files, and the `oneharness-session` event
a run relays is emitted only for members of an `oneagentgraph` graph — so an oneharness
turn spawned by anything else (a different graph engine, a nested tool a worker runs, a
judge that spawns its own harness, a repository that never wrote those files) left no
trace a run could find. The user's words: "we need to give general visibility into all
agents launched and it should be done automatically by onepipeline via oneharness +
metadata and work regardless of the agent structure used in the repo (ai-orchestrator is
just one way onepipeline can be set up)", and, on where the transcripts live: "i don't
want to move oneharness history from default location how about we add separate metadata
we can use to find it".

What this build does is the paragraph, and the paragraph is the source. Three decisions
in it are worth stating on their own.

**The stamp is composed from what the launch inherits, and only the engine's prefix is
the engine's.** The dispatch-env hook's document is overlaid before the engine's pairs,
so a `ONEHARNESS_HISTORY_LABELS` it wrote — or the driver's own environment carried — is
inherited input: every key of it survives except the ones under `onepipeline.`, which are
replaced. The observer graph's launch is `Environment::Shared`, so its composed value is
exported into the driver process; a node's launch re-composes from what it inherits, so
the observer's scope word never reaches a node's session. A value the label grammar
refuses — or one carrying a comma, which the wire format has no escape for — refuses the
launch naming the key, the way a missing `env_from` source does, because oneharness
would refuse every run under it.

**The store is never the engine's to place.** No `ONEHARNESS_HISTORY_DIR` is set; an
inherited one passes through; a `history_dir` in a repository's configuration is
honoured. This host's default store is 5.5 GB across 31,151 session files with a 1.27 GB
index, the only lock-free read the library offers scans every file, and the indexed
reader locks and rewrites the index — so the reader here opens the pointer file alone,
through `oneharness-core`'s `io::history::read_pointers`, and `oneharness history
pointers <file>` reads the same file with that library's own verb. The opt-out is
oneharness's: `--no-history` on its command line, or an embedder's `RunRequest.history`,
each of which that library ranks above its environment; its configuration *files* rank
below the environment, so a file alone cannot opt a turn out, and the paragraph says
"a layer of its own that oneharness ranks above the environment" rather than naming
one.

**The attempt number rides the request.** `onepipeline.attempt` is the number the
dispatch's `node-dispatched` records, and the executor that stamps the launch is handed
a `DispatchRequest` and nothing else about the dispatch — so the request grew
`attempt: NonZeroU32`, threaded from `engine::attempt`'s boundary index, the lifecycle's
publication attempt and a continuation's own. An executor on another machine, which the
seam is shaped for, needs the same number to stamp the same labels. `Labels.extra` was
rejected (it is stamped on every relayed envelope), and so was reading the journal at
dispatch (the fold `notes_at_dispatch` was written to avoid, racing the loop thread that
journals the record). The lifecycle's drafting dispatch carries the node's own attempt,
having no `node-dispatched` of its own. One quirk is kept rather than corrected: a
boundary re-ask inside a later publication attempt records the boundary index, as it
always did, and the stamp follows the record. **This is a breaking change to the
crate's public API**: `DispatchRequest` is a struct with public fields that a consumer
builds by literal, and a literal written against the six-field shape no longer compiles.
The planner who owns the contract ruled that the field goes on the seam and that the
break is said plainly here rather than hidden; pre-1.0 it lands in the minor, which is
where the release that carries this entry lands anyway.

Driven end to end by `tests/e2e/agents.rs` against the linked `oneagentgraph` and
`oneharness-core` over a repository that configures nothing: a node-scope dispatch, a
lifecycle step, the observer graph and a drafting graph each append lines carrying the
right scope word, step id and attempt number — the two-party member's turns through the
spawned double and the single-sided member's in-process turn through the real core
alike; the store the lines name is the one the process resolved (the journey's own
`XDG_STATE_HOME`) and moves with an inherited `ONEHARNESS_HISTORY_DIR`; an inherited
`owner=ci` survives beside the engine's keys and a stale `onepipeline.node` is replaced;
a re-asked dispatch's lines carry attempt 2; a `--no-history` turn leaves no line and
the read still succeeds; and `onepipeline agents` lists per run, per node and per
project across two runs of one project, each entry resolving through `find_session_path`
to the file its line names. `tests/parity.rs` holds the verb's rendering byte-equal to
the SDK call, and `agents::tests` holds the merge rule and the reader against the types.

## 85. A stop hook is the only thing enforcing the watch invariant, and it lives in the consumer as a harness-specific adapter — OPEN

**Proposal (for the planner who owns the contract): add `onepipeline stop-guard
[--session <ID>] [--continuation] [--format neutral|claude-code|codex]
[--source <COMMAND>]... [--source-timeout <SECONDS>] [--wake-budget <SECONDS>]
[--unpublished] [--unpublished-acknowledgements <DIR>] [--unpublished-pr-author-graph <PATH>]`
to the Views line beside `unwatched`, as a verb whose contract is one verdict
object and exit `0` always.** `--wake-budget` is entry 98's, and so is the
`warn` it answers for a run whose watch it cannot judge. The three
`--unpublished` flags are entry 120's.

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] a register entry states
the surface it proposes so the planner who owns `docs/contract.md` can rule on it — that is
what AGENTS.md requires this file to be — and it is not a second source of the build. The
proposed synopsis is held to the verb's `--help` by `tests/e2e/stop_guard.rs`; the neutral
contract and the memory's path are held by the same journeys, read out of
`docs/stop-guard.md`; and the harness field names are the harnesses' own, gated as that
page's own suppression records. -->
Entry 68 added `onepipeline unwatched`, which answers `6` for a run a session
owns that nothing is watching. What it did not add is anything that *asks* it.
Prose is remembered by the model or it is not, and the measured failure 68
records — a manager forgets to arm `watch`, and dispatched work sits for hours
with nothing looking at it — is a failure of remembering rather than of
knowing. What closes it is a hook that runs whether or not anybody remembered,
and that may refuse to let a turn end.

The consumer built one: `ai-orchestrator/scripts/stop-unwatched-guard.py`, 427
lines of Python wired as a claude-code `Stop` hook, whose module docstring is
the specification of every ending below. That file is the only thing enforcing
this repository's own watch invariant, and it is a fact about a run — which is
what makes it the engine's. The user's direction is explicit that it is **not a
Claude Code feature**: *"the stop hook in onepipeline should not be specific to
Claude Code. It should be a general command and it has docs on how to wire it
into Claude Code and Codex."*

**What this build does.** One general verb, harness-neutral in and out.

*Input* is the session whose stop this is and whether the stop continues a block
the guard itself made — as `--session`/`--continuation`, or as one object
`{"session": …, "continuation": …}` on standard input, read closed, whose two
field names are this verb's own. *Output* is one object on standard output —
`{"verdict":"block","reason":…}`, `{"verdict":"warn","message":…}` or
`{"verdict":"none"}` — and exit `0` always, because a harness reads that stream
as its decision and a status it read as an error would make the guard's own
failure the thing that refused the stop. No harness's field name appears in that
contract.

Three decisions in it are worth stating on their own.

**Only a positively determined unwatched run blocks, and only once the block has
been written down.** For *reporting* a run, every unknown resolves toward
reporting it, because being wrong there costs one re-armed watch. For
*blocking*, the irreversible act is the block itself — it holds the caller's own
session open — so every unknown resolves toward standing aside: a question that
could not be asked, a runs root that could not be read, a memory that could not
be kept, an engine error in place of an answer. Each of those is a `warn`,
never a block and never silence, because a guard that fails silent is worse than
none. The cost is `unwatched`'s: no run's merged event store is read.

**The memory is keyed by a digest of the report, never by a boolean.** A block
is recorded before it is made, in one file per session at
`${XDG_STATE_HOME:-$HOME/.local/state}/onepipeline/stop-guard/<sha256(session)>`
— a relative `XDG_STATE_HOME` ignored, which is a boundary check as well as the
specification's rule, and the session digested rather than joined onto a path,
because it is a stranger's string arriving on standard input. On a continuation
whose remembered digest equals the current report's, the verdict is `none`: the
manager was told and did nothing, and a second identical block would hold the
session open for ever. A continuation whose report has *changed* blocks again,
which a memory holding only "blocked before" could not do. A session with
nothing to report has its memory removed, and a memory that cannot be removed is
a `warn` rather than silence.

**The session asked about is the input's, never the environment's.** A
dispatched worker inherits its manager's `ONEPIPELINE_LAUNCHER_SESSION`, and the
worker's own session owns no run — which is what keeps the guard silent inside a
dispatch. So the verb never falls through to the environment, and a blank or
absent session is `none` rather than an answer about whoever the process happens
to be running under.

**A harness's shape is a rendering, decided in one place.** `--format
claude-code` and `--format codex` read the harness's own `Stop` payload —
`session_id` and `stop_hook_active`, and nothing else of it — and render the same
verdict as `{"decision":"block","reason":…}`, `{"systemMessage":…}` or nothing.
They are presentation over the one verdict produced by `stopguard::guard`, which
is the only place the decision is made. One reader serves both because the two
harnesses share those field names: Codex's own compiled `stop.command.input` and
`stop.command.output` schemas carry `session_id`, `stop_hook_active`,
`decision: "block"`, `reason` and `systemMessage`, and its schema annotates the
last as Claude's rule.

**A host may declare further verdict sources on the same registration.** The
consumer's own stop condition is two questions — a run nothing is watching, and
a branch preserved on its origin but never published, which only that host can
compute — and without a way to name the second here it had three roads, each
losing something this verb already holds: a wrapper re-implementing the
renderings and the continuation rule, a second hook whose verdict cannot be
combined with this one, or dropping the question. So `--source <COMMAND>`,
repeatable, names a command the platform shell runs on every stop, handed this
verb's own neutral input for the session it is answering about and answering
one neutral verdict object. The answers combine with the verb's own, the
strongest winning and every block's reason kept; the continuation rule holds
per source, under a memory keyed by the session and the command. A source that
cannot be consulted — missing, not delivered its whole input, non-zero, past
`--source-timeout`, silent, or outside the vocabulary — **blocks**, naming
itself and what went wrong: the one
place the stand-aside rule above is turned around, because a declared source is
a condition the host asked to be enforced, and a warning would let the turn end
over it unshown. The per-source memory bounds that to one refused stop per
unchanged failure.

`docs/stop-guard.md` states the neutral contract and then the wiring for each
harness, so a reader wires either without reading this crate's source. Both
harnesses' claims on that page were verified against the installed Codex CLI
0.154.0 rather than assumed — see that page's own note on what was read and how.

Driven end to end by `tests/e2e/stop_guard.rs` against the compiled binary, in
an environment whose `ONEPIPELINE_LAUNCHER_SESSION` always names *another*
session, so an answer about the right one is one the environment could not have
given: a run nothing watches blocks once and records a digest of exactly that
report; the same as a continuation is `none`; a continuation whose report has
moved blocks again; a session with nothing to report is `none` with its memory
removed; unreadable input and a blank session are `none`; an unreadable runs
root, an unreadable or unwritable memory, a refused question and an engine error
are each exactly one `warn` and never a block; a run whose event store cannot be
read is still decided from its watch state; and the documented Claude Code
wiring is driven over real `Stop` payloads and read back in that harness's
decision shape. Declared sources are driven the same way, as scripts a host
writes: combined with the verb's own block and with each other under the
neutral format, each handed the input's session in the verb's own input bytes;
a continuation over unchanged answers ends the turn and one where a single
source moved refuses on it alone; both hook renderings ask a source about the
payload's session and end the turn on the continuation after its block; and a
source that is missing, is not delivered its whole input, exits non-zero, times
out, writes nothing, or answers any of seven shapes outside the vocabulary
refuses the stop naming itself, with
the continuation after it ending the turn.

<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 86. Two views report what is running and nothing about what it is running in — OPEN

**Proposal (for the planner who owns the contract): amend the Views line so that
`host` and `status RUN` each carry, above the provider-health block, one `free
space:` line per distinct filesystem among the runs root and the linked
`onevcs`'s workspaces root.**

`onepipeline host` and `onepipeline status <run>` say what is running and say
nothing about the resource whose exhaustion stops all of it. The consumer pipes
both through `ai-orchestrator/scripts/supervision-readings.py` to add it, and
that file's docstring records the incident: a host at 197G/197G surfaced as two
unrelated test failures — a five-second timeout and a browser remote that never
came up — both written up as flakes, until the next attempt said `No space left
on device` outright. A full disk does not announce itself to a test runner; it
announces itself as an unrelated test failing. That is a fact about the host a
run is on, which is what makes it the engine's rather than a filter a consumer
keeps.

**What this build does.** Both views carry, per distinct filesystem:

```
  free space: 41.2 GiB of 196.9 GiB (21% free) on the filesystem holding the runs root <path> and the lifecycle workspaces under <path>
```

Four decisions in it are worth stating.

**Above the provider block, in both views.** A supervisor's watch guidance cuts
the report at `providers:` and reads only what is above it, so a reading below
that line is one no watch following that guidance could see.

**Two roots, deduplicated by device.** The runs root every view already reads,
and the directory the linked `onevcs` cuts every per-run clone and isolated
worktree under — `$ONEVCS_HOME/workspaces`, `~/.onevcs/workspaces` by default.
The state root is resolved through that sibling's own published resolution
rather than restated here; the sibling publishes no path for the `workspaces`
directory inside it, so that one name is held to what the linked `onevcs` does
by a journey that drives a real lifecycle node and fails when the checkout it
cut is not under the root the line names. The workspaces root is the one that
filled. A filesystem holding both is
**one line naming both**, keyed on the device rather than on the free space,
because two lines for one device read as two answers about two resources and
matching numbers would collapse two genuinely different filesystems.

**A root that is not there yet is measured at its nearest existing ancestor, and
the line says which.** A fresh checkout whose `runs/` has never been written is
not a host whose free space is unknown; the walk up is the answer rather than a
fallback.

**A filesystem that cannot be read says so on its own line** rather than being
left out, and so does a workspaces root the sibling could not resolve. Silence
is the one answer a reading of this resource may not give — that is the whole of
the incident above. The share is integer arithmetic, so a host at 197G/197G
reads `0%` rather than rounding up to something that is not full.

Everything here **reads**, and a reading is never acted on: the space is
host-wide on a host several managers share, and clearing it belongs to whoever
owns what is filling it.

Driven by `tests/e2e/views.rs` against the compiled binary: `status RUN` and
`host` each carry one line for the one filesystem both roots are on, naming both
roots — the workspaces root being the one the linked `onevcs` cut that run's
lifecycle checkout under — with `status`'s sitting above the provider block and `host`'s beside the
scope line; two roots on two filesystems are two lines, each naming its own
root — on Unix, where `/dev` is always a filesystem of its own; a runs root that does not exist yet is measured at its nearest
existing ancestor and the line says so; and a root the host refuses to answer
about says that on its own line while the other root is still measured, as does
a workspaces root the linked `onevcs` refuses to resolve.
`tests/parity.rs` holds the binary's rendering byte-equal to the SDK's with the
measurement alone held still — it is the one thing in either view that can
honestly differ between two reads moments apart on a busy host.

## 87. A dispatched agent's one way to ask its manager anything is a consumer's shim — OPEN

**Proposal (for the planner who owns the contract): add `onepipeline ask
[TEXT…] [--file <PATH>] [--about <NODE>] [--timeout <SECONDS>]` to the dispatch
surface, as the verb a dispatched agent asks its manager a blocking question
with over the run's own planner channel.**

The channel is already this crate's: the `planner-channel` layout itself, the
surface kinds, the reply envelope and its ops, which question a verdict is
addressed to, and the bytes of every record the channel directory holds. What was not this crate's is the one thing a
dispatched worker does with it. `ai-orchestrator/scripts/ask-manager.sh` is 190
lines that JSON-encode a plain-text question into a `planner-question` frame
with bash builtins and exec `onemessagebus ask` with the run's channel, its
asker and its bus policy — every one of which the engine already knows, and none
of which a consumer should be re-deriving. It is the one way a dispatch asks its
manager anything, which under the user's direction for that repository —
*"everything else in the repo should be very light or no wrapper on CLI tools"* —
makes it a gap in this library rather than a script.

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] a register entry states
the surface it proposes so the planner who owns `docs/contract.md` can rule on it — that is
what AGENTS.md requires this file to be — and it is not a second source of the build: the
frame's source and queue are the `planner-channel` layout's vocabulary, which this crate
declares at `onepipeline::channel::layout` (entry 77's *Since*), re-used by name; the
answer object is `onemessagebus::sdk_schema::Asked`, serialised; and the proposed synopsis is
held to the verb's `--help` by `tests/e2e/ask.rs`, which drives every answer, exit status and
refusal this entry names through the compiled binary. -->
**What this build does.** One frame of kind `planner-question`, source
`proposal`, carrying the text, raised on the run's `surfaces` queue at
`<runs>/<run>/channel` **under the bus policy the run's launch record carries**
(`bus_config` in `launch.json`) — the same policy the manager's reply verbs read
— blocking, through the **linked** `onemessagebus` rather than a spawned command
line.

Four decisions in it are worth stating.

**Three input forms, and the refusal names which one it came in.** The argument
words joined by one space, `--file`, or standard input when neither is given —
the invocation contract every task the consumer dispatches already spells out. A
blank question, and one carrying a NUL byte no frame can carry, are refused at
exit `2` naming the form, because a worker that piped an empty heredoc and one
that passed a blank argument look identical from the other side.

**Every refusal is made before anything is raised.** The question, the run
(`ONEPIPELINE_RUN_ID`, required), the asker (`ONEPIPELINE_CHANNEL_ASKER` —
unset means nobody, set and blank is a caller that meant to name one), what the
question is `about`, and the launch record whose policy it would be raised
under, are each checked first. A refused `ask` leaves the channel untouched.

**The reply window resolves in three steps**: `--timeout`, then the
`reply_window_seconds` the launch record's bus configuration names for the
`surfaces` queue — the longest, where several codecs serve it, so the question
waits at least as long as any listener the configuration expects a manager to
answer — then the bus's own default. `--timeout 0` is refused: no wait at all
is not a window. The window resolved is named on standard error beside the
correlation, before the wait, as `waiting up to <N> seconds for the reply`.

**An elapsed wait is never a ruling.** Standard output is the bus's one-line
answer verbatim and nothing else, because that is what an asker parses:
`{"answer":"reply",…}` at exit `0`; `timeout`, `abandoned` or `refused` at exit
`1`. A wait that elapses leaves the question standing and marks it abandoned,
exactly as the bus's own command line does, so a later listener of the same
asker takes it back; the correlation is named on standard error *before* the
wait, so a caller ended mid-wait still holds the token a manager answers by.

Driven end to end by `tests/e2e/ask.rs` against the compiled binary over a real
channel, with the manager's side played by this crate's own `next` and `reply`
verbs rather than by a double: a listener reads the frame's kind, source,
message, `blocking`, the asker the environment named and what it is `about`;
each of the three input forms raises the same question; each of the three
window resolutions is driven by a listener answering after a shorter window
would have elapsed, and held to the window the verb names — the flag's, the
longer of two `surfaces` codecs', and the bus's own default; an elapsed wait answers `timeout` at exit `1`
with the question still on the channel and marked abandoned; a question a real
validator declines answers `refused` at exit `1` carrying that validator's own
words; and every refusal — a missing `ONEPIPELINE_RUN_ID`, a blank asker, a
blank question in each of the three forms, a question file that cannot be read,
a NUL byte, an `--about` over 512 bytes or carrying a control character, a
`--timeout` of zero, and a launch record that cannot be read — exits `2` naming its cause over a channel that stayed empty.

One answer is **not** reachable through the binary and is named here rather than
left to be discovered: `abandoned`. It is the bus's answer to an asker whose
question was abandoned by something other than itself, and no verb of this
crate's abandons a third party's question — so there is no journey that can
produce it without a second implementation of the bus. Its exit code and its
rendering are held by `ask::tests::each_answer_renders_as_the_bus_prints_it`,
which reads each rendered line back as the bus's own `sdk_schema::Asked`. Should the channel grow a verb that abandons a
pending question, the journey that verb makes possible belongs here.
<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 88. A branch landed by hand had its body drafted by a second drafter in the consumer — OPEN

**Proposal (for the planner who owns the contract): add `onepipeline
publish-branch` and `onepipeline repo-recover` to the command surface — the
engine's drafter in front of the linked `onevcs` verbs an operator lands a branch
with outside a run — and retire entry 69's arrangement under which the consumer
host read the drafting task's literals out of this binary.**

```
onepipeline publish-branch <BRANCH> --repo <CHECKOUT|ALIAS> [--pr-author-graph <PATH>] [--no-draft] [ONEVCS-ARGS]...
onepipeline repo-recover <BRANCH> --repo <CHECKOUT|ALIAS> [--pr-author-graph <PATH>] [--no-draft] [ONEVCS-ARGS]...
```

A lifecycle node's closeout drafts its change request's body by running the
`--pr-author-graph` graph in the node's worktree and reading the body out of the
graph's retained member reports. `onevcs publish-branch` and `onevcs recover` — the
two verbs a branch is landed with outside a run — take `--body` / `--body-file`
and nothing that drafts one, so the consumer host re-implemented the drafter out of
band in 820 lines of shell (`ai-orchestrator/scripts/draft-pr-body.sh` and
`land-branch.sh`), reading this engine's opening sentence and ending vocabulary out
of the binary to stay in step. Two drafters reconciled by convention is the defect.
The drafter is this engine's — it owns the graph, the schema reading and the task
composition, and `onevcs` knows nothing of agent graphs — so the out-of-band entry
point is too, and the consumer's recipes become passthroughs.

**What this build does.** Both verbs live in `src/land.rs`.

- **The passthrough comes first.** Every argument but `--pr-author-graph` and
  `--no-draft` — which may sit anywhere before a `--` — reaches the linked
  `onevcs` verb unchanged and in order, and is parsed by that verb's own
  `onevcs::cli::Cli`. The verb is **called** through the library this crate
  already publishes through, never spawned. The report, the verdict and the exit
  status are that verb's, and a refused argument is its refusal, with its usage, at
  its code. Which options carry a separate value is read off the sibling's parser,
  so a `--title` reading `--no-draft` stays a title. This is the one place this
  binary exits with a code the contract does not assign: it is `onevcs`'s code,
  passed through unchanged, because the verb's answer *is* this command's answer.
- **The subject defaults to the owning run node's title.** With no `--title`,
  the verb looks for the one run node under the runs root whose journal records
  the branch — every session a node's dispatch opened on it, and every node the
  plan pins to it, which is how a retry carries a branch to its replacement — and
  hands the verb that node's title as its `--title`, the subject the run's own
  closeout would have used. A node dispatched more than once onto the branch is
  one owner, and so is a retry lineage, titled by its most recent node. No owner,
  more than one, an owner with no title, a title `Subject::try_from` refuses, a
  run journal that cannot be read, or a run root this build refuses whose journal
  names the branch leaves the verb its own default. Before it
  publishes, standard error says where the subject came from: `publishing under
  '<subject>' (from <run>#<node>)`, `publishing under '<subject>' (--title)`, or
  `publishing under onevcs's default subject (<why>)` — naming no subject there,
  because which commit supplies the default is `onevcs`'s ranking and is not
  repeated here. Driven by the journeys after
  `publish_branch_lands_an_owned_branch_under_its_owning_nodes_title` in
  `tests/e2e/out_of_band.rs`.
- **`--repo` takes a registered alias or a path.** The drafter needs a directory
  and the verb accepts an alias, so a value that is not a directory is resolved to
  its publication checkout through `onevcs resolve` — the resolution the loader
  already asks for a lifecycle node's repository (`src/destination.rs`, and why it
  is spawned there).
- **When a body is drafted.** Never for `--no-draft`, never where the caller
  passed `--body` or `--body-file`, and never where the identity publishes
  `local-direct`, which opens no change request for a body to describe. That
  workflow is read from the identity's **rules** (`onevcs rules check`), never
  from `resolve`'s registration field, or from the `--policy` a `publish-branch`
  was narrowed to. Rules this build could not read are drafted for: missing a body
  somebody wanted is the worse way to be wrong. Where a body would be drafted and
  no `--pr-author-graph` is named, the verb refuses at exit `2` before anything
  runs.
- **Where it is drafted.** In a **temporary detached worktree of the branch**,
  cut from the named checkout under the host's temporary directory. It is the
  checkout's own branch, or its origin's where only the origin carries it, which is
  where `recover` finds a preserved one. The worktree is removed **by path** with
  `git worktree remove --force` on every return and on a panic, never `prune`,
  which would sweep other stale entries that are not this verb's. The checkout
  itself, its worktree list included, is left as it was found. That holds for a
  landing ended by `SIGINT`, `SIGTERM` or `SIGHUP` mid-draft too, which no drop
  reaches: for the drafting turn's lifetime alone the verb holds a handler
  (`sys::on_interrupt`) that removes the worktree and the turn's directory,
  restores the signal's default action and sends the process that same signal, so
  it still ends of it with nothing landed. It is the only handler this crate
  installs, and a run's processes hold none. A signal the process was started
  ignoring stays ignored. On Windows nothing is held, so there a console's Ctrl-C
  mid-draft leaves the worktree named in the checkout's list — the one catchable
  ending not covered. `SIGKILL` cannot be caught on any platform.
- **What it is asked.** The task the lifecycle composes, with one substitution.
  Where the run path appends the node's rendered task, this appends what the branch
  says about itself: its name, its base — the origin's default branch: the
  checkout's record of the origin's `HEAD`, then what the origin advertises, then
  the one branch the checkout tracks there — and the full commit messages of
  `<base>..<branch>`, oldest first. It says those are a record of what was done
  rather than of why, so a thin `## Why` is correct and an invented one is not.
  There is no `## Change request` section and no `## Worker transcript` section,
  because there is no session and no run. The opening sentence is `DRAFTING_TASK`,
  byte for byte.
- **How it is read.** Through the same function the closeout runs,
  `lifecycle::draft`. One dispatch goes through the local executor, labelled with
  the `pr-author` persona and nothing of a run's. Every relayed report is retained
  under the drafting turn's own directory. The body is the first retained member
  result that both conformed to the schema and is non-empty. It is handed to the
  verb as its body.
- **A draft that cannot run never blocks the landing.** Whichever of the three
  endings the graph reaches — it could not run or did not succeed, the schema
  refused every answer, or an answer had nothing in it — standard error names it in
  the run path's own words: `the change request's body was not drafted: … (<ending>),
  so <branch> lands with no body`. Where a member died, a line per death comes
  first, giving `oneagentgraph`'s own `rule`, `cause` and `detail` and saying when
  it truncated the detail. The verb then runs with no body. There is no retry of
  this crate's own; the graph's schema retry budget is the only one.
- **The turn is spent before the push**, as the consumer's implementation accepts
  and its `docs/repo-lifecycle.md` explains: the body is an argument to the verb,
  and the verb is what pushes, so a branch the merge path then refuses has paid for
  a body nothing used.

**What the consumer reads out of this binary afterwards: nothing, for drafting.**
Its `just publish-branch` and `just repo-recover` become `onepipeline
publish-branch "$@" --pr-author-graph graphs/pr-author.yaml` under its
`config/onepipeline.version`, and entry 69's literals stop being a reader contract.

Driven end to end by `tests/e2e/out_of_band.rs`. Each journey runs the compiled
binary against a real repository registered with the real linked `onevcs`, over a
real origin on disk. The drafting graph is the document a closeout drafts with, run
by the deterministic `oneagentgraph` double the lifecycle journeys use, and `gh` is
doubled at `ONEVCS_GH`. The journeys:

- `publish_branch_lands_a_change_request_with_the_body_its_branch_was_drafted`,
  with `--repo` naming the alias. The change request opens with the drafted body
  and the caller's title. There is exactly one drafting turn, through the named
  graph, on a task holding the opening sentence, the branch, its base and its
  commit messages and neither run-only section. The turn ran in a detached worktree
  at the branch's own commit — recorded by the double while the turn ran — that is
  gone afterwards. The checkout's worktree list, status and `HEAD` are unchanged.
- `repo_recover_lands_a_preserved_branch_with_the_body_it_was_drafted`: the same
  through `recover`, for a branch `onevcs preserve` put on the origin.
- `repo_recover_drafts_only_where_publish_branch_would_and_lands_through_a_dead_draft`:
  through `recover`, `--no-draft`, a caller's `--body` and a `local-direct`
  identity spend no turn. A missing graph is refused. A member that died lands
  with no body and its ending named.
- `a_policy_narrowed_to_open_a_change_request_is_drafted_for`: a `local-direct`
  identity narrowed with `--policy change-open` is drafted for, because the
  narrowed policy opens a change request.
- `the_base_is_found_however_the_checkout_knows_its_origins_default`: the task
  names `origin/main` whether the checkout records the origin's `HEAD`, only the
  origin advertises it, or neither does and the checkout tracks one branch there.
- `a_branch_with_nothing_past_its_base_is_drafted_from_its_diff_alone`: the task
  says the diff is the only record, instead of listing no commits.
- `a_local_direct_identity_lands_with_no_drafting_turn_spent`: with and without a
  graph named, the branch lands on the base and no turn is spent.
- `no_draft_and_a_callers_own_body_land_with_no_drafting_turn_spent`: `--no-draft`,
  `--body` and `--body-file` each land with the caller's body, or none.
- `a_drafting_graph_that_ends_without_a_body_still_lands_the_branch`: a member
  that died, every answer schema-refused, and an empty answer each land with no
  body. Each names its ending on standard error, the death with its
  classification. No retry, and the checkout is unchanged.
- `a_draft_that_cannot_start_hands_the_landing_to_onevcs_and_says_why`: a
  `--repo` nothing resolves, a branch the checkout lacks, and a temporary
  directory the host refuses each spend no turn. Each names why on standard error
  and leaves the landing to `onevcs`, which refuses the first two and lands the
  third with no body.
- `a_drafting_worktree_that_cannot_be_removed_is_named_for_the_operator`: a
  drafter that left something undeletable costs the landing nothing. Standard
  error names the worktree, the checkout, the command that removes it, and the
  directory left to remove by hand.
- `a_landing_interrupted_mid_draft_takes_its_drafting_worktree_out_of_the_checkout`:
  a landing whose drafter is still holding its worktree is sent `SIGINT` to its
  whole group, as a terminal sends it, and `SIGTERM` and `SIGHUP` to itself alone.
  Each time it ends of that signal with nothing landed, the checkout's worktree
  list reads as it did before the landing, and the worktree and the turn's
  directory are gone.
- `a_landing_signalled_while_its_worktree_is_being_added_still_removes_it`: a
  real `post-checkout` hook holds `git worktree add` open while the landing alone
  is sent `SIGTERM`. The landing waits for git's add to finish, then takes the
  worktree back out, rather than removing nothing and leaving the entry git writes.
- `a_landing_under_nohup_drafts_and_lands_through_a_hangup`: started ignoring
  `SIGHUP`, a landing sent one mid-draft keeps drafting, lands with the drafted
  body, and leaves the checkout as it found it.
- `the_synopsis_the_register_proposes_is_the_one_the_binary_prints`: the block
  above is each verb's `--help` usage line, byte for byte.
- `every_argument_reaches_the_onevcs_verb_and_its_refusals_are_its_own`: an
  unknown argument and an unknown `--policy` value are refused by `onevcs`'s own
  parser at exit `2` with nothing drafted. A landing that would draft with no graph
  named is refused. A line interleaving both crates' arguments lands with the
  caller's title verbatim.

Each journey was seen to fail for its own reason against a build that dropped the
body, kept the worktree, ignored `local-direct` or the narrowed policy, kept a
death to itself, lost a way of finding the base, dropped the empty-branch
sentence, ignored a caller's body on `recover`, hid why a draft could not start,
swallowed a worktree it could not remove, left an interrupted draft's worktree in
the checkout's list, released its lock before git's add finished, handled a
signal it was started ignoring, or printed a synopsis other than the one above.

## 89. A due slot the sweep could not maintain is silent, and `unavailable` has nowhere to be read — RESOLVED

**Ruling: approved as implemented. A `pool-maintenance` record is journalled when
some slot `ran`, is `unavailable`, or is `broken`, or when some identity was
`claimed` or failed; `not-due` and `in-use` stay silent beside
`no-maintain-command` and `no-slots`.** The planner who owns the contract gave two
reasons: `unavailable` is the per-slot form of the `claimed` the contract already
records, since it arises only for a due slot, and a silent `broken` would leave
nothing telling an operator that a slot needs a person. `docs/contract.md`'s
pool-maintenance paragraph now states both halves, and the planner also confirmed
the closing paragraph below: no declared document changed shape, so no schema
version or golden is owed.

**Proposal as it was put (for the planner who owns the contract): amend the pool-maintenance
line's record clause so a `pool-maintenance` record is written when some slot
ran, **some due slot could not be maintained** — `unavailable` or `broken` —
some identity was `claimed`, or one failed; and so the silent set is
`no-maintain-command`, `no-slots`, `not-due` and `in-use`.**

The linked `onevcs` release splits what was one answer in two. `SlotOutcome`
gains `Unavailable { holder }` — a healthy slot something else holds right now,
which a later sweep finds clear — and `Broken { reason }` is narrowed to a clone,
worktree or record that is not usable and that nothing waiting clears. That is
the distinction a consumer reads breakage off, and it is why this crate phrases
the two apart (`kept: busy — …` against `kept: broken — …`) rather than
rendering both as a reason a reader has to classify.

The contract's record clause predates that split and reads:

> only when some slot ran or some identity was `claimed` or failed; nothing is
> written when every identity answered `no-maintain-command`, `no-slots` or
> `not-due`.

Two things about it. Its clauses are **not complements** — `in-use` and `broken`
appear in neither list, so which of the two decides them is not stated — and
`unavailable` did not exist when it was written. Compiled as the positive clause
states it, a sweep that came up due, met a slot something held, and maintained
nothing writes nothing at all: the outcome is answered by the sibling, phrased by
this crate, and then reaches no reader, because `results` renders the last record
and there is none.

**What this build does.** `Maintained::is_recorded` records a `Slots` outcome
where some slot `Ran`, is `Unavailable`, or is `Broken`. `NotDue` and `InUse` stay
silent beside `NoMaintainCommand` and `NoSlots`.

The reasoning is a symmetry the contract already contains. `claimed` — another
`pool maintain` holding the whole identity — **is** recorded, and it is exactly
"a maintenance this sweep meant to do and did not"; `unavailable` is that same
fact one level down, at a slot rather than an identity, and it arises only where
the slot came up **due**, so it is not the common case a record of it would be a
record of nothing. `broken` is the other half: since the sibling narrowed it,
nothing else anywhere tells an operator that a slot needs a person, and a silent
`broken` is a pool quietly losing a slot per identity. `in-use` stays silent on
the opposite ground — a session working in a slot is the pool being used, which
is what the pool is for and the common case on a busy host.

Driven by `tests/e2e/maintenance.rs`'s
`a_slot_another_process_holds_is_busy_and_one_whose_worktree_is_gone_is_broken`,
over both loud answers and neither of them forged. It takes the slot's occupancy
lease the way `session_reuse.rs` takes a run root's — no verb of the sibling's
holds one past its own exit — and drives the compiled binary through a sweep that
finds the slot due and meets that lease: the record carries `unavailable` with the
holder, carries neither `broken` nor `ran`, `results` says `kept: busy — …` and not
`kept: broken`, nothing ran, nothing was stamped, and the sibling still calls the
slot `idle`. Released, the next sweep takes the slot and maintains it. Then the
slot's worktree is removed — a scratch directory cleaned out, a clone that never
finished — and the next sweep due records `broken`, naming the worktree, with
`results` saying `kept: broken — …` and not `kept: busy`. `tests::a_sweep_is_recorded_where_something_ran_or_a_due_slot_could_not_and_never_otherwise`
holds the silent set beside it, and it was seen to fail against the build that
recorded only a slot that ran — which is the build this entry is about.

**Were the proposal declined**, the phrase would exist and be reachable by
nothing: the journey could still show the pass met the slot and kept it — no
command ran, no stamp, the slot still `idle` — but not which outcome the sibling
answered, since neither `unavailable` nor `broken` would be on any record. That
is the cost of the narrower reading, stated so the owner is choosing rather than
discovering it.

**Put to the owner twice and unanswered.** The node that opened this entry asked
over the run's planner channel at correlation
`c-6a04137e944f1cfd9f964acfaf54279b`, with a 120-second window, and again at
`c-f9ad62d9b1ed68adacd920d7061348b0`, with a 900-second one, naming the three
options above. Both returned `timeout`, and the ruling at the head of this entry
was delivered afterwards, into the dispatch that followed.

**No declared document's shape changed with it, so nothing here is owed a schema
version or a golden.** Worth writing down, because the opposite is the natural
assumption about a change that puts a new word on a record. The
`pool-maintenance` payload is registered at `SchemaId::literal("agent",
"pipeline.pool-maintenance", 2)` and generated from `payload::PoolMaintenance`,
which carries the slot outcome as `MaintainedAnswer::Outcome { outcome: Value }`
— an opaque value, deliberately, for the reason the directive over it gives: a
restatement would be a second copy of the sibling's vocabulary to drift. So a new
variant arriving in that vocabulary is invisible to the document, and the change
that added it touches no file under `schemas/`, `tests/golden/`, `src/payload.rs`
or `src/event.rs`. Bumping that id to `3` would announce a change no consumer can
observe. What the read side owes instead is proof that a record written before
the vocabulary existed still reads, which
`maintenance::tests::busy_is_not_broken_and_a_record_written_before_the_vocabulary_still_reads`
gives by parsing such a payload verbatim rather than round-tripping today's type.

## 90. The branch-name template's launch-config key arrived at version 11, not the 10 its contract names — RESOLVED

**Ruling: `branch_template` is a key of launch-config `schema_version: 11`.** The planner
who owns the contract ruled it over the run's channel while this build was being written:
Contract 4 of project `human-readable-branches` was written before #495 shipped launch-config
version 10, and its intent is *the next launch-config version*, which is now 11.
`docs/contract.md`'s branch-names paragraph and its block say 11.

Contract 4 states the key as one of launch-config `schema_version: 10`, on the premise that
this build wrote 9. It did not: #495 had already moved `LAUNCH_CONFIG_SCHEMA_VERSION` to 10
for `node_sets` and `dag_sets`, released in 0.47.0 with `tests/golden/launch-config-v10.json`.
Adding the key at 10 would have made two documents declaring 10 — one that 0.47.0 reads and
one it refuses as naming an unknown field — which is the ambiguity a version exists to
remove, and the reason every key here is keyed to the version that added it.

**What this build does.** `LAUNCH_CONFIG_SCHEMA_VERSION` is 11, `tests/golden/launch-config-v11.json`
pins its shape, `tests/golden/launch-config-v10.json` stays as an earlier version this build
still reads, and a document declaring 10 or below that names `branch_template` is refused by
the key's name, pointed at 11. `tests/contract.rs`'s
`the_branch_name_template_is_what_the_contract_names` drives the block, and
`tests/e2e/branch_template.rs` drives the refusal through the real binary.

## 91. A dispatched task with no acceptance criteria was dispatched, and C6b now refuses it, a breaking change — RESOLVED

**Ruling: C6b is part of the contract, on the user's ruling relayed by the manager of run
`task-templates`, and it is breaking on purpose.** A task without acceptance criteria is one no
judge can hold to anything, so every host's task template must produce them; this crate
guarantees that and nothing more about a task's shape.

**What diverged.** The approved contract names *What/Why/Acceptance-criteria task prose* as the
node shape, and the loader held a task only to being non-blank: a node whose task carried no
`## Acceptance criteria` section loaded, dispatched, and was judged against nothing, while the
rendering that places an amendment quietly created the section such a task lacked.

**Why it is breaking.** A plan that loaded under 0.48 is refused at `start` and `plan check`
when an agent node's or agent step's task breaks C6b; a run launched before it whose graph holds
such a node that is not settled `done` is refused by `adopt`; and an `add`, `retry` or `requeue`
stating such a task is refused where it was applied before. Nothing is repaired on the author's
behalf, because a section the engine wrote would be a bar nobody set. Pre-1.0 that is a minor
release, driven by a `feat!` commit.

**Two manager rulings inside it**, relayed while it was built: a `kind: human` **step** is exempt
exactly as a `kind: human` node is, since nothing is dispatched for either and no judge reads a
bar off either; and `adopt` skips a node settled `done`, since it is never dispatched again, while
a `failed` or `cancelled` node, which a retry or requeue re-dispatches with its stored task, is
held to C6b with everything else.

**What this build does.** `onepipeline::plan::check_criteria` is the one implementation, public
because `op-task-templates`' `template check` applies the same rule to every rendering. The
loader runs it after the shape rules, so a node missing its task is still told that; an edited
graph is not re-checked as a whole — only the node an edit states — so a live run's later edits
are not held hostage to a task it was launched with. `tests/contract.rs`'s
`c6b_is_what_the_contract_names` reconciles the block against the function, and
`tests/e2e/criteria_rule.rs` drives each load path and each edit through the binary over a real
`local-md` store.

C6b is fixed once the plan runs: `op-task-templates`, the onepipeline-ui node and the
ai-orchestrator nodes restate it, so a change to it is a proposal to the manager, never an edit
here.

## 92. A landed retry's earlier attempts are told to `onevcs`, and an idle driver retires what holds no work — OPEN

**Proposal: two pipeline kinds, `branches-superseded` and `branches-retired`; one
post-launch verb, `onepipeline supersessions <RUN> [--record] [--json]`, with its SDK
function; and a retirement pass inside the idle pool-maintenance sweep.** For the planner
who owns the contract. It would change three places in `docs/contract.md`: the merged
stream's closed list of this library's own kinds, which gains the two below; the
pool-maintenance paragraph, which gains the pass; and the post-launch verbs paragraph,
which gains the verb and its function. `docs/contract.md` is unchanged until that ruling.

`onevcs` 0.34.1 carries branch retirement: `record_supersession(&Supersession)` and
`retire_finished(&Providers, &RetirePass) -> RetirementPassReport`, with `BranchRef` naming
what a pass leaves alone. That library chains the sessions cut onto one branch itself, so
an earlier attempt on the **same** branch as the retry that landed needs nothing more. An
attempt on a branch of its own is different: to `onevcs` it is unpublished work of unknown
value, and only the run's journal knows a retry of it landed. The shapes are that crate's,
and this build restates none of them.

**Recording at the landing.** When a node lands — a publication closeout settling
`merged`, a planner `settle` carrying a `landing`, or a relayed `merge-completed` — the
engine walks its lineage root first through the journal's retry edges and, for every
earlier attempt whose recorded branch (its settlement's, else its `session-opened`'s) is
non-empty and differs from the landed node's, calls `onevcs::record_supersession` with
`repo` the landed node's repository, `branch` the attempt's, `superseded_by` the landed
branch, `landing` the landing commit — or the change request's URL where no commit is
recorded — and the labels `run`, `node` (the attempt) and `superseded_by_node`. It is
asked once per lineage per driver, seeded from the journal, and from a `reply` that
applied a `settle` with nothing driving the run. The call is idempotent in `onevcs`, and a
refusal never changes the settlement: it is journalled and the run moves on.

**`branches-superseded`**, labelled with the run alone, written when a lineage had any
attempt to record: `{"node": <the landed node>, "landing": <what onevcs was told>,
"superseded": [{"node", "branch"}], "failed": [{"node", "branch", "error"}]}`.

**The backfill verb.** `onepipeline supersessions <RUN> [--record] [--json]` reads the
run's journal and nothing else — no launch record, checkpoint or result — so it needs no
live driver and answers for a settled run whatever else of its store survives.
Without `--record` it prints each landed lineage with earlier attempts, its landing, and
each superseded `(node, branch)` pair with whether the journal already records it. With
`--record` it records each pair the journal does not, through the same function a driver
calls, and appends the same `branches-superseded` per lineage that had one; so a second
`--record` records nothing new. It exits `0` when it answered or recorded, nothing to
record included; `2` for a refused invocation, such as an unknown run or one whose
journal is missing or holds no record this build reads; and `1` when
`onevcs` refused a record, naming the refused branches — on stderr, with what `onevcs`
answered for each, whichever form stdout is in. `--json` prints one object on stdout:
`verb_json_fields` below, `mode` being `answer` or `record`, and each of its `lineages`
carrying `verb_json_lineage_fields`. Until the ruling the verb is the binary's alone —
its body is crate-private, as `ask`'s and `publish-branch`'s are, because the post-launch
verbs paragraph names every function `onepipeline::verbs` publishes and this one is not
named there yet. The proposal is that the SDK then carry `supersessions(&RunPaths, Mode)
-> Result<Supersessions>`, rendered by `render_supersessions` and
`render_supersessions_json`, with an `exit_code` on the answer, and that
`tests/parity.rs` hold the binary to it.

**The retirement pass.** The idle pool-maintenance sweep, after `pool_maintain` for each
registered identity, calls `onevcs::retire_finished(&providers, &RetirePass { scope:
Scope::Repo(identity), exclude, dry_run: false })`. `exclude` is every `BranchRef` a node
of this run in a live state names — pending, ready, running, and the held states
(waiting, blocked, parked, complete-but-draft) — by each of `excluded_by` below: its
`branch`, its `resume.branch`, or its current dispatch session's branch. A node naming a
repository is excluded in the identity that repository resolves to. A node naming a branch
and no repository is excluded in every identity, and so is one whose repository does not
resolve, with the resolution's failure said on the driver's stderr. The pass keeps the sweep's cadence, its idle and room checks
and its schedule, and adds no configuration key. It acts **host-wide**, on branches other
runs left behind, which is intended only because `onevcs` retires nothing but a branch
whose every copy is proved to hold no work beyond its base; the engine adds no retirement
logic of its own.

**`branches-retired`**, labelled with the run alone, written once per sweep and only
where a branch was retired or a pass failed: `{"retired": [{"identity", "branch",
"class", "proof", "trigger"}], "failed": [{"identity", "branch"?, "error"}]}` — each
retired entry is the report's own, `class` and `proof` as `onevcs` serializes
`RetirementClass` and `RetirementProof`, and `trigger` the `pass` that library stamps
`retire_finished` with; a failed entry names the
branch where one branch's deletion did not finish and omits it where the whole identity's
pass failed. A failed pass never fails the run. Entry 97 adds the optional `cut_short`, the
pass a closing driver stopped at an identity boundary.

**A node pinned to a branch a pass retired still dispatches**: `onevcs` cuts the named
branch fresh from the base.

**The maintenance record beside it.** The `pool-maintenance` record the same sweep journals
for its maintenance pass is written on entry 97's condition, which since `onevcs` 0.50.0
also covers an identity answered `maintenance-unreadable`, and its per-identity payload is
that library's report unchanged, each `ran` slot carrying its `disk`.

Driven end to end by `tests/e2e/retirement.rs` against the linked `onevcs` over real git
and a bare origin: the recording on each of the three landing paths, with the first
attempt's branch then classified `superseded-with-changes` by that library while it still
differs from the base and `retirable` once the base carries it; a lineage retried twice
recording both earlier attempts root first; a `settle` applied by a `reply` with nothing
driving the run, and one a dead driver's queue held applied by the `reply` that takes the
run over, each recording there; a refused recording
journalled with the settlement unchanged; a same-branch retry recording nothing; the
backfill verb's three exits, both output forms and its idempotence; the pass retiring what
other runs left while keeping the slot, with the `trigger` it journals the one `onevcs`
recorded; leaving every branch a live node names and every branch holding work; a deletion
the origin refuses journalled against its branch; failing without failing the run; and a
retired pinned branch cut fresh. A repository that stops resolving under a live run is held
by `src/maintenance.rs`'s unit tests alone, because `start` refuses one that does not
resolve and `onevcs` has no verb that unregisters one.
`tests/contract.rs` holds the kinds below to `PipelineKind` and the verb to the binary's
parser; `src/supersession.rs`'s and `src/maintenance.rs`'s unit tests hold the field lists
to the payload and answer types that write them, `supersession_labels` to the label keys
`onevcs` is given, and `excluded_by` to the means the
exclusion is built from.

```json
{
  "event_kinds": ["branches-superseded", "branches-retired"],
  "branches_superseded_fields": ["node", "landing", "superseded", "failed"],
  "branches_retired_fields": ["retired", "failed", "cut_short"],
  "supersession_labels": ["run", "node", "superseded_by_node"],
  "retired_entry_fields": ["identity", "branch", "class", "proof", "trigger"],
  "verb": "supersessions",
  "verb_flags": ["--record", "--json"],
  "verb_exits": {"answered_or_recorded": 0, "onevcs_refused": 1, "refused_invocation": 2},
  "verb_json_fields": ["run", "mode", "lineages"],
  "verb_json_lineage_fields": ["node", "branch", "repo", "landing", "superseded", "to_record", "recorded", "failed"],
  "excluded_by": ["branch", "resume.branch", "session"]
}
```

## 93. The write-back keeps a record of what it put on the board, beside the run — OPEN

**Proposal (for the planner who owns the contract): the settlement write-back keeps a
**landed baseline** in the run's directory, `writeback-landed.json` — per lineage, what this run
last put on the board — seeded from the launch's own read before the first projection,
advanced per item only by writes that landed, and read by every later driver, a driver of a
later build adopting the run included. Every projection carries the difference from it
(entry 73), so no attempt copies the whole project and none reads the project's page of
tasks.** It changes no sentence of the contract: the contract names no state the write-back
keeps, and this is the engine's own run state — what its own writes and its own launch read
put on the board — never a cache of the store, and it **never feeds scheduling**. It does not
break `onetaskgraph`'s no-persistence invariant, which binds that library, not a consumer's
record of its own writes.

Why: a driver that knew nothing of what had landed could only copy everything — on every
fresh launch, every `adopt`, and after every failed attempt — and that is where a run's
GraphQL allowance went (entry 73 has the figures). The launch had already read every item the
first projection re-read; the previous driver had already written what the adopting one
re-copied; and the attempt after a failure needs only what that failure lost.

What this crate does now is the block below, and the block is the source.

**The shape.** Version 1, JSON, rewritten atomically. `project` is the qualified project id the
run projects onto; `project_metadata` holds the engine-owned project keys as last projected;
`items` is keyed by **lineage root** (entry 80), each naming its destination item's qualified
id, its title, the lowercase hex SHA-256 of its body's UTF-8 bytes, the word last landed —
`null` for an item seeded from a read, the one case the engine did not itself write the word —
its engine-owned metadata, the qualified tickets it delivers, and the lineage roots it depends
on. **Only engine-owned `onepipeline.*` keys are kept**, under the ownership rule in
`src/writeback.rs`: no labels, no foreign metadata, and no project title or description. A read
refuses a file of another version, of another project, naming a destination that is not a
qualified id or a digest that is not one, or holding a key the engine does not own — each said
on the driver's standard error — and then proceeds as if there were none.

**Seeded, advanced, read.** `onepipeline start` seeds it from the plan read it launched from:
every task's destination id, title, content, engine-owned keys, `delivers` and edges, as the
store answered them. Each write that lands — a targeted update of one item, or the copy creating
one, which records the item it created — advances that item to what it wrote, the moment it
lands, so an attempt that fails part-way leaves only what did not land for the next —
except a deliverer whose tickets the store could not keep in step, which stays unlanded so the
next attempt carries it again. A lineage it does not hold — every lineage of a run an older build
started, whose directory holds no file — is read once by its own id and compared against that
read; an item that says what the run would write is recorded as read and not carried. A read of
one task does not answer its edges, so a lineage that has any is carried all the same — its
update names its edges, and the store sends only their difference — and its baseline entry is what that update
landed. A stop's
release reads it in the stopping process and advances it by what the release wrote.

**Member creation does not read or write the project item.** Since onetaskgraph 0.11.0,
`CopyScope::MembersOnly` resolves the counterpart using the shadow project's origin alone.
The ordinary shadow carries no destination fields to restate. A typed no-project-counterpart
refusal naming a routed destination falls back to a full member copy for its initial project
creation, after one read restates the home. Other errors propagate. Settlement updates keep
projecting status. An engine-owned project key whose value
moved is written by itself (`set_project_metadata`), and `project_metadata` advances as each lands.

**One page read remains, and it is the copy's own.** When a copy *creates* an item — the one an
`add`ed node needs — `onetaskgraph`'s `Engine::copy` first looks for an item already recording
that origin (`engine/copy.rs`, `target`, rule 2: `scan` over `query_tasks`), so a retried
creation never mints a second item. No `CopyRequest` field skips it, and `copy` is the only
creation path the engine offers, so onepipeline cannot remove it without re-implementing the
copy; the planner ruled it stays, and the creation path that skips the scan is a follow-up for
`onetaskgraph`. It appears only in an attempt that creates an item, at most once per item
created, inside that attempt's `project-copy` call; an attempt that creates nothing reads no
page of tasks, and no line's `calls` names `task-list`.

`writeback::tests` deserializes `example` through `LandedBaseline`, the type that writes the
file, and serializes it back byte-equal, and holds each refusal. `tests/e2e/writeback_projections.rs`
drives the compiled binary: the file seeded at launch before the first projection and holding
exactly this shape, advanced only by what landed, read on an `adopt`, and absent on a run an
older build started.

```json
{
  "landed": {
    "file": "<run dir>/writeback-landed.json",
    "schema_version": 1,
    "written": "atomically, rewritten whole",
    "seeded_from": "the launch's own plan read, before the first projection",
    "advanced": "per item, by a write that landed, never before",
    "read_by": ["every driver of the run, an adopting one included", "a stop's release"],
    "feeds_scheduling": false,
    "missing_or_unreadable": "each lineage it would have named is read once by its own id",
    "keeps": {
      "metadata": "engine-owned onepipeline.* keys only",
      "never": ["labels", "foreign metadata", "the project's title", "the project's description"]
    },
    "example": {
      "schema_version": 1,
      "project": "plans:writeback-quota-plan",
      "project_metadata": {"onepipeline.concurrency": 2, "onepipeline.schema_version": 3},
      "items": {
        "build": {
          "destination": "plans:writeback-quota-plan/002-build",
          "title": "Build the thing",
          "content_sha256": "8a5edab282632443219e051e4ade2d1d5bbc671c781051bf1437897cbdfea0f1",
          "status": "done",
          "metadata": {"onepipeline.id": "build", "onepipeline.node": "build-2", "onepipeline.supersedes": ["build"], "onepipeline.persona": "engineer"},
          "delivers": ["tickets:board/build"],
          "depends_on": ["design"]
        },
        "design": {
          "destination": "plans:writeback-quota-plan/001-design",
          "title": "Design it",
          "content_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
          "status": null,
          "metadata": {"onepipeline.id": "design"},
          "delivers": [],
          "depends_on": []
        }
      }
    }
  }
}
```

## 94. Task templates are registered, layered and checked here, and three rulings moved what C4 and C7 stated — RESOLVED

**Ruling: C4, C6a, C7 and C8 are part of the contract, on the user's ruling relayed by the
manager of run `task-templates`, and `docs/contract.md` states them beside C6b.** A task's
shape is a template its host owns. This crate registers and layers the names, states the
resolved template as onetaskgraph's C3b loader document, and checks. It never renders into a
store, and onetaskgraph never calls it. The one template it embeds is `plan-task`'s base,
`src/templates/onepipeline/plan-task.md.j2`.

**Three manager rulings made while it was built**, each relayed over the run's channel:

- **The two launch-config keys are at schema 12, not 11.** C4 and C7 placed `template_root`
  and `require_rendered` at launch-config `schema_version: 11`, written when this build wrote
  10. Entry 90's `branch_template` had since shipped at 11, so adding keys there would have made
  two documents declaring 11: one a released build reads, and one it refuses. The ruling is
  the version one above the highest any release shipped. `LAUNCH_CONFIG_SCHEMA_VERSION` is 12,
  `tests/golden/launch-config-v12.json` pins it, and versions 1 to 11 load as they did.
- **A node on a board that keeps no answers is placed there as its bytes, not by `onetaskgraph
  project copy`.** The criterion named a `github-projects` loopback fixture. This repository has
  none; the only one is inside onetaskgraph's own test suite. The ruling substitutes
  `crates/testfakes`' `scripted-source`, a real onetaskgraph source over the subprocess plugin
  protocol that keeps no answers beside an item. A second ruling then followed: onetaskgraph
  0.2.47's `project copy` writes a copied item's content trimmed, which drops the final line
  break every `plan-task` rendering ends with. So the journey writes the item onto that board
  byte for byte and shows it accepted, then one interior line changed and refused. The trim is
  onetaskgraph's defect, and an onetaskgraph node is fixing it. It was not loosened here.
- **C7 stays exact.** The body check digests the stored content through onetaskgraph's own
  published `body_digest`, so the digest has one definition.

**Where C8 is narrower than it reads.** `--template FILE` names the explicit layer for the one
name a verb acts on. `template list` reports every name, so it takes no `--template`. With
several `--repository` origins and no `--repo`, the working directory is the checkout, which is
what *the single* origin's rule leaves. A lifecycle node's repository layer, at plan load, is
the publication checkout `onevcs resolve` reports. Where that cannot be resolved under
`require_rendered`, the node is refused rather than loaded unchecked.

**What this build does.** `onepipeline::templates` holds the names, the rules and the answer
types. `onepipeline::verbs` holds `template_list`, `template_resolve` and `template_check`, and
their renderers. `start` and `plan check` read the root and the check. `tests/contract.rs`'s
`the_task_templates_are_what_the_contract_names` reconciles the block. `tests/e2e/templates.rs`
drives every verb, and the seam through the released `onetaskgraph` the justfile installs at the
release the lock links, over a real `local-md` store.

## 95. A supervisor's two most frequent reads needed a shell filter and a redirect to be one command — OPEN

**Proposal (for the planner who owns the contract): the views line reads `status [--providers] [--no-providers] [--json]`,
entry 58's `watch` takes `--log PATH`, and the verbs paragraph names
`Status::render_without_providers` and `Status::render_with_providers` beside `render_status`.**
`--json`, which requires a run, joined the line with entry 103 and is stated in the contract
itself.

**The provider report is no longer the default (plan `dag-run-load-speed-2026-11-06`, the
breaking change of `engine-run-reads`).** By default `status` neither asks for nor prints the
report, because a reader of one run paid over twenty seconds for it whatever the run's size,
and under load that sweep timed out and made a healthy run look broken. `--providers` asks for
it and prints the `providers:` line where it was always printed. `--no-providers` stays accepted
and changes nothing. Naming both is refused. `verbs::render_status` keeps its signature and
renders the default text, the same as `Status::render_without_providers`;
`Status::render_with_providers` renders the report. `verbs::status(root, Some(run))` keeps its
signature and reads the run through its checkpoint, as the binary already did, so
`RunStatus.view` holds the run's whole state and no event of its history;
`verbs::status(root, None)` is unchanged. The surfaces this breaks are the default text of
`onepipeline status`, the meaning of `verbs::render_status` and the contents of `RunStatus.view`.
`onepipeline host` is unchanged.

Why: a supervisor approves the commands it runs against an allowlist, and both harnesses it
runs under — Claude Code and Codex — match a rule only against a command they can parse as
plain simple commands. The two reads a manager makes most were prescribed as shell: `status
RUN` piped through `sed '/^  providers:/,$d'` to cut the host's provider report, and `watch`
redirected into a file so a block-buffering pipe could not make a quiet run and a dead one read
alike. Codex will not split a script carrying a redirect, a variable or a substitution, so each
was one command no rule matched, and the permission classifier was asked — and often refused —
on the commands run most. The user ruled that the engine absorb both shapes as flags rather
than the host as a wrapper script.

**`status [RUN] --no-providers`.** The `providers:` report, and everything it contributes, is
left out, and `oneagentgraph health` is not asked at all, as it is by default. Every other line
is byte-identical to the view `--providers` prints, in the same order and on the same stream — the unread-planner-update
line and the `free space:` lines above the cut included. Given no run the listing carries no
provider report either way, so the flag leaves it as it is. The library renders it with
`Status::render_without_providers` and the report with `Status::render_with_providers`, methods
rather than more `render_` functions, because the verbs paragraph names every function `src/verbs.rs` publishes and is not this repository's
to amend.

**`watch RUN ... --log PATH`.** Every human line the watch would have written to standard error
is appended to `PATH` instead, each flushed as it is written, and none reaches standard error.
The file is created when absent and never truncated, so a watch re-armed from the previous one's
cursor appends to the same log. The NDJSON records on standard output, the exit statuses — `0`,
`3`, `4`, `5` and `6` — and the ending line's text and cursor are exactly what they are without
the flag. A path that cannot be opened for appending is refused before the wait starts, with
the refusal exit `2` and a message naming the path; a write to the log that fails mid-watch
ends the watch as a broken standard error already does, refusing with `2` and writing no
further record to standard output.

`tests/e2e/views.rs` and `tests/e2e/watch.rs` drive the compiled binary through both, and
`tests/parity.rs` holds `Status::render_without_providers` to the binary's output.
`tests/contract.rs`'s `the_supervision_flags_are_what_divergence_95_and_the_readme_name` holds
this entry's flags, renderer and exit statuses, and the README's `status` flags, to the code,
and `the_divergence_entry_proposes_exactly_the_flags_this_build_offers` in `src/watch.rs` holds
entry 58's synopsis to `watch`'s.

## 96. A decision about a node a committed edit removed stayed pending for the life of the run — RESOLVED

**Ruling: when a committed edit drops or supersedes the node a pending decision surface is
about, the engine answers that surface, on the ruling of the manager of run
`manager-wake-deadline-2026-09-29`.** It appends an answer carrying the surface's correlation,
through the same reply record a verdict or a finding's answer is appended to, with a reason
naming the edit that removed the node. The surface then leaves both waiting and pending, so
`blocking_surface` no longer counts it, `watch --until surface` does not return on it, and
`status` no longer reports the run as held on it. The answer is recorded once, and never for a
surface about a node still in the graph. `docs/contract.md`'s Channel paragraph carries it as
"A decision about a node a committed edit removed is discharged by that edit".

**What diverged.** Issues #510 and #515. The Channel paragraph has a `retry` take the node it
supersedes out of the graph in the same edit, and a `drop` does the same, but nothing answered a
blocking surface about that node: a worker asked about its node, the manager answered by
retrying it, and the question stayed pending. `watch --until surface` returned on it every time
it was asked and `status` kept asking for it, while the replacement worked. Entry 39's finding
rule had closed the one case where the removal was the edit the surface asked for; this is every
other surface whose node left.

**How a surface names its node.** By its `workstream`: `onepipeline ask --about NODE` has the
bus stamp it there beside the question's correlation, a reconciler finding carries it with a
stable correlation, and a `finding` command's `id` lands there with no correlation at all.

**A second ruling, for the surface with no correlation**, relayed by the same manager while this
was built: a blocking `finding` a watcher raised about the node has nothing a reply could be
bound to — a reply carrying no correlation is a verdict for whichever listener reads next — and
it must not stay standing either. So it is marked abandoned by its own id, which is the mark
every reader of what is standing already consults, and no correlation is minted for blocking
findings to get there. Nothing records a reason for it: the abandon mark carries none.

**One consequence, as entry 39's had.** An envelope's commands are committed before its verdict
half is delivered, so a `reply --correlation C` carrying the `retry` or `drop` of C's node finds C
answered by its own edit. That verdict is appended beside the answer rather than refused,
decided from the envelope's own commands exactly as a finding's is. Every other verdict naming
an answered question is refused as it was.

**What this build does.** `src/discharge.rs` holds the rule, called by both writers of the graph
beside the finding rule. Nothing published moves: the answer is the `agent.queued-reply@1` a
verdict is appended as, the mark is the one `agent.planner-surface@1` already declares, and
neither schema changes. `tests/e2e/live_edit.rs`'s
`a_decision_about_a_node_an_edit_removed_is_discharged_by_that_edit` drives a `retry` and a
`drop`, each discharging a question and a blocking `finding` raised under no correlation, beside a
question and a finding about a node still in the graph that stay standing, and the bound verdict,
through the binary, and
`tests/contract.rs`'s `a_decision_about_a_removed_node_is_discharged_by_that_edit` holds the
contract's sentences and this entry's.

## 97. A closing driver waited for its whole maintenance sweep, so a settled run returned late — RESOLVED

**Ruling: a driver closing out stops its idle-maintenance sweep at the next identity boundary,
and journals the pass it cut short with a `cut_short` key naming the identities it never
reached; on the ruling of the manager of the plan that carried this change.** Nothing is handed
to a detached process that outlives the run: a thread cannot outlive its driver process, and a
detached pass would duplicate the host's own hourly sweep and bring back the overlapping passes
that sweep's single-flight lock removed. Other drivers' idle passes and the host sweep pick up
whatever a cut-short pass left due. `docs/contract.md`'s pool-maintenance paragraph carries it
as "a driver closing out stops it at the next identity boundary".

**What diverged.** The paragraph said "a driver closing out joins it", and the sweep checked
for nothing between identities, so a run settling during a sweep waited for every remaining
identity — its pool maintenance, then its retirement pass — before it wrote its result, fired
its hooks and returned. On one host a run settled its only node at 13:30:59 and wrote its result
at 13:48:41, with `status` still naming the maintenance started at 13:09:48.

**The behaviour.** The sweep thread shares a stop flag with the driver; `Maintenance::close`
and the sweep's drop raise it before they join. The maintenance pass and the retirement pass
read it before beginning each identity, and only there, so the identity in progress runs to
completion — its `pool_maintain`, or its whole `retire_finished` with every compare-and-delete
and lease in it — and nothing is interrupted inside a library call. A maintenance pass cut short
begins no retirement pass. The thread still hands both reports back over the loop's channel,
`close` drains and journals them, and the marker is taken back. Nothing about when a sweep
starts moves: not the pacing, not the idle test.

**The record.** Declared once, in `src/payload.rs`, as one optional key on the two existing
documents, `agent.pipeline.pool-maintenance@2` and `agent.pipeline.branches-retired@2`; no event
kind is added. `cut_short` is `{"reason", "unreached"}`: `reason` the closed word
`driver-closing` (`CutReason`), and `unreached` a non-empty array of identity keys, spelled as
the record's `identity` fields are, in the sorted order the sweep visits — exactly the
identities that pass never began. The identity in progress is an ordinary entry and never
unreached. A pass that visited every identity carries no key and is written or withheld as
before; a pass cut short is written even where it would record nothing otherwise. Where the
maintenance pass was cut short, `branches-retired` is written with empty `retired` and `failed`
and every enumerated identity unreached; where the identities could not be enumerated, the
`error` record is written with no `cut_short`. `results` renders the cut on the
`pool-maintenance` lines it prints. Reversing this costs one optional key on two documents.

**Since `onevcs` 0.50.0: one more record condition, and the freed bytes.** A proposal to
the planner who owns the contract, carried by the plan that linked that release;
`docs/contract.md`'s record clause is unchanged until that ruling. That release runs the
maintenance command a repository declares in its own `onevcs.toml`, read from its
publication checkout's base, before the host's `maintain`; a declaration it cannot read runs
nothing and answers `IdentityOutcome::MaintenanceUnreadable`. So a `pool-maintenance` record
is journalled when some slot `ran`, is `unavailable` or is `broken`, or some identity was
`claimed`, failed, or answered `maintenance-unreadable` — the last because that repository's
cleanup has stopped and nothing else would say so. A pass in which nothing ran and nothing
went wrong still writes nothing. The per-identity payload is still the sibling's own
`IdentityOutcome` as it serializes it, so the new outcome reads
`{"maintenance-unreadable": {"reason": …}}` and every `ran` slot carries `disk`,
`{"before_bytes", "after_bytes"}` — its worktree's allocated bytes immediately before and
after the command — or `null` where a measure failed. `outcome` was already that library's
JSON, so `agent.pipeline.pool-maintenance@2` keeps its version. `results` prints, directly
under the sweep's header, `pool maintenance: freed <X.X> GiB across <n> slot(s) (<name> <X.X>
GiB, …)` for a pass in which some slot's `before_bytes` exceeds its `after_bytes` — counting
only those slots, naming each identity by its key's last path segment with its slots summed,
largest first — and `<identity> — maintenance unreadable: <reason>` among the per-identity
lines. `tests/e2e/maintenance.rs` drives each condition, the freed line, a slot that grew and
one whose `disk` is `null` over real pooled slots.

**Where it is held.** `tests/e2e/maintenance.rs`'s
`a_closing_driver_stops_its_sweep_after_the_identity_in_progress` settles a run inside the
first of three slow pool maintenances and bounds its result by that one identity;
`tests/e2e/retirement.rs`'s
`a_closing_driver_finishes_the_retirement_in_progress_and_begins_no_other` settles a run inside
one identity's retirement over real origins, and holds that identity's branch fully retired and
the later identities unreached. `src/maintenance.rs`'s and `src/payload.rs`'s unit tests hold the
boundary and the documents, and `tests/contract.rs` holds this entry's sentences and the
contract's.

## 98. A live watch counted as watching whether or not it could wake anybody, and a run nothing drove owed nothing — OPEN

**Proposal (for the planner who owns the contract): `onepipeline unwatched` and
`onepipeline stop-guard` take `--wake-budget SECONDS`, defaulting to
`ONEPIPELINE_WAKE_BUDGET`; `unwatched` takes `--acknowledge RUN --reason TEXT`;
`watch`'s default `--timeout` follows `ONEPIPELINE_WAKE_BUDGET`; every watch
records its terms beside its lease; and a run is owed until it is closed rather
than until it settles. The published surface grows `views::{WatchTerms,
WATCH_TERMS_SCHEMA_VERSION}`, `verbs::{WakeBudget, Acknowledgement,
ACKNOWLEDGEMENT_SCHEMA_VERSION}`, `Unwatched::within` and
`Acknowledgement::record`, and `cli::{WAKE_BUDGET_ENV,
wake_budget_from_environment, default_watch_timeout}`. The run summary moves to
schema 8 and the checkpoint to schema 8.**

**Rulings this rests on.** The contract below is the manager's, fixed for the
plan that dispatched it (node `op-guard-wake-budget`, 2026-09-29): the record,
the budget, the decision under the guard's safety rule, owed-until-closed, the
migration, and the acknowledgement were each ruled before the node was
dispatched, and are restated here rather than re-decided. One further ruling was
asked for and given over the ask seam on 2026-09-29: the closure facts live in
the run summary, which moves to schema 8, and the one number in
`docs/contract.md` that states the summary's version (`summary_schema_version`
in the history block) moves with it — "one derived document that is
stamp-checked beats two kept in step". It carried one condition, answered under
*Older engines* below.

**Why.** The user supervises long runs through a manager session and expects an
update at least every thirty minutes; a silent manager was called out 28 times in
13 sessions, and every callout since the stop guard (entry 85) was adopted fell
into one of two gaps. A watch was alive but armed with no deadline and blind to
non-blocking surfaces, so it could not wake the manager — and the guard counted it,
because a process existed. Or the session still owed work that nothing was
driving — a dead driver, a node parked on external CI, a failure hook that ended
the run with decisions pending — so the guard had nothing to check: one
transcript shows "no run this session launched is unwatched" printed beside a
`DRIVER DEAD` run. The question the guard has to answer is whether each run the
session owes will wake it within its wake budget.

### The watch-terms record

Every watch keeps writing its v1 lease under `runs/<run>/watchers/` **byte for
byte as before** (entry 68), because an older engine sharing the run reads every
file in that directory closed. Beside it the watch writes
`runs/<run>/watch-terms/<the lease's own file name>`, read closed —
`deny_unknown_fields`, a version the reader refuses, every field required:

- `schema_version`: `1`;
- `run_id`, `pid` (non-zero), `started`: the lease's own;
- `deadline`: when the watch gives up on the clock, an RFC 3339 instant, or
  `null` for `--timeout none`; `--timeout 0` records the arming instant;
- `until`: the conditions the watch resolved, spelled as `--until` takes them
  (`surface`, `node-settled`, `node=<ID>`, …), always including `settled` and
  `nothing-driving`; a word `--until` does not take is refused, and so is a
  record that leaves out either of those two, as one this build did not write;
- `session`: the `ONEPIPELINE_LAUNCHER_SESSION` the watch was armed under, or
  `null` where that variable was unset or blank — a watch is never refused for
  it, since the ruling records it `null`; a **record** carrying a blank string
  here is refused on reading, as one this build did not write.

It is written before the lease and removed after it, so no reader meets this
build's lease without its terms; a lease that could not be written takes its terms
with it; and the arming sweep removes the terms of every lease it removes.
`watch()` hands its resolved request to the arming call; which conditions exist is
entry 58's and node `op-watch-wake`'s, and this record only spells them.

### The wake budget

`unwatched` and `stop-guard` take `--wake-budget SECONDS`, a positive whole number.
Omitted, it is `ONEPIPELINE_WAKE_BUDGET`, which must be a positive whole number
of seconds: set to anything else — blank, zero, negative, a fraction, a word — it
is refused naming the variable (`unwatched` and `watch` exit `2`; `stop-guard`
keeps entry 85's exit `0` and answers `warn` naming the variable). `watch`'s
default `--timeout` is `ONEPIPELINE_WAKE_BUDGET` where it is set, and 300 seconds
where it is not; because `watch` cannot tell a given `--timeout` from its default,
it refuses a malformed variable whether or not `--timeout` was given.

**With neither the flag nor the variable, "watched" keeps its old meaning — any
live lease** — so a host that sets nothing sees no change. Under a budget `B`, an
owed run is watched only by a **live** lease whose terms record matches it
(`run_id`, `pid`, `started`), names the asking session, records a non-null
deadline at most now + `B`, and whose `until` contains `surface`.

### Deciding under the guard's safety rule

Entry 85's rule stands: only a positively determined violation blocks, and every
unknown warns. Per owed run, under a budget:

- **passed** when any live lease meets the predicate, whatever else is live
  beside it;
- **reported** (so `stop-guard` blocks) when it has no live lease, or when every
  live lease has a terms record that **positively fails** — a record that is not
  this lease's, no deadline, a deadline past the budget, no `surface`, or another
  session. The line says why in the terms' own words, for example `pid 4242: it
  has no deadline (`--timeout none`)`;
- **unknown** when no live lease passes and at least one is a lease with no terms
  record (an older engine's watch), terms naming no session whose every other
  conjunct holds, or terms that cannot be read. An unknown is named on standard
  error, is not reported, changes no exit status, and makes `stop-guard` answer
  `warn` naming it — never a block, and never silence. A run whose live leases
  are one unknown and otherwise only positive failures is unknown. Every
  conjunct is asked, so terms naming no session but recording no deadline fail
  on the deadline.

**Every reported line names the command that satisfies it.** For a run that can
still move, `watch it with: onepipeline watch <RUN> --timeout <B>` under a
`--wake-budget`, and bare `onepipeline watch <RUN>` where the environment sets the
budget (it is `watch`'s default) or none is set. For a run whose graph has
settled, the two ways to close it: `close it with a verdict whose `completion` is
true: onepipeline reply <RUN>, or acknowledge it: onepipeline unwatched
--acknowledge <RUN> --reason <TEXT>`. The continuation rule and `--source` are
unchanged. None of this depends on how a run's observer is built or what kinds of
surface it raises: the predicate reads the terms record and nothing about an
observer graph.

### Owed until closed

A run the session launched is **owed** until it is **closed**, whatever its
standing — driven, `DRIVER DEAD`, `PARKED`, `HOST SHUTDOWN`, or converged with
failed nodes after a failure hook. It is closed when its stop is recorded, when
its journal holds a `completion-requested` since it last re-opened, or when an
acknowledgement naming its own session was made since it last re-opened. A later
`driver-adopted` or `edit-committed` re-opens it; the stop half already cleared
at adoption. **`graph_complete` alone no longer closes a run**, which is what hid
a failure-hook ending: failed nodes count as settled there. A run whose success
hook launched a follow-up is therefore owed until `complete` or an
acknowledgement.

The happy path needs no acknowledgement. `onepipeline reply` refused every reply
to a settled run with no pending surface — "nothing will ever read a reply to
it" — so a `complete` verdict there journalled nothing. It now takes the run as
its single writer where nothing drives it, under the handover gate `reply`
already takes, journals `planner-replied` and `completion-requested`, and answers
entry 64's receipt as `{"reply":0,"state":"delivered","verdict":"delivered"}` —
`0` because no queue is behind it; a settled run a driver still holds, and any
other uncorrelated reply to a settled run with nothing pending, is refused as
before. A verdict naming with `--correlation` a question the bus can still bind on
the run is that question's ruling and is delivered to its asker, settled run or
not (entry 101): it journals `planner-replied` and never `completion-requested`,
so it leaves a run that was owed still owed.

The rule is read from the run summary, which `unwatched` may read where it may
not read the journal (entry 68's cost rule). **Schema 8** adds three fields,
omitted when empty: `owed_until_closed`, `completion_requested` (since the last
re-open) and `reopened_at` (epoch milliseconds of the last `driver-adopted` or
`edit-committed`, which an acknowledgement's `at` must be later than). The fold
carries the same three in the checkpoint, which moves to schema 8. Exclusion
still requires the document's stamp to match the journal; a document recording
closure while behind its journal is undecidable, as entry 68's clause 3 says of
settlement.

### Migration

A resumed long-lived session owns dozens of historical runs, and the guard must
not suddenly owe them all. **The marker is the payload field
`owed_until_closed: true`**, which this release writes on every `run-started` and
every `driver-adopted` (`journal::OWED_UNTIL_CLOSED`), and which the fold makes
sticky. A run none of whose records carry it — every run no driver of this
release has driven — is decided by the old rule: stopped or `graph_complete`
excludes it. The same historical run, once adopted by a driver of this release,
is held to the closure rule from then on.

### The acknowledgement

`onepipeline unwatched --acknowledge <RUN> --reason <TEXT>` — the session from
`--session` or the environment, as `unwatched` resolves it — writes
`runs/<run>/acknowledgements/<nonce>.json`, read closed:
`{schema_version: 1, run_id, session, reason, at}`, `at` an RFC 3339 instant, and
prints one line naming the run, the session and the reason, exiting `0`. It
refuses, naming why, and writes nothing — neither a record nor the directory —
for a blank reason, a run id that is not one, a run root that is not there, or a
run another session owns. It writes beside the run, never to the journal, so it
needs no driver and takes no lock. An acknowledgement naming another session
closes nothing for anybody; one that cannot be read is an unknown unless another
closes the run anyway.

### Older engines

Asked of this node as the ruling's condition: what does an engine before schema
8 — 0.53.1 and earlier, several of whose drivers are live on the host this was
written for — do on a summary this build wrote? It reads it closed, refuses
`schema_version 8`, and behaves exactly as this build behaves on a version
**ahead** of it, which is what every earlier bump left too: its `runs` and
`status` fold the run afresh and rewrite the document at its own schema (7), and
its `unwatched` and `stop-guard` name the run on standard error as `its
settlement cannot be decided: its summary document could not be read: summary
schema_version 8, and this build reads 7`, changing no status and blocking
nothing. An older driver maintains the document from its own in-memory account
and never reads it back, so it overwrites it at 7; this build then refreshes a
schema-7 document once, through the moved-past path of entry 68's clause (1),
before deciding it — so a run moves between the two schemas without either build
ever failing to read it. No hard error blocks `status`, `runs` or `unwatched` on
either side. The same holds for the checkpoint, whose reader refolds a version it
does not read. Read off the 0.53.1 reader (`src/summary.rs`'s `this_version` and
`RunSummary::of`, and `src/unwatched.rs`'s `decide`, at `v0.53.1`); an older
binary is not something the offline tier carries.

```json
{
  "terms_schema_version": 1,
  "terms_directory": "watch-terms",
  "terms_fields": [
    "schema_version",
    "run_id",
    "pid",
    "started",
    "deadline",
    "until",
    "session"
  ],
  "acknowledgement_schema_version": 1,
  "acknowledgement_directory": "acknowledgements",
  "acknowledgement_name": "<nonce>.json",
  "acknowledgement_fields": [
    "schema_version",
    "run_id",
    "session",
    "reason",
    "at"
  ],
  "wake_budget_environment": "ONEPIPELINE_WAKE_BUDGET",
  "migration_field": "owed_until_closed",
  "summary_fields": ["owed_until_closed", "completion_requested", "reopened_at"]
}
```

`src/unwatched.rs`'s tests hold this block to `WatchTerms` and `Acknowledgement`
both ways, as they hold entry 68's to `WatcherRecord`; `src/summary.rs` and
`src/checkpoint.rs` pin the two schema-8 documents to their goldens; and
`tests/e2e/wake_budget.rs` drives the record, the budget, each positive failure
and each unknown, the closure rule in every standing, the re-openings, the
`complete` verdict, the migration and the acknowledgement's refusals through the
compiled binary over real run roots, with real `onepipeline watch` processes
holding the leases. What an older engine does is read off its code, as stated
under *Older engines*, and is not driven.

## 99. A watch could not wake a supervisor on anything but a blocking question — RESOLVED

**Ruling: what ends `onepipeline watch` is redefined so the default watch is the one a
supervisor needs — it wakes on every planner surface, keeps waiting on a run nothing is
driving, and says plainly what did and did not happen when it runs out of time — on the
rulings of the manager of the plan carrying node `op-watch-wake`, from a design document
the user approved.** Six rulings, each general engine behaviour: nothing here names a
host's observer, its members, or any particular observer graph. `docs/contract.md`'s verbs
paragraph now names the six endings and their statuses, and its Channel paragraph says a
discharged surface does not end a watch *once `next` has consumed it*.

**Why.** A user supervising long runs through a manager session expects an update at least
every thirty minutes, and called out a silent manager 28 times in 13 sessions, with
silences from forty minutes to twelve hours. The largest cause was a live watch that could
not wake the manager: it ended only on a blocking surface, a settlement, or nothing
driving the run, so non-blocking updates piled up unread, and a held node kept one watch
open for six hours. The next was a run nothing was driving: a watch on it returned at
once, so the manager fell back to hand-written waits that said nothing until they
finished.

**1. `--until surface` ends on any unread planner surface.** Its word, its ending
`surface-waiting` and its exit `4` are unchanged. It fires when the run's channel holds a
surface `next` has not consumed — blocking or not, abandoned included, and one already
unread when the watch armed included — or when a non-abandoned blocking surface is still
unanswered, which is the rule it had. Once `next` has consumed a surface, an abandoned or
answered blocking one no longer ends a wait, and neither does a consumed non-blocking one;
a consumed, unanswered, non-abandoned blocking one still does. The `return` record gains
`"blocking": true|false`, true when a blocking surface is among those that ended it, and
written on every return; the `unread` block beside it is unchanged. One return may report
several surfaces, and the watch consumes none of them. `start --attach`'s own return on a
blocking surface, `awaiting-planner`, is not changed by this.

**2. A watch given no `--cursor` counts only settlements journalled after it armed.**
`node-settled` and `node=<ID>` fire, for such a watch, only on a settlement it reads after
its first pass; the event lines it prints are unchanged. A cursored watch keeps the rule it
had: a settlement past the cursor fires, at once if it is already there. The "would never
fire" refusals follow: for a watch given no cursor, a node that settled `done` before it
armed is one nothing dispatches again, and is refused as such.

**3. The default `--until` is `surface` and `node-settled`.** `settled` and
`nothing-driving` still apply always, and an explicit `--until` replaces the default set
as it did. The flag carries no clap default any more, so the default set and a caller's
own stay tellable apart: nothing in the default set is refused as a condition that could
never fire, because nobody asked for it, and a finished run a default watch is armed on
still ends `settled`. An empty `until` on a library `WatchRequest` is that same default
set, where before this it was the two terminal conditions alone — so a library caller that
built an empty one now also wakes on surfaces and settlements, which is the behaviour the
binary gives the same request. The default `--timeout` is not moved here.

**4. A watch armed on a run nothing is driving waits.** It does not end `nothing-driving`
at arming. It ends at its deadline (`elapsed`, `5`), on any condition above, or — with
none of them firing — when what it fingerprints moves: the run's journal, its launch
record, or its channel queues. That is a new ending, **`run-changed`, exit `7`**, which an
`adopt` produces too, since adoption rewrites the launch record. The driver's own two
answers that move with no file moving — a claim proved over, and the run falling quiet
past the parked bound — are not the run changing and do not produce it. `nothing-driving`
(`3`) fires only on a transition during the wait, from driven to undriven, and a run whose
graph is complete still ends `settled` at once. The order in which one pass's conditions
are asked is settled, nothing-driving (the transition), surface, node-settled,
run-changed. A landing `onevcs` reconciles in its own state, writing nothing to the run,
is seen only at the deadline, and that is accepted.

**5. An `elapsed` ending carries a summary.** The `return` record gains `summary`, present
on `elapsed` and on no other ending:

- `settled_since_cursor`: every settlement the watch read past the cursor it started
  from — the start of the journal for a watch given none — each as its `node` and
  `status`;
- `surfaces_queued_during_wait`: how many planner surfaces were queued after it armed;
- `held`: every hold the run records a node under, each as its `node`, its `reason` —
  the hold's own kind, `dependencies`, `concurrency`, `decision`, `release` or
  `workspace` — and its `waited_seconds`, timed from the `node-held` that opened that
  kind of hold; a node held for two reasons at once is two entries;
- `last_progress_seconds`: seconds since the run's latest `node-dispatched` or
  `node-settled`, or `null` for a run with neither;
- `observer`: one word, `running`, `dead`, `not-restarted` or `none` — the verdict the
  liveness view already reads off the observer graph the launch record names, `none` for a
  run that launched none.

The human form writes it as a few lines after the ending line, and when nothing was queued
it says so in generic terms: "no planner surface arrived during this 35m00s wait; the run's
observer graph is dead". What that means for a given host is the host's to interpret.

**6. An unchanged held wait stops re-surfacing every 900 seconds.** The `release-wait` and
`workspace-wait` surfaces are queued when a hold begins and when what the hold says
changes — for a release hold its dependencies, their release style and the last answer
about each, and for a workspace hold its identity and reading — never counting how long it
has waited. An unchanged hold is queued again never while its previous surface is still
unread, and otherwise no sooner than an interval that starts at
`ONEPIPELINE_RELEASE_SURFACE_SECONDS` (default 900), doubles after each unchanged re-queue,
and stops doubling at 14400 seconds. The ceiling is fixed — nothing configures it — and
the interval is counted from the run's own record of when the previous wait was queued:
the `queued_at` of the channel log's `queued` record for it, read again while the wait
sits out its interval, rather than a clock inside the driver. That is the moment the
ruling measures from, and it is what lets a journey through the compiled binary reach
intervals hours long: `tests/e2e/adoption.rs` backdates that record before reading each
wait, and shows the interval doubling to 8192 seconds and then holding at 14400 where
doubling would have asked 16384. Under ruling 1 a hold re-surfaced every fifteen minutes
would have woken a supervisor every fifteen minutes for nothing new.

**What moved in the published surface.** `verbs::WatchEnding` gains a variant,
`RunChanged`, and `onepipeline::error` a constant, `EXIT_RUN_CHANGED`: a **public API
addition**, and a consumer matching `WatchEnding` exhaustively has one more arm to write.
`WatchOutcome` keeps its two public fields and gains two crate-private ones, what the
`blocking` and `summary` fields are rendered from, so a consumer reads both through
`render_watch_frame` exactly as the binary prints them and can no longer build a
`WatchOutcome` by hand. `onepipeline-ui` relinks against the new ending in a later node of
the same plan.

**Where it is held.** `src/watch.rs`'s `Ending` and `Record` are the one source of the
endings, their statuses and the return record's fields; the unit tests beside them hold
entry 58's record fragment, its statuses and the README's watch passage to both, down to
the summary's own keys, and `tests/contract.rs` holds the README's statuses and the
contract's two amended sentences. `tests/e2e/watch.rs` drives every ruling above through
the compiled binary over real run directories, and `tests/e2e/lifecycle.rs` and
`tests/e2e/adoption.rs` drive the held-wait cadence with the surface interval shortened —
the second to its fixed ceiling, on a backdated record of when each wait was queued.

## 100. A green change kept as a draft for its user's review had no word — RESOLVED

**Ruling: the plan `authoring:draft-pr-lifecycle` (contracts C2–C5, recorded
authoritatively in `onevcs`'s own `docs/contract.md`) adds one publication outcome,
`change-review-draft`, which settles its node `done`.** `onevcs` 0.36.0 opens every
change request a publication carries no draft reason for as a draft while its
required checks run, and once they are green lifts it — or, on a `change-open`
identity whose approvals are required, keeps it as a draft for its own user's review
and answers `PublishOutcome::ChangeReviewDraft`. That answer is a fourth thing a
change can be, and the vocabulary had no word for it.

**`change-review-draft`, status `done`.** Declared once, as `vcs::REVIEW_DRAFTED`
beside `vcs::DRAFTED`, and returned by `vcs::outcome_of`. The node is unlanded, names
its change request's URL, and its detail says in one line that the checks are green
and the change request is kept as a draft for its user's review, lifted on the host
or with `onevcs change ready`. Its dependents proceed, and a run whose nodes all
settle so fires its success hook. It is distinct from both earlier drafts, which keep
their meanings: `change-draft` under `done` is a draft the plan asked for with
`draft: true`, and `change-draft` under `complete-but-draft` is a fast-adoption node
awaiting a release.

**What else moved with it.** `change-open` now watches its checks, so a red required
check or an elapsed bound there is `checks-failed` or `checks-unsettled` and is
re-dispatched on the same branch like any other; the closeout lifts nothing itself,
and what its settlement says of a draft the session held is what the publication
answered; a draft lifted before its checks ran, where the identity did not silence
the warning, and required checks that concluded `skipped`, each add one sentence to
the detail; and `onepipeline publish-branch` and `repo-recover` report the word and
the URL and exit `0`. The `skipped` check state is carried as `onevcs` classifies it
and never read as passed.

**The block below is the source.** `vcs::tests` parses it out of this file and holds
the outcome to the constant this crate publishes and the status to the one
`drafted_status` settles it at; `tests/e2e/draft_lifecycle.rs` drives each case above
through the compiled binary.

```json
{
  "outcomes": ["change-review-draft"],
  "status": "done"
}
```

## 101. A correlated ruling on a settled run was taken as the run's own completion, or refused — RESOLVED

**Ruling: a verdict sent with `--correlation C` is the ruling on the question C
names, delivered to that question's asker, whether the run is live or settled and
whether or not a driver holds it — decided by the planner who owns the contract in
ai-orchestrator's plan `channel-reply-completion`.** It is general behaviour of the
engine's reply submission, so the `reply` verb and the library call
`verbs::reply` behind it, which onepipeline-ui's
`POST /api/v2/runs/{run}/channel/reply?correlation=C` makes, answer it alike.

**What was wrong.** A commandless reply to a settled run was refused unless the
pending slot held something, and the pending slot holds only a blocking question.
So a `--correlation` naming a **non-blocking** question still outstanding, its
asker still listening, either closed the run — `{"completion":true,"reason":…}`
was journalled as the run's own `completion-requested` and the asker never
received it — or was refused with "has settled". The monitor's end-of-run
completion-bar question is exactly that shape: raised non-blocking as its
conversation ends, and answered by correlation once the run has settled. On a
live run the same verdict *was* delivered, and was journalled as the run asking
to complete as well.

**The rule.** For a reply carrying a verdict half — `completion`, `message` or
`reason` — with or without commands:

1. **Correlated, and C names a question the bus can still bind on the run's
   surfaces queue** — raised and not yet answered, blocking or non-blocking: the
   verdict is bound to C through the channel's named binding and the listener
   waiting on C receives it, live or settled, a driver holding the run or none.
   Answering is a bus append and takes no ownership lock. A blocking question's
   pending slot is released as before. The receipt is entry 64's
   `{"reply":<id>,"state":"delivered","verdict":"delivered"}`, exit `0`. The
   journal gains `planner-replied`, its payload unchanged, and **never**
   `completion-requested` from that verdict, even `completion: true` with a
   reason — so a settled run that was owed under "Owed until closed" (entry 98)
   is still owed after it. The author checks (`declares`, `allows_completion`,
   `allows`) run first and the reply validator judges the envelope before
   anything is appended, as before. Commands beside it take their own path
   unchanged, and a `complete` *command* still journals `completion-requested`;
   only the correlated verdict half stops doing so.
2. **Correlated, and C names nothing the bus can bind** — never raised on the
   run, or already answered: refused at exit `2` naming C, with nothing appended
   to the channel and nothing journalled, live or settled. Which questions can
   be bound is the bus's own rule. The one exception stands as it was: a verdict
   whose own commands answered C (a reconciler finding's edit, or the `retry` or
   `drop` that discharged C) is appended beside that answer.
3. **Correlated, with no verdict half**: refused at exit `2`, nothing queued.
4. **Uncorrelated: unchanged.** On a live run the verdict binds in the channel's
   order, and `completion: true` with a reason journals `completion-requested`.
   On a settled run with nothing pending, `completion: true` with a reason closes
   the run where nothing drives it (receipt `reply: 0`) and is refused where a
   driver still holds it; any other uncorrelated verdict is refused with "has
   settled", even with a non-blocking question outstanding and its listener
   live. With a blocking question pending it answers that question.

`tests/e2e/wake_budget.rs` drives each case through the compiled binary, over
questions raised through the bus's own library server.

## 103. A run that ended with a node not `done` read `DRIVER DEAD` forever, and nothing said in a form a script reads whether a run was driven — RESOLVED

**Ruling: the plan `run-ending-liveness-2026-10-01` (node `op-run-ending-reading`) adds
the paragraph "A run nothing drives reads as ended, paused, or left with work it could
move" to the contract, verbatim as the manager approved it and the user approved it
through that plan's design document.** It adds two kinds of run word, `ENDED <kind>` and
`PAUSED`, and the machine-readable read onepipeline#625 asked for, `status <RUN> --json`.

**Why the words were added.** The run-end hook judge already decided that a run ended —
`hooks::judge` and `at_stop` fired the failure hook for a failed, unfinished or stopped
run — and the views never asked it. A view printed `SETTLED` only for a graph whose every
node was `done`, and the driver-liveness word for everything else, so every run that
ended with a failed, cancelled, parked or stopped node read `DRIVER DEAD` for ever, under
an invitation to `adopt` it that exits at once having moved nothing. Read on one host,
43 of its 177 runs read so: 34 had ended failed, 8 stopped and 1 unfinished. A follow-up
loop that waits for a run to end before verifying its drafts could not tell any of them
from a run whose driver had crashed with work still to do, so it refused all of them.

**What moved.** One function, `hooks::verdict`, is the run-end rule over the statuses a
graph holds; the hook judge fires what it names, and the views read the same answer back
as a run's ending, so a run cannot fire one hook and read as another ending. The words
this record enumerates for `runs`, `status` and `unwatched` — "`ACTIVE`, `PARKED`,
`DRIVER DEAD` or `UNDRIVEN`" — gain `ENDED failed`, `ENDED unfinished`, `ENDED stopped`
and `PAUSED`, and `DRIVER DEAD` is left meaning what it always meant to an operator: a
run whose driver went while it still had work it could move. Because a converged run
nothing drives is now always ended or paused, the two prescriptions that were given to
one — return parked work with a `requeue` and then `adopt`, and read a judge's verdict
and supersede the node it rejected — are retired with it: an ended run's ending is its
whole reading, and the manager ruled that no hint naming `adopt` survives under it. A
`PAUSED` run is told how to settle its decision instead — each waiting human action with
`attest` or a `drop`, a blocking question with `reply` — or to `stop`. The summary
document moved to version 9 to carry the waiting nodes that advice names (entry 56).
`DriverLiveness` and its words, `liveness_of`, `RunView::liveness`, what `adopt`
accepts, `watch` and its exit statuses, and `stop-guard` are unchanged.

**What this build does.** `onepipeline::views` publishes `RunReading`, `EndingKind`,
`Ending`, `EndedNode`, `Paused`, `reading` and `standing_word_of`;
`schemas/run-reading.schema.json` is generated from `RunReading` and
`tests/contract.rs`'s `the_run_reading_is_the_committed_schema_and_what_the_contract_names`
holds the two equal. `tests/e2e/run_ending.rs` drives a real run into each state through
the compiled binary and reads its `status` word, its `runs` row and its `--json`
document, and the run-end hook it fired, from the same run.

## 104. An envelope the reconciler could not decode was claimed and discarded without an answer — RESOLVED

**Ruling: every record the reconciler claims from the command queue is answered,
applied or refused by name — decided by the planner who owns the contract in
ai-orchestrator's plan `run-ending-liveness-2026-10-01`.** `docs/contract.md`
already promised every command "applied-or-rejected-with-reason"; this is the code
brought to it, and the contract now says how a record that does not decode is
answered. onepipeline#455 is this entry's.

**What was wrong.** `reply` decodes an envelope before anything is queued, so a
`drop` without `dependents` or a `settle` at `cancelled` is refused at the command
line. The bus does not: the planner channel's layout reads only each command's
`op`, so `onemessagebus send replies` appends any shape. The reconciler's claim
advanced the queue's cursor and then kept only the records that decoded, so one
that did not vanished — every other command of its envelope with it, a valid
`note` included — with no outcome line, no journal record and no surface. A driver
letting go asked the same question the same way, so it never stayed for one either.

**The rule.** A claimed record that does not decode as this build's envelope is
refused whole at the claim: one `command-outcomes.jsonl` line
`{"id": <its id as an unsigned integer, else 0>, "applied": false, "reason":
"refused: the envelope is malformed: <the decoder's message>"}` with no `results`;
one `edit-rejected` per command it carried — `author` the record's own (else
`planner`), `command` the command exactly as sent (`{"op": "unreadable", "value":
<the command>}` for one that is not an object, since the record's `command` is
one), `reason` the same, and none for an empty list — or, for a record with no
readable `commands` list, one whose `command` is `{"op": "unreadable", "value":
<the record>}`; and one non-blocking `edit-rejected`
surface naming the envelope's id and the reason. Nothing of it applies, and the
driver neither panics nor exits over it. The queue's outstanding work counts such
a record, so a driver holding the run — one adopted onto a run whose graph has
already settled included — answers it before it lets go.

Beside it, `drop` takes an optional `reason`, carried in `edit-committed`'s
`command` and refused when blank, and `cancel` on a `waiting` node is refused
naming `attest` and `drop` — the two edits that put a waiting human action down.
`settle` keeps the outcomes `done` and `failed`. The claim and its answer are still
two writes, so a driver that dies between them loses the answer; making them one is
not part of this ruling.

`tests/e2e/malformed_envelopes.rs` drives each case through the compiled binary,
over envelopes sent through the planner channel's own bus.

## 102. A driver's ending wrote nothing, so a crash and a clean exit read the same — RESOLVED

**Ruling: the plan `run-ending-liveness` (onepipeline#527) adds one pipeline kind,
`driver-exited`, and `docs/contract.md` states it.** A driver adoption was journalled
(`driver-adopted`) and a deliberate `stop` was (`run-stopped`), but an ordinary
driver ending wrote nothing: one run on the operator's host carries 18
`driver-adopted` records and no record of any driver ending. A manager reading that
journal could not tell a driver that settled the run and exited from one that
crashed, nor whether an edit queued just before the ending was applied or abandoned.

**The record.** Every driver that drove a run and lets go of it without crashing
journals one `driver-exited`, labelled with the run — after its last outcome line,
inside the handover section that releases the run, before the release and before
any run-end hook of that ending. The payload is
`{"pid", "settlement", "reason", "last_answered_command"}`: `settlement` is the
attached settlement word the driver returns — `complete`, `awaiting-planner` or
`unattended`, the same answer the attached launch prints — or `error` for a
driver-side error it reports, recorded while it still holds the run; `reason` is that
error's message, and `null` otherwise; `last_answered_command` is the highest command
envelope id this driver wrote an outcome line for, read off the outcome log past the
mark the driver took as it started, or `null`. It is registered as
`agent.pipeline.driver-exited@2` beside every other kind's document, not in
`schemas/events.json`, which publishes the envelope and no per-kind schema.

**What its absence means.** A driver killed by a signal or a panic writes nothing, so
no `driver-exited` after the last `driver-adopted`, on a driver proved over, is how a
crash reads.

**What reads it.** Only `status <RUN>`, which prints the last record's time and
settlement — with an error's reason — and names every command envelope the
reconciler claimed, at or below the queue's cursor, that has no outcome line; that
list is read off the channel, in the text view only. The fold skips the record
entirely, `last_write_at` included, so the run projection, the views, `watch` and the
run-end hooks read a run the same with it as without it, and an older reader skips a
kind it does not know.

**Where it is held.** `tests/e2e/driver_exit.rs` drives a driver to each ending —
complete, paused on a waiting human node, nothing left to drive, a reported error —
and reads one record each, after the last outcome line, before the hook, and already
there when a reader outside the driver finds the ownership lock released; a driver
that cannot hand the run on still writes one and leaves its claim; a driver killed by
a signal leaves none, and its adopter's names none of the edits the killed driver
answered; an adopter that panics as it drives — its terminal gone, so its stream's next
write panics — leaves none; and `status` reads the latest of several, says one it cannot read could not
be read, and names the one claimed envelope a killed driver never answered — not the
one it answered, nor the one still behind the cursor. `engine::tests` holds the panic
half's unwinding and the let-go's ordering, `projection::tests` that the fold is unchanged by it,
and `payload::tests` its document and that the payload `docs/contract.md` states is
that document.

## 105. A run that an adoption carried to complete after its failure hook fired fired no success hook — RESOLVED

**Ruling: adopting a live graph starts a new run-end hook epoch, when the marker it
carries was fired over a live graph. The planner who owns the contract ruled this in
ai-orchestrator's plan `run-ending-liveness-2026-10-01` (node
`op-hook-epoch-after-adoption`), and `docs/contract.md`'s run-end hooks paragraph
states it.** onepipeline#626 is this entry's.

**What was wrong.** A marker was retired only at an `edit-committed` that changed what
the graph had ended at. A `retry` committed *before* the failure hook fired is not that
edit. A driver can let go over that retry's replacement still `ready`: its last drain
of the command queue applies a `retry` and dispatches nothing. When it does, it fires
the failure hook as `unfinished`, and no later edit changes the ending. The adoption
that then dispatched the replacement and carried the run to complete fired nothing.
That happened on run `harness-layered-config-and-text-stream`: it read `SETTLED 16/16`,
`hooks/` held only `failure.log`, and its follow-up run was launched by hand.

**The rule.** An adoption starts a new epoch when **both** of these hold:

- the graph judged at adoption is live, read by `hooks::verdict`, the same verdict the
  views read a run's ending from. It is live when that verdict reads no ending, or when
  a node can still move.
- the standing marker was fired over a graph that was itself still live.

The adopting driver then retires the marker before anything is dispatched, and records
`"hook_epoch": true` on its own `driver-adopted`. The field is omitted on every other
adoption, so a record an earlier build wrote reads as starting no epoch. The run's next
ending fires its own hook once, and `results` reads a hook from before the adoption as
superseded by it.

**What it excludes.** A marker fired over a graph that *had* ended stands through an
adoption that finds the graph live again. A cross-DAG upstream arriving made it live,
and nobody edited it, so liveness alone is still not an epoch. Adopting a run whose
graph has already ended, at the ending its marker fired for, fires nothing and retires
nothing, however often it is adopted. A fold that has lost a record recognises no
epoch here either. The edit rule is unchanged.

**Where it is held.** `tests/e2e/run_end_hooks.rs` holds each half. In
`a_run_adopted_live_after_its_failure_hook_fired_fires_success_once_it_completes`, a
`retry` puts an agent replacement on the graph before any hook has fired, and `stop`
fires the failure hook over that replacement while it is still `ready`. Then the
adoption records the epoch before its first `node-dispatched`, and the success hook
fires exactly once. In
`a_run_adopted_live_after_its_failure_hook_fired_fires_failure_again_once_if_it_fails`, the
same replacement fails, and the failure hook fires a second time, once, naming it. In
`adopting_an_ended_run_twice_fires_nothing_new_and_retires_nothing`,
an ended run is adopted twice and neither adoption records an epoch.
`a_run_made_live_by_something_nobody_edited_leaves_its_marker_standing` holds the
cross-DAG exclusion, unchanged.

The planner accepted `stop` as the way to fire that hook. A driver lets go over a
`ready` node only inside a window of milliseconds between its last pass and its release,
which no command can hold it in.

## 106. A plan could not span sources: a task of a second source was refused, and every settlement was written to the launched project's — RESOLVED

**Ruling: a plan spanning sources is a home project plus the member projects its
`onetaskgraph.members` names, read as one graph, driven as one run, and written back
where each task lives. The planner who owns the contract ruled this in
ai-orchestrator's multi-source plans (node `op-multi-source-plans`), and
`docs/contract.md`'s "Where a plan lives, when it spans sources" paragraph states it.**
A home lands in a routed source only when every task routes there, so the launched id
may be a home in either source, and a live `add` may create a member project in the
source the home is not in.

**What was wrong.** A plan was one project of one source. The read refused any task of
another source, and the write-back rebuilt every item's id in the launched project's
source and refused a landed baseline naming any other. A library change and the change
consuming it, tracked in two systems, could only be two disconnected plans.

**The read.** The store is `onetaskgraph` 0.2.57, the release that carries `routes`,
`TaskRequest.include_members` and the Linear plugin's `status_mapping`. `Reader::tasks`
(`src/taskgraph.rs`) reads the launched project with `include_members` wherever the home
names members. A home naming none is read as before, with no second read of it, so a
plan of one source costs what it did. The member list is held to the store's own rule, a list of
qualified project ids with none in the home's source and at most one per source. A
list that breaks it makes the plan unreadable, naming the home, rather than a plan with
fewer members. The write-back's member read applies the same rule. A task is a node
of the plan when it is a task of the home's project in the home's source, or of a
member's project in that member's source; any other is refused, naming it, as before. A
blocking edge between tasks of two of the plan's sources is a dependency, resolved
through the far task's `onepipeline.id`; a far end outside the plan is refused as
before. Every per-task check, `require_rendered` among them, reads a member's tasks as
it reads the home's, and a node's `repo` is still its task's first `repositories` entry.

**The stored task record.** `TaskRecord` (`src/plan.rs`) gains `source`, written only
for a member task, as the source its item is in, and omitted where it is the launched
project's. Every ledger and journal written before reads and writes back unchanged.
`TaskRecord` refuses unknown fields, so a run journalled with the field **cannot be
adopted by an engine older than this release**.

**The write-back.** `known_id` builds a lineage's item id in the source its task record
names, else in the home's. A shadow origin it reads is still taken only in the home's
source: only a build older than member projects records one, and none of those named a
member. `LandedBaseline::checked` accepts a destination only in the home's source or in
the source of one of the run's actual member projects, and refuses any other. The run
knows the home's source and each member task's own from its snapshot. A member created
after the launch, the one a routed live `add` lands in, is known only to the store, so
where the file names an item in neither, the read-back asks the store once for the
home's `onetaskgraph.members`, under the floor deadline, and only then. A source the
home's source routes to but holds no member in is not one of the run's, and an item
there is refused. Where the home cannot be read, that is said, and the item is refused.
A stop reads the baseline only after it has served any wait the store asked for.
`create` copies through the store with `CopyScope::MembersOnly` (since 0.11.0) and `destination` the
home's source; the store's routing places each item, and the engine never chooses a
source. `writeback-landed.json` and `writeback-projections.jsonl` keep their schemas and
their versions; each item's qualified destination names its own source. The words, the
`queued` claim, the closeout release and `delivers` are unchanged, now for every item
of the plan in whichever source it lives.

**A live `add`.** An `add` whose node names a `repo` the home's source routes elsewhere
lands in that source's member project, through the routed member copy, created
if the plan had none there. The engine's own compile of the edit is unchanged.

**Where it is held.** `tests/e2e/multi_source.rs` runs each journey over two `local-md`
sources, the plan source routing one repository to the second.
`a_plan_spanning_two_sources_runs_as_one_graph_and_settles_each_task_where_it_lives`
holds the read, the order across both sources, the `queued` claim and the settled
words. `a_live_add_routed_to_the_second_source_lands_in_a_member_project_created_for_it`
holds the routed `add`, and
`a_stop_releases_and_an_adoption_reclaims_the_unstarted_items_of_both_sources` holds
the release and the baseline read back by another process; the `add` journey also
stops and adopts after the add, so the member the store created vouches for its item.
`a_baseline_item_in_a_routed_source_with_no_member_there_is_refused` holds the refusal
of a source the plan source only routes to.
`an_adoption_with_no_baseline_reads_a_member_task_by_its_id_in_its_own_source` holds
`known_id` for a member task, in a run whose baseline is gone. `taskgraph::tests` holds
the refusals, and `writeback::tests` holds `known_id`, `checked`, and when the store is
asked for the members.
`plan::tests::an_older_ledgers_task_record_loads_and_writes_back_unchanged`
holds the older ledger.

## 107. A live driver that had gone quiet read as a run nothing was driving — RESOLVED

**Ruling: the user accepted onepipeline#528 and ruled it into the plan
`run-ending-liveness-2026-10-01` (node `op-parked-liveness`), which fixes the contract
this entry records: `PARKED` means a live driver, and is driven.** It narrows entry 27,
which let `adopt` end a driver the liveness verdict called `PARKED`; that taking-over is
withdrawn for `PARKED` and stands for a run the verdict calls undriven.

**What was wrong.** The verdict read a run `PARKED` when its journal had been quiet past
`ONEPIPELINE_PARKED_AFTER_SECONDS` — even while the driver its record names was alive on
this host — and `DriverLiveness::is_undriven()` counted `PARKED` as undriven. So a live
driver whose relay was blocked on a slow dispatch read `PARKED: nothing is driving this
run; adopt it or stop it`, was offered to an `adopt` that ended its live work
(onepipeline#526), and ended a watch `nothing-driving`; under the ending reading of
entry 103 it would also have read as ended over a converged graph while its process still
ran. The ticket's evidence is one live driver read `PARKED` at 18:08:44 and `ACTIVE` at
18:16:33 with no event between, while `adopt` refused it as still driven. onepipeline-ui
already read `PARKED` as a live driver gone quiet and not one an adoption may displace;
the engine was the reader that disagreed.

**What moved.** `is_undriven()` is true for `DriverDead` and `Undriven` only. `adopt`
refuses a `PARKED` run as it refuses an `ACTIVE` one, naming the live driver's pid and
its liveness word. `watch` reads the same verdict, so a run going from driving to parked
never ends it `nothing-driving`. `status <RUN> --json` reports a `PARKED` run `driven:
true` with `ending` and `paused` both `null`, whatever its graph holds. `status` and
`runs` advice under `PARKED` names the live pid and how long the journal has been quiet,
and offers `stop` for a driver the operator judges wedged, never `adopt`. `DriverLiveness`
and its words, `DRIVER DEAD`, a recorded stop, a driver proved over, and the threshold
variable are unchanged; the contract's driver and views paragraphs state the narrowed
meaning.

**What this build does.** `tests/e2e/driver.rs`'s
`a_live_driver_that_has_stopped_writing_reads_parked_driven_and_not_adoptable` reads one
live, quiet run through `status`, `runs`, `status --json` and a refused `adopt`;
`tests/e2e/cancellation.rs`'s `an_adoption_ends_a_cancellation_the_driver_it_replaced_was_waiting_on`
reads the same over a graph whose only node has settled; and `tests/e2e/watch.rs`'s
`a_driver_that_goes_quiet_during_the_wait_does_not_end_it_nothing_driving` arms a watch on
an `ACTIVE` run and holds it past the run turning `PARKED`. A journey that needs a live
driver's run taken over now ends that driver by pid first, as a crash or a `stop` would.

## 108. Every envelope claimed behind a live note waited for that note's answer — RESOLVED

**Ruling: the user accepted onepipeline#320 with its fix stated, and ruled it into the
plan `accepted-follow-ups-1002-plan` (node `op-320`); the planner who owns the contract
ruled the one edge its wording left open on that node.** An envelope claimed behind one
awaiting a live note's answer is held only when it names a node the awaiting envelope
names, and every other envelope is judged and applied on the pass that claims it.
**Amended per receiver** by the plan node `op-note-holds` (onepipeline#1011, #801, #803,
#754), as [*Per receiver*](#per-receiver--ruled) below states: what holds a later envelope
is now each node that receives a still-outstanding live note, or that an earlier envelope
still held names, never every node an envelope named, and a `finding` holds nothing and
is held by nothing.

**What was wrong.** Since `a72e88e` a live note is offered off the run's single writer,
so relay, settlement and heartbeats go on while a conversation decides. But the
reconciler then stopped judging: every envelope claimed behind the outstanding one was
held, unjudged and unanswered, until the addressed conversation answered, and a worker
turn can run for many minutes. Every later manager edit, monitor finding and amendment
waited for all of it, about other nodes as much as the addressed one, with nothing
saying why; the ticket records fifteen occurrences, and a manager seeing no outcome sent
the same correction again, which held the queue for a second turn. The rule was stated
only in the engine's own comment on `reconcile_edits`, which said every envelope claimed
behind the handed one is held, in claim order, until that answer is recorded.

**The rule.** A command names the node its `id` names and the nodes in its `deps` where
it carries any; an envelope names every node any of its commands names. The ticket's
wording held only what names a node *the note* addresses. An envelope awaiting a note's
answer can carry other commands — `[note A, drop C]` — whose compiled operations commit
only once the note is answered, without being judged again, so a later `[amend C]` held
by nothing would commit ahead of the earlier `drop C`, against a graph the earlier
command was not judged on. The planner ruled that edge: an envelope awaiting a note's
answer holds every node it names — its notes' nodes and its other commands' — which for
a note-only envelope is the ticket's rule exactly. A second ruling on the same node
authorized the hold's one further reach: an envelope naming a node an envelope already
held behind it names is held too, in claim order. With a note to A outstanding and
`[add C deps A]` held, a later `[amend C]` overlaps no outstanding envelope, and judged at
once it would be refused for a node not yet there — or, generally, a later edit to a node
would commit ahead of an earlier held one. An envelope naming nodes of two
outstanding envelopes waits for both; one naming no node — `complete`, a `finding` about
no node — is never held. A held envelope is answered when it is applied, as before. Each
envelope that offers a note is handed to a delivery thread of its own, so a note to one
conversation never waits on another conversation's turn.

**What this build did, until the per-receiver ruling below.** `tests/note/main.rs`'s
`only_an_envelope_naming_what_a_waiting_note_names_is_held_behind_it` held a worker turn
with a `[note build, amend docs]` envelope outstanding, and held a `finding` about `build`
and a second `amend` to `docs` behind it beside the `add` and `reparent` naming `build`.
That journey is updated to the per-receiver rule rather than removed. The `amend` to
`docs` now commits as its envelope is handed, so the second one and the finding are
applied while the note waits, and the `add`, the `reparent` and the `amend` of the node
`add` creates are still held behind the note, in claim order. A record naming `build`
that does not decode is still refused as it is claimed.
`notes_to_two_conversations_wait_in_both_inboxes_at_once` holds two workers' turns, so a
note to each waits in both inboxes at once, and an envelope naming both nodes (an `add`
depending on both) stays unanswered until both notes are recorded.
`an_envelope_naming_two_outstanding_notes_waits_for_both_answers` in `src/engine.rs`
drives the real queue and the real reconciler with receivers outstanding and answers them
in turn.

### Per receiver — ruled

**Ruling: the plan node `op-note-holds` states the rule below as its task, and the manager
ruled its one open edge under correlation `c-b8edb4a54dbad328c59a3397e95b0251`.** It
replaces the hold the paragraphs above describe wherever the two differ. The sentence of
the Channel paragraph it amends is the one this entry's first ruling put there.

**What was wrong.** One live note waiting on one busy worker held everything the hold above
reached. That meant the envelope's other receivers, every edit to any node the envelope
named, and every finding about those nodes. The hold could last hours, and `status` said
the envelope would be answered by *the run's next driver*. That is what a manager reads
just before resending an edit or adopting a run. In onepipeline#1011, #801, #803 and #754
managers took a slow worker for a lost message and reached for destructive levers.

**The rule this build applies.**

1. **Fan-out.** The notes an envelope offers to several receivers are offered concurrently,
   with one delivery per receiver. A receiver's notes keep the envelope's order among
   themselves. Each receiver's `note-delivered` `edit-committed` record is written when
   that receiver answers. A receiver with no live turn is answered without waiting for any
   other receiver, whether its note is queued, carried or refused.
2. **Everything else commits as the envelope is handed.** An envelope that offers a live
   note commits its other commands in command order on the pass that hands the notes off,
   before any note is offered. That is safe because a note stages nothing that the commands
   after it are validated against. Only the notes stay outstanding. This closes the
   `[note A, drop C]` edge above without holding `C`: the `drop` is in the record before
   any later `[amend C]` is judged. A `retitle` among them
   that the host refuses still refuses the envelope whole, with nothing offered.
3. **The hold is per receiver.** A later envelope is held only while it names a node that
   receives an outstanding live note, or a node named by an earlier envelope that is
   itself still held. A node named only by an envelope's non-note commands holds nothing
   once rule 2 has committed them. A receiver's hold is
   released as soon as its own note is answered, whatever the envelope's other receivers
   are doing. Order is still kept for each node. A later command naming a node waits for
   that node's outstanding note, or for the held envelope naming it, in claim order. An
   envelope naming neither is not held by notes to other nodes.
4. **Findings are never held.** A `finding` names no node for this purpose, whether it is
   blocking or not and whatever node it is about. It edits nothing that an edit to its node
   could overtake, and what a monitor finds about a node is most worth reading while that
   node's turn is still running. So a finding surfaces on the planner channel when it
   arrives. An envelope that carries a finding beside a command that is held is still one
   envelope, and it is judged in its turn.
5. **One outcome, and it never claims less than happened.** The envelope keeps one
   `CommandOutcome`, written once every receiver has answered. If every command committed,
   it is `applied` as before. A receiver's conversation can still refuse its note after the
   other commands committed: that is the reach-nobody refusal, or a `cancel` preempting it.
   Then the outcome is `applied: false` with a `reason` opening `applied in part:`, which
   names the commands that committed and those that refused. Each result says the same:
   `applied` for a command that committed and is in the record, `refused` with its own
   reason, and `validated` for a note never offered because an earlier note to the same
   node refused. What committed is not undone, so only what refused is resent. No
   `CommandVerdict` is added. The channel types' own docs are the published layout
   document's text, whose version `docs/contract.md` fixes, so the shape is stated here and
   in `engine::partly_applied`.
6. **A driver that dies mid-delivery.** The successor answers each command with a record
   from that record, and commits the rest from what the predecessor wrote down. It refuses
   a live note that the predecessor was still delivering, with a reason saying whether it
   was read is not known, and journals that refusal once. It does not offer that note a
   second time. An envelope with no record at all is judged afresh, as before.
7. **Truthful status.** The live driver keeps `channel/deliveries.json` beside the
   channel's queues. It writes the file atomically whenever what it holds outstanding or
   held changes, and empties it as it exits. The shape is
   `{schema_version: 1, deliveries: [{envelope, node, state: "delivering" | "held", since,
   behind_envelope}]}`, where `behind_envelope` is present only when held. It is declared
   once, as `channel::deliveries::Delivery`, which both the writer and `status` import.
   Old readers ignore the file, and its absence means no live delivery information. Read
   together with driver liveness, `status` names each claimed, unanswered envelope in one
   of three ways. It is *delivering a live note to `<node>` since `<time>`*, or *held
   behind envelope `<id>`'s note to `<node>`*. When no driver is live it keeps the existing
   *claimed with no outcome … the run's next driver answers each* line, because a driver
   that is gone delivers nothing. `status --json` carries the same additively, as an
   `unanswered` array of `{envelope, delivery?}` on `RunReading`, omitted when empty, where
   `delivery` is `{state, node, since, behind_envelope?}`. `docs/contract.md` names
   neither the field nor the file. Both are additive and omitted when empty, so the
   reading's `schema_version` stays `1`. `schemas/run-reading.schema.json` is regenerated
   from the type, and a test holds the sidecar's type to it.

**What this build did, until the hand-off amendment below.** `tests/note/main.rs` drove
each rule through the binary, with each worker's turn held on its own gates (`turn.gates`
in the doubled harness):

- `a_note_to_each_of_two_receivers_is_recorded_as_each_answers` and
  `each_of_three_receivers_of_one_envelope_is_recorded_as_it_answers` cover fan-out.
- `a_note_held_on_one_receiver_holds_nothing_that_names_only_others` covers the
  per-receiver hold.
- `a_later_edit_to_a_node_a_held_envelope_names_waits_behind_that_envelope` covers a
  later edit held behind a held envelope, then applied after it.
- `only_an_envelope_naming_what_a_waiting_note_names_is_held_behind_it` covers commits at
  hand and both findings and edits to the envelope's other nodes being unheld.
- `a_finding_about_a_node_surfaces_while_its_note_waits` covers a finding, non-blocking and
  blocking.
- `a_note_refused_after_the_commands_beside_it_committed_is_answered_applied_in_part`
  covers the partial outcome, read back.
- `status_reads_a_held_delivery_as_delivering_and_what_waits_behind_it_as_held` covers
  status, both forms, before and after the driver is killed, beside a docs-only `amend`
  applied while the note waits.

`src/engine.rs` covers the rest with unit tests:

- `an_envelope_naming_two_outstanding_notes_waits_for_both_answers` covers one receiver
  releasing its node and no other.
- `a_handed_envelope_its_driver_died_delivering_is_answered_from_what_committed` covers
  recovery.
- `src/channel/deliveries.rs`'s
  `the_sidecar_entry_is_the_delivery_the_run_reading_schema_states` reconciles the
  sidecar's type with the schema.

### Answered at hand-off — ruled

**Ruling: the manager ruled the rule below on the plan node `op-envelope-outcome`, as an
amendment of rule 5 of the per-receiver ruling above, and rule 6 as an amendment of entry
64's receipt.** It replaces that rule 5, and wherever the per-receiver ruling's other rules
say when an envelope is answered or what holds a later one, this is what they now say. The
cancel exception below keeps its first point and loses what it said of held envelopes,
since none is held. Entry 136 records the bundle versions it raised.

**What was wrong.** Under the per-receiver ruling an envelope carrying a live note committed
its other commands as it was handed, but its one `CommandOutcome` was written only once
every receiver had answered, and a receiver answers only when its running turn ends. A later
envelope naming that node was held behind the note. So `[amend X, note X]`, and a later
`[amend X]`, to a node whose worker was in a turn of hours went unanswered for hours, which
a manager cannot tell from a lost message: in one recorded run two such envelopes waited
more than four hours behind one turn. Separately, the reconciler claimed every fresh
envelope up front, and an error processing one aborted the pass and left the rest claimed
in memory until a later driver's recovery.

**The rule this build applies.**

1. **An envelope's `CommandOutcome` is written when its notes are handed to their
   receivers' inboxes, on the pass that hands them off.** A note waiting for its
   receiver's turn has the per-command result `queued`, a new `CommandVerdict` variant
   (`"queued"` on the wire). Every other command's result is what it was. The envelope is
   `applied` when nothing refused. A note a committed `withdraw-note` took back before it
   was handed is still refused there, and such an envelope is answered applied in part.
2. **The receiver's later take or refusal is that note's own record, and the outcome is
   never rewritten.** A note a turn takes, or a delivery carries, is journalled as its
   `edit-committed` `note-delivered` operation, naming its envelope and index, as before.
   A note its receiver refuses is journalled as its own `edit-rejected`, naming its
   envelope and the note's `index` (a key that record gains, optional, so a record
   written before it reads unchanged), and is surfaced as any refusal is. A note never
   offered because an earlier note of its envelope to the same receiver refused is
   journalled refused the same way, since its envelope's answer said `queued`. `status`
   shows each. The `turn` entry 133 puts on a delivered note's result is then on that
   note's `note-delivered` record alone, since the result it would sit on is `queued`. A `withdraw-note` of a queued note is still answered as entry 133 states: it
   answers its envelope again with that note refused, since withdrawing is a later
   command and not the receiver's answer.
3. **Only a later note to the same receiver keeps order behind an outstanding note** —
   *amended: only one of the same delivery mode, see* Ordered per delivery mode *below.* It
   is judged and answered on the pass that claims it, its note `queued` too, and waits
   in the driver, unoffered, until the earlier note to that receiver is answered, so a
   receiver takes its notes in the order they were sent. A later non-note command naming
   that node commits at once, and nothing else waits behind a note. A `cancel` of the node
   answers, in its conversation's place, each note to it outstanding — offered or still
   waiting behind another — `refused` and naming the cancel, as the exception below
   states; those notes' envelopes keep the outcome they were given.
4. **A live driver answers every envelope it claims.** An envelope whose processing fails
   is answered `applied: false`, its reason naming the failure, unless it was answered
   before it failed, and every envelope claimed with it is still processed and answered on
   that pass. Only a failure to write that answer ends the pass, and the answer and the
   envelopes the pass had not reached are kept for the same driver's next pass, which
   writes the answer first. An undecodable record whose refusal cannot be answered is kept
   the same way.
5. **`channel/deliveries.json` and `status` keep telling which notes wait in which inbox**,
   with `queued` in place of a held envelope where that is now the state. The sidecar's
   `Delivery` gains `{state: "queued", node, since, deadline?}`, which this build writes
   for every note it has handed off and not recorded an answer for. `delivering` and
   `held` stay in the type, read from a driver built before this, and this build writes
   neither. `status --json` carries the queued notes additively, as an `inbox` array of
   `{envelope, delivery}` on `RunReading`, omitted when empty, so the reading's
   `schema_version` stays `1`. The human `status` prints an `inbox:` line for each, and a
   `note:` line with what became of each of the latest five notes answered `queued` that
   have left their inbox. A driver that dies with notes queued leaves what it wrote down
   for their envelope, and the next driver journals a refusal of each that has no record
   of its own, as it did for a note it was still delivering, without writing the outcome
   again.
6. **The `reply` receipt gains one optional key, `notes`**, as entry 64 now states.

**What this build does.** `tests/note/main.rs` drives each rule through the binary:

- `an_envelope_is_answered_as_its_note_is_queued_and_the_receiver_takes_its_notes_in_order`
  holds a worker's turn, sends `[amend X, note X]` through `reply`, and reads the outcome,
  the receipt, the journal, `status`, `status --json` and the sidecar while the turn is
  held. It then sends `[amend X]` and `[note X]`, and once the turn ends reads both notes
  journalled in the order sent with no outcome rewritten.
- `a_queued_note_its_receiver_refuses_is_journalled_and_leaves_its_outcome_as_it_was`
  covers rule 2's refusal.
- `an_envelope_whose_processing_fails_is_answered_refused_beside_those_claimed_with_it`
  covers rule 4 with a failpoint, the driver still running.
- `a_receiver_still_delivering_when_its_driver_died_is_refused_by_the_next` covers the
  successor's refusal of a queued note.
- `notes_to_one_conversation_are_delivered_and_recorded_in_the_order_they_were_claimed`
  covers rule 3's order with three envelopes to one receiver, and
  `a_cancel_refuses_the_note_offered_to_its_node_and_the_one_queued_behind_it` covers a
  cancel refusing a note still waiting behind another.
- `status_names_each_receivers_inbox_and_drops_each_as_it_answers` and
  `status_shows_a_pending_notes_deadline_beside_its_delivering_state` cover rule 5's
  readings.

The other journeys the two sections above name are updated to these rules, and those named
for a hold that no longer exists are renamed for what they now prove:
`nothing_but_a_later_note_to_its_node_waits_behind_a_waiting_note`,
`a_note_waiting_on_a_receiver_holds_back_no_edit_to_any_node`,
`a_queued_note_its_receiver_refuses_is_journalled_and_leaves_its_outcome_as_it_was`,
`a_cancel_waits_on_no_other_nodes_note_in_an_envelope_that_amended_its_node` and the cancel
journey above. `status_reads_a_held_delivery_as_delivering_and_what_waits_behind_it_as_held`
and `a_later_edit_to_a_node_a_held_envelope_names_waits_behind_that_envelope` are replaced
by the first journey listed here, which reads the same sidecar and `status` lines and the
same unreadable sidecars.

`src/engine.rs`'s
`a_cancel_preempts_the_notes_queued_for_its_node_and_nothing_waits_behind_them`,
`nothing_waits_behind_an_outstanding_note_and_the_sidecar_names_each_queued` and
`a_receivers_waiting_notes_are_offered_once_the_earlier_note_is_answered` drive the real
reconciler with deliveries outstanding, and
`answers_a_pass_could_not_write_are_kept_with_what_it_had_not_reached` drives it over a real
queue whose outcome log refuses a write and then takes one. `src/views.rs`'s
`status_names_the_latest_queued_notes_results_and_counts_the_rest` holds the bound on the
`note:` lines.

### Ordered per delivery mode — ruled

**Ruling: the manager's task for the plan node `op-live-notes` reverses rule 3 of
*Answered at hand-off* above as far as it orders a receiver's notes across delivery
modes.** Live notes to one receiver keep the order they were claimed in among themselves,
and so do turn-end notes; neither waits on the other. Everything else rule 3 says — a later
non-note command commits at once, and a `cancel` answers each note to its node outstanding,
offered or waiting — stands.

**What was wrong.** Rule 3 held every note handed while an earlier note to the same
receiver was outstanding, whatever either note's `deliver`. A `turn-end` note is
outstanding for as long as the receiver's turn runs, so a `live` note sent after one waited
in the driver, unoffered, until that turn ended — the one wait a live note exists to cut
short. On this host, run
`Material-and-sheet-checks--frames-on-demand--camera-retries--agent-context-and-slicing-fixes-for-the-print-stack-6`,
node `po-context-r3`: one worker turn ran from 00:14:45 to 04:55:15 on 2026-11-16; a
turn-end note (envelope 14) was admitted at 02:04:23; a later live note (envelope 15) had
no `note-admitted` record until envelope 14 was withdrawn at 04:54:45, and was then offered
and `turn-interrupted` the turn in 82 ms. The turn was interruptible throughout, and the
per-receiver order alone held the correction for two hours and fifty minutes. onejudge
already lets an interrupt note pass a queued turn-end note
(`an_interrupt_note_queued_behind_a_turn_end_note_still_redirects_the_live_turn`); this
order defeated it before the note reached onejudge's inbox.

**The rule this build applies.** A receiver's notes of one envelope are one lane, offered
in command order by one delivery thread, and a lane carries the modes of its notes. A lane
waits in the driver, unoffered, only while an earlier envelope's lane to the same receiver
— offered or itself waiting — carries a mode it carries: a live note behind an earlier
live note, a turn-end note behind an earlier turn-end note. A live note handed while only
turn-end notes to its receiver are outstanding is offered to the running turn at once.
When a lane is answered, every waiting lane to that receiver no earlier lane now holds back
is offered. One envelope carrying both modes to one receiver keeps its own command order,
and so keeps its place in both orders.

**What this build does.** `tests/note/main.rs`'s
`a_live_note_interrupts_the_running_turn_past_a_pending_turn_end_note` holds a worker's
turn, admits a turn-end note to it and then a live note, and reads the live note interrupt
that held turn and be recorded `turn: interrupted` before the turn is released, and the
turn-end note recorded `turn: turn-end` afterwards; held behind the turn-end note, the live
note is never recorded and the journey times out. `src/engine.rs`'s
`a_live_note_waits_behind_live_notes_alone_and_a_turn_end_note_behind_turn_end_ones` drives
the real reconciler's lanes across both modes, and
`a_receivers_waiting_notes_are_offered_once_the_earlier_note_is_answered` and
`notes_to_one_conversation_are_delivered_and_recorded_in_the_order_they_were_claimed` still
hold live notes in their claimed order.

**Alongside it, on the same node.** The cancel exception below answers each note to the
cancelled node outstanding in its conversation's place; it now does so only for a note it
withdrew from the conversation, or one never offered. On this host a cancel's preempt
recorded `edit-rejected … not delivered` 70 ms after the worker had received the note, because
taking it back failed and the refusal was written anyway. A note a turn already took is
recorded by its delivery, delivered, and the lane's later notes are refused as preempted —
`tests/note/main.rs`'s
`a_cancel_racing_a_delivery_a_turn_already_took_leaves_the_note_recorded_delivered` holds
the delivery in that window with a failpoint.

### A `cancel` preempts the note its node never answers — proposal, open

**Proposal, for the planner who owns the contract: the hold above gains one exception,
for `cancel`.** The sentence in the Channel paragraph this would amend is the one this
entry's ruling put there — *An envelope claimed behind one awaiting a live note's answer
is held, in claim order, only when it names a node the envelope awaiting the answer
names, or a node an envelope already held behind it names*. The rule below is the one
the manager approved under correlation `c-2c00415dc5cea11eaa9b723800ce41c3` and this
build implements; the contract's own wording is unchanged until it is ruled on.

**What was wrong.** The hold has no time limit, and a delivery cannot be interrupted: a
worker inside a tool call that never returns never answers its note. A `cancel` of that
node — the one lever for stopping it — names the node, so it was held behind the note,
and so was every envelope naming the node claimed after it. In the recorded incident a
tool wait ran for over nineteen minutes, three envelopes including the cancel stayed
claimed with no outcome, and recovery took stopping and adopting the whole run.

**The rule this build applies.** When an envelope that cancels node X is claimed, and
that envelope's own validation — its author's grants included — would apply it against
the record as it stands, so that a cancel its envelope refuses preempts nothing and is
held and answered as any envelope naming X is:

1. **It preempts X's outstanding live-note delivery.** Each envelope whose delivery is
   waiting on X's conversation is answered in its place, with the existing `refused`
   command verdict on each live note into X not yet taken and a reason naming the
   cancelling envelope by id — `preempted by envelope <id>, which cancels node '<X>'` —
   and journalled as any refused envelope is, through `edit-rejected` and its surface.
   Its other commands are answered as a refused envelope's are: a note another
   conversation already took is `delivered`, and a command the delivery never reached
   is `validated`. A late answer from the preempted delivery writes no second outcome
   and no second record.
2. **It breaks the indirect hold, in order.** Every envelope held naming X that was
   claimed before the cancel is reconciled in claim order, ahead of it, through normal
   validation, and gets its usual outcome and record — except a held live note to X,
   which is answered `refused` as preempted by the same cancel rather than delivered,
   since delivering it would hold the cancel again.
3. **Then the cancel applies**, interrupting the dispatch as a cancel already does.
4. **The one reordering.** An earlier held envelope naming X that also waits on another
   node Y's outstanding note cannot be applied in part, so the cancel overtakes it. It
   stays held behind Y, and once released it is validated against X's cancelled state —
   applied or refused on its merits — and answered either way. Envelopes claimed after
   the cancel still wait behind it, as they would have.

   **Its second instance**, ruled by the manager under correlation
   `c-5c26b236ce422980982aa3a1ed425a11`: an envelope already *outstanding* that names X
   while its delivery waits on another node Y's conversation — `[note Y, amend X]` — is
   overtaken too, so a cancel of X never waits on Y's worker. Under the per-receiver rule
   above, nothing of it but its notes is outstanding — the `amend` of X committed as it was
   handed, ahead of the cancel claimed after it — so what is left of this instance is its
   notes: a receiver X whose conversation is being waited on is preempted as point 1 says,
   one not yet offered is refused as preempted by its own delivery thread, and the
   envelope's other receivers are left to their conversations. The envelope gets exactly
   one answer once they have, **applied in part** where a note to X was preempted beside
   commands that committed.
5. **Everything else keeps the ordering above**: envelopes claimed after the cancel, and
   every envelope that cancels nothing.

No `CommandVerdict` and no journal kind is added: a preempted note is `refused`, and its
reason is what tells it from any other refusal.

**What would close it.** A ruling adding the exception to the Channel paragraph, as
these five points state it.

**What this build does.** `tests/note/main.rs`'s
`a_cancel_preempts_the_unanswered_note_to_its_node_and_what_waits_behind_it` holds
`build`'s turn for the whole journey with a note to it unanswered — in an envelope also
carrying a note to `lint`, offered at once to `lint`'s own held turn, and an amend of
`lint`, committed as the envelope was handed — and an `amend` of `build`, a second note
to it beside a command that refuses on its own, a cancel of it in an envelope that
refuses and one from an author the run never declared queued behind, and then cancels
`build`: neither refused cancel preempts anything; within thirty seconds of the valid
one the amend is applied ahead of it and both refused cancels refused ahead of it, both
notes to `build` are refused naming the cancel and journalled once each, the second
envelope's own refusal is kept and journalled, the second note never reaches a worker,
the cancel is applied and `build` settles cancelled — and the preempted delivery's late
answer, read while `lint`'s held turn keeps the run driven, records nothing a second
time. Once `lint` answers, the first envelope is answered once, applied in part — its
note to `build` refused, its note to `lint` and its amend applied — and `status` names no
envelope claimed with no outcome.
`a_cancel_overtakes_an_envelope_also_waiting_on_another_nodes_note` is point 4: the
cancel is applied while `lint`'s note still waits, a held live note to `build` that also
names `lint` is preempted at once rather than overtaken, and the envelope naming both
nodes is judged after the cancel once `lint`'s note is answered.
`a_cancel_overtakes_an_envelope_naming_its_node_and_delivering_elsewhere` is point 4's
second instance, `[note lint, amend build]` waiting on `lint`: the cancel of `build` is
applied within thirty seconds with `lint`'s turn still held, and once it is released the
envelope is answered once, applied, its note and its amend each recorded once, the amend
ahead of the cancel. `an_untaken_note_into_a_cancelled_node_is_preempted_beside_one_another_node_read`
holds `[note lint, note build]` with both notes offered: the note to `build` is refused
naming the cancel as soon as the cancel is claimed, and once `lint` answers the envelope
is answered once, applied in part — `applied` for the note `lint` read, `refused` for the
one the cancel preempted. `a_cancel_beside_a_live_note_is_applied_as_its_envelope_is_handed`
holds `[note lint, cancel build]` on `lint`: its cancel is applied within thirty seconds
with `lint` still held, a second cancel of `build` is refused for a node already parked,
and once `lint` answers the envelope is answered once, applied, its cancel recorded once.
`src/engine.rs`'s
`a_cancel_preempts_its_nodes_note_and_overtakes_only_what_waits_elsewhere` drives the
real reconciler with deliveries outstanding — one of them past a note another
conversation already read, which is answered `delivered` — and answers them one at a
time.

## 109. A dispatch that died after its work landed was said to leave a branch that may carry finished work — RESOLVED

**Ruling: the user accepted onepipeline#561 with its fix stated, and ruled it into the
plan `accepted-followups-1002` (node `op-death-guidance`); the planner who owns the
contract fixed the three forms there, and ruled on that node that they govern the tail of
the line rather than its opening.** The `died:` line of `results` and the failed node's
line of `status`, for `dispatch-died` and `provider-failed`, say where the work stands in
exactly one of three forms: landed on its base at the landed commit, where the run
recorded the node's `merge-completed`; retired as holding no work beyond its base, where no
landing is recorded and an idle pass of the run's driver retired the branch; and otherwise
the branch that may carry finished work, at its head where one is recorded.
`provider-failed` keeps its own opening, `the provider killed the dispatch (<cause>)`.

**What was wrong.** The contract said the per-node views, wherever a branch and a head are
present, say the branch may carry finished work and name that commit. A worker that
published `local-direct` and then lost its harness left both, and its branch had already
been retired by the landing — so the run sent a manager to recover work from a branch that
no longer existed, said nothing of the landing, and invited them to redo work already on
the base. `branches-retired` was not folded into the run's projection at all, so a branch
an idle pass deleted read the same way.

**What this build does.** The projection keeps each node's base, off its session's
`session-opened` and its landing's `merge-completed`, and the branches the run's driver
retired, off its `branches-retired`; a later session opening on a retired name takes it
off again. The checkpoint moves to schema 9 for it. `tests/e2e/lifecycle.rs`'s
`a_dispatch_that_died_rather_than_failing_its_task_settles_naming_what_killed_it` and
`a_dispatch_whose_member_died_is_settled_from_the_classification_its_producer_published`
publish, land and then die, and read the landed form off both views;
`tests/e2e/retirement.rs`'s `a_died_dispatchs_branch_a_pass_retired_is_named_as_retired`
reads the retired form once the driver's pass deletes the branch; and
`a_dispatch_that_died_before_anything_was_committed_names_its_branch_and_no_commit` still
reads the unchanged line. Each node settles with the status and outcome word it did before.

## 110. A node's work could only be landed, never kept — RESOLVED

**Ruling: the planner who owns the contract added the node field `publish` and the
outcome `preserved`, verbatim, for the measurement spikes of
`ai-orchestrator#1508`; `docs/contract.md`'s plan-schema paragraph states both.** A
spike measures a real system and keeps its harness and its measurements on a branch
for the plan's later workers. That work must reach them without landing on the base,
and the user ruled that the worktree is released at once and only the branch stays,
put on the origin with `onevcs preserve`. Every lifecycle node published at closeout
under its identity's policy, which lands the work or opens a change request; the
nearest lever, `draft: true`, leaves a change request open, and is refused on a
`local-direct` identity.

**The field.** `publish` on a lifecycle node — `onepipeline.publish` in a task's
metadata, carrying the same JSON value — is `"land"`, the default and omitted when it
is, or `"preserve"`. It is a schema-3 field, refused by its own name below that
version whatever it carries, as `draft` is. `"preserve"` is refused on a direct node,
a `kind: human` node and an `expects_no_diff` node, beside `draft: true`, and on any
node that depends on one, because nothing a dependent built on it would ever reach a
base; any other value is refused. Each refusal names the node and the rule, at the
boundary every plan and every edited graph crosses, so an `add` cannot bring back what
a launch refused. A preserve node keeps every other lifecycle rule, the required
`title` included.

**The closeout.** After the node's steps finish, no drafter runs and nothing is
published. A branch level with its base settles `failed` as `empty-branch`, exactly as
under a publication. Otherwise the session is closed — which commits whatever its
worktree still holds and hands the branch back to the execution checkout, so what is
kept is everything the session made — and `onevcs::preserve` then puts the branch on
the identity's origin. Nothing is pushed from a session that has not closed: a close
`onevcs` refuses — it does while a process is still working inside the session — is
asked again for the grace the session relay already gives one, and a session still
refusing then settles `failed` under `infrastructure-failure` naming the refusal, with
nothing pushed. The node settles `done` with outcome **`preserved`**, carrying
`branch`, `head` and `remote`, the last `pushed`, `already-on-origin` or `no-remote`
as `onevcs::Preserved` answered. A preservation the sibling refuses settles `failed`
under `infrastructure-failure`, carrying the branch, the commit its work stands at and
`onevcs`'s own reason; the branch stays on this host at that commit. The sibling's own
`branch-preserved` record reaches the run's journal through the session's stream,
read through after the preservation.

**Why the close comes first.** The approved text lists the preservation before the
close, and this build closes first. `onevcs` offers no way to commit a session's
worktree without publishing it except the close, so a preservation made while the
session was open would put on the origin only what the worker had committed, and the
close would then commit the rest onto a branch the origin no longer matched — a
settlement naming a head the work had moved past. Closed first, the head the
settlement names is the branch's tip on the origin and on this host alike. Nothing
the contract names changes: the field, its values, the metadata key, the load rules,
the outcome word and the three settlement fields are exactly as approved.

**Where it reads.** `status` names each such node `preserved — kept on <branch> at
<head> (<remote>)`; `results` puts the same beside `done (preserved)`; `monitor` and
`watch` give its `node-settled` line `branch=`, `head=` and `remote=` and never cut
it. The run's `result.json` node carries `remote` beside `branch` and `head`, which
moves that document to schema 6; `summary.json` carries every such node under
`preserved` (entry 56), which moves it to schema 10; and the fold checkpoint keeps
each `remote`, which moves it to schema 10. The outcome is in
`engine::SETTLEMENT_OUTCOMES`, so the one-vocabulary gate holds it apart from every
publication word.

**The block below is the source.** `tests/contract.rs` parses it out of this file and
holds the field, its values and its metadata key to the plan schema and to the
contract, the remote words to `onevcs::Preservation`'s own spelling, and the
settlement fields to the summary's entry; `engine::tests` holds the outcome to the
constant this build settles under.

```json
{
  "node_fields": ["publish"],
  "metadata_key": "onepipeline.publish",
  "values": ["land", "preserve"],
  "default": "land",
  "outcomes": ["preserved"],
  "status": "done",
  "settlement_fields": ["branch", "head", "remote"],
  "remote": ["pushed", "already-on-origin", "no-remote"]
}
```

Driven end to end, against the real linked `onevcs` over a bare origin on disk, by
`tests/e2e/publish_preserve.rs`:
`a_preserved_node_puts_its_branch_on_the_origin_and_lands_nothing` holds the branch on
the origin at the settled head, the base unmoved, no drafter and no change request on a
`change-open` identity with a drafting graph named, the branch read against the node's
bar before the close, the session closed with its worktree gone, `result.json`,
`summary.json` and all four views;
`a_preserved_node_whose_identity_has_no_origin_settles_no_remote` and
`a_preserved_branch_the_origin_already_carries_settles_already_on_origin` hold the
other two remote words;
`a_close_refused_for_a_moment_is_asked_again_and_everything_the_session_made_is_kept`
and `a_session_that_will_not_close_is_not_preserved` hold the close's refusal, a worker
leaving a process in its worktree for a second and for a minute;
`a_preserved_node_whose_base_already_carries_its_commit_settles_no_changes` holds the
other reading of a level branch; `a_preserved_node_level_with_its_base_settles_empty_branch` and
`a_refused_preservation_fails_the_node_and_leaves_the_work_on_the_local_branch` hold
the two failures, the second reading the branch and its commit off the checkout after
the session closed; `a_node_stating_land_publishes_exactly_as_one_stating_nothing`
holds the default; three loader journeys hold every refusal through `plan check` and
`start`; and `a_live_edit_adding_a_dependent_of_a_preserved_node_is_refused` holds the
dependency rule against an edited graph.

## 111. A waiting human approval could not be given new prerequisites — OPEN

**Proposal (for the planner who owns the contract): the live-edit table
`docs/contract.md` defers `reparent`'s validation to — ai-orchestrator's
`docs/orchestration.md#live-graph-edits` — states the exception this build
applies.**

```diff
-reparent: refused for any node with a recorded status
+reparent: refused for any node with a recorded status, except a `kind: human` node
+          that is waiting and has no attestation
```

**What this rests on.** The user accepted onepipeline#668 at high priority with
this fix stated, and the plan that dispatched it ruled the rule above and the
cleared wait below. `docs/contract.md` names no `reparent` rule of its own — its
channel paragraph takes the edit table's validation semantics exactly — so the
sentence to change is the table's, restated here until ai-orchestrator adopts the
release carrying it.

**What was wrong.** `reparent` was refused for any node the journal had recorded a
status for, as "already started". A `kind: human` node is recorded `waiting` the
moment its prerequisites are done, because `attest` is judged against what the
journal recorded. So once an approval began waiting, a manager could not add or
change a prerequisite it had to come after, and every other edit in the same
envelope was refused with it. The approval's ordering then rested on the manager
remembering not to attest it early.

**What this build does.** A `kind: human` node recorded `waiting` and not attested
is exempt from the refusal. Nothing was dispatched for it, so new prerequisites
come after nothing it did. A lifecycle node waiting on a human *step* records the
same `waiting` but has already run steps on a branch, and is still refused, as are
an attested approval and running work. Every other op's rules are unchanged.

Accepting the reparent **clears the approval's recorded wait**, in the fold and in
the frontier `reply` judges a whole envelope against alike. A recorded `waiting`
survives the derivation, so left standing it would keep the approval attestable
ahead of its new prerequisites. Cleared, the approval re-derives from them. While
any is unfinished it reads `pending` or `blocked`: `attest` refuses it, no view
offers it as an action, and its dependents stay blocked. Behind a failed one it is
`skipped`, as any human node behind a failed dependency is. Once every one is
`done` it derives `waiting` again, the scheduler records it, and `attest` completes
it. The `edge-removed` and `edge-added` records and the store write-back are those
of any reparent.

`reply`'s whole-envelope check now also folds an `attest` onto the frontier the
next command is judged against, recording the node `done` as the reconciler's fold
does. So an envelope that attests an approval and then reparents it is refused
whole on both paths, rather than accepted by `reply` and refused by the
reconciler.

**Versions.** The envelope, the plan schema, the CLI's flags and every record's
shape are unchanged. The fold checkpoint moves to schema 11: a version-10 fold of
a journal holding such a reparent still carries the wait, and resumed from it would
offer the approval for attestation ahead of its new prerequisites.

**Where it is held.** `tests/e2e/malformed_envelopes.rs`'s
`a_waiting_approval_reparented_onto_unfinished_work_waits_for_it_again` pauses a
run at a waiting approval, reparents it through `reply` onto an added agent node,
and reads the re-gate off `status`, `results`, the edge records and a refused
`attest`; adopted, the new node runs, the approval waits again, and once attested
its dependent runs and the run completes.
`an_envelope_attesting_an_approval_then_reparenting_it_is_refused_whole` has
`reply` and the reconciler refuse that envelope with nothing of it applied, and the
reconciler then accept a reparent of the approval while it still waits;
`an_envelope_reparenting_an_approval_then_attesting_it_is_refused_whole` and
`an_envelope_attesting_an_approval_twice_is_refused_whole` hold the frontier
`reply` judges an envelope against to the reconciler's on both paths; and
`a_waiting_approval_reparented_onto_work_that_fails_is_skipped` holds the skip
behind a failed prerequisite, with no attestation offered or accepted. In
`src/edits.rs`, `reparent_takes_a_waiting_unattested_approval_and_clears_its_wait`,
`reparent_still_refuses_every_other_recorded_node` and
`an_attest_then_a_reparent_of_the_same_approval_is_refused` hold the rule and the
frontier; `src/projection.rs`'s
`a_reparented_approval_re_derives_its_wait_from_its_new_prerequisites` holds the
fold, including the skip behind a failed prerequisite.

This arrives with a **patch** version bump: it is a `fix` for a refusal nothing
could work around, and it adds no interface: no op, field, flag or record shape.

## 112. Preserve dependents start from kept branches (amends 110) — RESOLVED

**Ruling: the user approved the design for the shared-harness spikes of
`ai-orchestrator#1508` — a preserve node may depend on preserve nodes, its session
starts from the kept branch of the candidate whose stacking chain contains every
other, and stacking follows same-repository preserve base chains only; the manager
ruled it onto `docs/contract.md`'s plan-schema paragraph.**
A preserve node may depend on any number of preserve nodes; a landing node (`publish` omitted or `"land"`, including `draft: true`) depending on one is refused with `depends_on_preserved` at load and every live edit. A node that lands nothing (a direct node, a `kind: human` or `kind: command` node, or an `expects_no_diff` node) may depend on one as an ordering edge: it is dispatched after the preserve node settles, and the edge gives it no session base and the preserve node no stacking ancestry. Among its same-repository in-run preserve dependencies, none leaves placement unchanged, one is its base dependency, and several select the candidate whose stacking chain contains every other candidate. A stacking parent is the node's own base dependency: every link is a same-repository preserve dependency whose kept branch supplies the session base. Ordering-only paths through another repository, landing work or a non-lifecycle node never count as ancestry. Independent candidates are refused as a fan-in naming the node and candidates: a session starts from one kept branch and merging kept branches is not supported. A same-repository preserve dependency beside the node's own `base_branch` is refused as two answers to where its session starts. At dispatch, `SessionRequest.base` is the base dependency's settled kept `branch`, including a retry replacement's branch and when the dependent continues its own branch through retry or resume; the dependent's new branch still uses the branch template. A base dependency recorded `done` without a branch fails the dependent as `infrastructure-failure`, naming the dependency, before any dispatch, without falling back to the default base. Cross-repository preserve dependencies order only: the dependent starts from its own repository's base and refers to the other repository's work. Cross-DAG references are unchanged. Failed or skipped dependencies skip their dependents; retry re-points them to the replacement, whose kept branch supplies their base. Unequal repository spellings on a preserve edge must both resolve to readable identities or the edge is refused at load and live edit, naming both spellings; equal spellings still denote the same repository when identity lookup is unreadable. If dispatch-time identity resolution changes the accepted base decision, the dependent fails as `infrastructure-failure` before dispatch.

This compatible relaxation follows engine v0.61.0: the first engine release containing this entry accepts these edges. Schema version remains 3 and no serialized shape changes. Released engines through v0.61.0 refuse preserve-on-preserve with the existing `depends_on_preserved` reason rather than silently losing placement.

```json
{
  "amends": 110,
  "schema_version": 3,
  "accepted": {
    "id": "A",
    "repo": "service",
    "persona": "engineer",
    "title": "feat: measure A",
    "publish": "preserve",
    "deps": [
      "H"
    ]
  },
  "dependency": {
    "id": "H",
    "repo": "service",
    "persona": "engineer",
    "title": "feat: shared harness",
    "publish": "preserve"
  },
  "landing_values": [
    "land",
    null
  ],
  "fan_in_candidates": [
    "H",
    "A"
  ],
  "fan_in_reason": "a session starts from one kept branch and merging kept branches is not supported",
  "base_conflict_reason": "two answers to where its session starts"
}
```

## 113. A driver that took over a run never answered what its predecessor claimed — OPEN

**Proposal, for the planner who owns the contract: the Channel paragraph's
*Every envelope the reconciler claims is answered* extends across a driver's
death, and the records an envelope's effects leave name it.** The sentence this
would amend is that paragraph's own: it promises an answer to every claimed
envelope but says nothing of an envelope claimed by a driver that died before
answering it. The rule below is the one the user accepted under onepipeline#795
and this build implements; the contract's wording is unchanged until it is ruled
on.

**What was wrong.** A claim moves the `commands` queue's cursor past an envelope
before anything answers it, and until it is answered the envelope lives only in
the driver's memory — held behind a live note, or on the thread delivering one.
A driver that dies there takes the only copy with it, and the next driver claims
only what is past the cursor. In the recorded incident the host killed a
manager's attached driver holding four envelopes — two live notes, a monitor
reply and an `amend`. The adopting driver applied none of them, `status` went on
listing them as claimed with no outcome, and the manager rebuilt and resent each
by hand against its own receipt's *never send it again*.

**The rule this build applies.**

1. **A driver starting on a run answers what was claimed before it.** Before it
   claims anything itself — on adoption, and on every driver's first pass — it
   takes every envelope at or below the cursor with no `command-outcomes.jsonl`
   line, the list `status` prints as *claimed with no outcome*, in claim order and
   ahead of every fresh claim, and reconciles each to an outcome. `reply`, when it
   becomes the run's writer because its driver has gone, does the same first —
   and one that finds nothing driving while such envelopes stand queues its own
   behind them and reconciles the queue, rather than applying its own ahead of
   envelopes submitted before it. The cursor never moves back and `onemessagebus`
   is unchanged: recovery reads the channel's own `commands` log, cursor and
   outcome log.
2. **Each is applied at most once.** `edit-committed`, `command-accepted` and
   `edit-rejected` carry an optional `envelope` — the claimed envelope's id, an
   unsigned integer — as does `note-shown` for a note an envelope delivered, and
   the `note-delivered` operation inside `edit-committed`. Before reconciling a
   recovered envelope the driver reads the journal for a record naming it: one the
   journal holds an `edit-committed`, `command-accepted` or `note-shown` for is
   answered `applied`; one it holds only `edit-rejected` records for is answered
   `refused`, each command recorded refused with the reason recorded beside it and
   every other `validated`; neither is applied, judged, or offered to a
   conversation again, so a note already delivered or shown is never delivered
   twice. Only an envelope with no such record is judged, which is its first
   judgment. Only a record of this engine's that decodes as its kind's payload
   is evidence: one missing a field or carrying one of the wrong kind is a record
   of no envelope's, and a record written before the field existed names none.
3. **A note `cancel` preempted is not recovered**: its `refused` answer is already
   its outcome line (entry 108).
4. **Nothing else moves.** No command, no reply-envelope field and no journal kind
   is added; the new key is optional, omitted where absent, and every record
   written before it reads as it did. `status`'s *claimed with no outcome* line
   says the run's next driver answers each.

**An envelope journalled part way is finished, not dropped.** An envelope's
commands are journalled one record each and its outcome line after them, so a
driver can die between two of an envelope's records. Its writer writes down, in a
private file of the run's directory named by the envelope's id, every operation an
envelope of several commands commits — each note's disposition included — before
the first record, and that file stays until a driver starting on the run finds the
envelope answered. The adopter answers such an envelope `applied` only after
committing, in command order, the operations of every command without a record, so
each command has exactly one record and no note is offered again. Where that file
is missing, unreadable, or names another envelope, nothing more of the envelope is
committed and it is **not answered**: `status` goes on naming it claimed with no
outcome, its submitter is told nothing false, the planner is surfaced an
`envelope-unrecovered` naming the command it was journalled through, and the next
driver starting on the run tries again.

**A recovered live note reaches the adopter's dispatch.** A conversation that ran
inside the dead driver answers nothing, so the adopter offers it the note, is told
nobody took it, and records it `carried`. Any dispatch of a node — the adopter's
first included, not only a resumed one — now waits, as a re-dispatch already
waited, for a note delivery to that node still being answered to reach the record,
for at most the same patience; so the adopter's dispatch is composed with the note,
and its worker's opening turn carries it.

**In claim order.** An envelope the journal holds evidence of is answered in its
turn among the envelopes taken back, never ahead of an earlier one still to be
judged, so effects land in the order the envelopes were claimed. A record no build
decodes is refused as it is taken back, ahead of them, since nothing of it applies.

**The published bundle.** `schemas/events.json` is regenerated with the optional
key in those four documents, at the bundle version `1.1.0` the contract's event
bundle paragraph names and `tests/contract.rs` holds to `EVENTS_BUNDLE_VERSION`.
Each payload id stays `agent.pipeline.<kind>@2`, and a reader of the earlier
documents reads every record this build writes. **Proposed beside the rule:** the
paragraph raises the bundle to `1.2.0` for the additive key, so a host linking the
bundle by its pin can tell the two documents apart.

**What would close it.** A ruling adding points 1 to 3 to the Channel paragraph,
and the bundle version to the event bundle paragraph.

**What this build does.** `tests/e2e/driver_exit.rs`'s
`an_adopter_answers_the_envelopes_its_dead_driver_claimed_and_never_answered` has a
driver claim a live note into a node whose worker turn is held and an `amend` of
that node behind it, and kills the driver with both submitters waiting; a later
`amend` of the node is then queued behind them. The adopter commits the claimed
amend under its envelope id, and the later one after it, records the note's
delivery exactly once under its id, answers all three — each waiting `reply` exits
`applied` — and `status` names nothing claimed with no outcome; the adopter's own
dispatch of the node is composed after the note's answer, and its worker's opening
turn is the one turn of the run carrying the note.
`an_envelope_journalled_and_never_answered_is_answered_from_the_journal_and_not_applied_again`
leaves six envelopes journalled with no outcome line: an applied edit, answered
`applied` and committed once; a refusal beside a validated sibling, answered with
the very outcome it had, with no second `edit-rejected` and no second offer to its
node validator; a `finding`, accepted once; a record no build decodes, refused
again with nothing journalled twice; an edit whose record names no envelope, as an
older build wrote it, which is judged and committed again; and a two-command
envelope whose driver died between its two records, whose second command the
adopter commits after the adoption, each command recorded exactly once, in command
order.
`an_envelope_whose_write_ahead_cannot_be_read_is_left_unanswered_and_surfaced`
leaves four half-journalled envelopes whose files are removed, torn, replaced by
another envelope's, and cut one command short: none is answered, none commits its
second command, each is surfaced and keeps its file, and the file of an envelope
answered before the driver died is removed. `a_recovered_envelope_committed_ahead_keeps_what_a_later_half_journalled_one_needs`
has a `reply` take the run over and reconcile, with no delivery thread, a held
two-command envelope ahead of a half-journalled one: the later one is still
finished from its own file, each command recorded once.
`a_reply_that_takes_the_run_over_answers_what_the_dead_driver_claimed_before_its_own`
kills a driver judging an `add`, then submits the same `add` from a `reply` that
finds nothing driving: the claimed one is applied and its waiting `reply` told so,
and the second, judged after it, is refused. `tests/note/main.rs`'s
`a_note_waiting_on_a_held_turn_leaves_the_run_journalling_its_dispatch` reads the
envelope id off a live note's `edit-committed`, its `note-delivered` operation and
its `note-shown`.
`a_journalled_record_that_does_not_read_as_its_payload_is_no_proof_an_envelope_applied`
damages the record of an applied edit so it names its envelope and no command: the
adopter judges the envelope again and commits it under its id.
`a_run_journalled_before_records_named_their_envelope_reads_the_same` reads a run
through `status`, `results`, `runs` and `watch` with every `envelope` key and with
none, and `src/payload.rs`'s
`a_record_written_before_records_named_their_envelope_still_reads` holds each of the
four documents to an older record and a newer one.

## 114. A launcher that starts runs between stages of its own held no session, so the stop guard let the turn end between them — OPEN

**Proposal, for the planner who owns the contract: add the flow — `onepipeline
flow run`, the launch record's optional `flow`, the flow lines of `unwatched`
and `--acknowledge-flow`, `watch --flow` with its `run-joined` (`8`) and
`flow-failed` (`9`) exits, the wake reserve, and the flow's own channel through
`--flow` on `surface`, `next`, `reply` and `channel queue` and through `ask`
under `ONEPIPELINE_FLOW` — exactly as the Flows section of
[`docs/stop-guard.md`](stop-guard.md) states it.** That section is the one
statement of the surface and is not restated here; this entry records why it
exists and where it departs from the task that specified it.

**What was wrong.** Ownership and watch leases existed only per run root (entries
68, 85 and 98). A manager session that started a multi-stage launcher — a planning
flow that launches a draft run, reviews it, then launches a spikes run and a
finalize run — owed nothing whenever no run happened to exist, so the stop guard
let the turn end between two stages, and the runs and blocking questions the
launcher created after that woke nobody. On 2026-10-10 a finalize planner's
question sat unread for 32 minutes and the user had no update for over an hour.
A deploy or CI wait that launches no run was never owed anything at all.

**What this build does.** A flow is registered by `flow run`, owned by its
session, live while its holder process is alive (the watch lease's rule), and
owed a qualifying watch while live and closure once it ends non-zero or dies. A
run launched in a live flow is watched by the flow's qualifying watch while the
flow lives, and judged on its own after. `watch --flow` records a lease and terms
beside the flow exactly as a run watch does beside a run, and wakes on the flow's
own channel, on its member runs' surfaces and settlements, on a run joining, and
on the flow's ending. Its cursor names the flow and one place per member run in
that run's own journal.

**Two departures from the task's wording, ruled by the manager.**

1. *Where flows are kept.* The task asked for flow records under the runs root
   "where run-root discovery as of v0.63.7 does not read them as run roots, so an
   older engine lists exactly the runs it listed before". No such place exists:
   v0.63.7's discovery treats every directory under the runs root as a claim to be
   a run and names one without a launch record as a skipped root, and a flow needs
   directories. The manager ruled for one `.flows/` directory: this engine's
   discovery passes it over, an older engine lists exactly the same runs and names
   `.flows` once as a skipped root with no launch record.
2. *Watch-terms `until`.* A flow watch's terms record its conditions in the words
   `--until` takes, which now include `run-joined`, beside the two every terms
   record carries.

**The wake reserve applies to a run's watch too.** A `watch` given no `--timeout`
under a wake budget now gives up the reserve before the budget rather than at it,
and every watch with a deadline checks it at the interval the Flows section
states. The run-watch qualifying rule of entry 98 is unchanged, so a run watch
armed with the budget as its timeout still qualifies.

**Nothing else moves.** `stop-guard`'s flags, input and verdicts are unchanged;
`watch`'s run endings and their codes are unchanged; a run launched outside any
flow has no `flow` key, and every record written before the key reads unchanged.

**What would close it.** A ruling adding the Flows section's surface to the
contract's views and channel paragraphs, and `EXIT_RUN_JOINED` and
`EXIT_FLOW_FAILED` beside the watch exits.

**How it is held.** `tests/e2e/flow.rs` drives every journey the section states
through the compiled binary — a flow whose program launches real runs with a
non-run step between them, one whose program launches none and asks its manager
on the flow's own channel, a holder killed with SIGKILL, a nested `flow run`, and
the wake reserve measured on the wall clock — and runs launched outside any flow
read through `unwatched`, `stop-guard` and `watch` exactly as before.

## 115. A landing dependent of unlanded work was cut from the root without it — OPEN

**Proposal, for the planner who owns the contract: a landing lifecycle node is
placed on the unlanded work of its own repository it depends on, and its
settlement says where.** The contract's plan-schema paragraph places a lifecycle
node's session on its `base_branch` or the identity's root, and entry 112 stacks
only `publish: preserve` chains. So a `change-open` child of a parent settled
`change-review-draft` opened its session from the root and its draft against the
root, without its parent's work (onepipeline#788): the dependent's change request
showed none of what it was built on, and no draft stack existed for a reviewer to
read. The rule below is the one the approved design of `authoring:pr-feedback-rework`
states and this build implements; the contract's wording is unchanged until it is
ruled on.

**Placement.** For a lifecycle node N on identity I, its **stack parents** are its
direct dependencies on I that settled `done` with landing `unlanded` and a recorded
branch — a parent settled `change-review-draft`, `change-draft` or `change-open`. A
dependency that is an ancestor of another stack parent collapses into that
descendant, whose branch already carries it, and a landed dependency is no stack
parent: its work is on the root. Placement reads the landings the run has recorded
when N starts and asks no host.

- **None** places N as before: the root, or its `base_branch`.
- **One** cuts N's session from that parent's branch, and `onevcs`'s stacked
  publication opens N's change request against it.
- **Several** has the engine call `onevcs::assemble_stack_base` with `branch` the
  host's branch prefix followed by `stack-base/<plan name>/<node id>`, `root` N's
  root, `parents` the stack parents' branches in N's declared dependency order, and
  the session labels `run` and `node`; N's session and change request are based on
  that branch. The prefix is the one `onevcs`'s own `session-opened` record reports
  putting in front of a branch it cut for the run — `onevcs` publishes no resolver
  of it for a branch it does not cut itself — and none where it reported none. On `Conflicted`, N's own worker is dispatched into the returned
  session with the merge-in-progress task, and once it concludes the merge the
  engine assembles again and proceeds. An assembly that fails, or that conflicts
  again after the worker concluded one merge per parent and the root, settles N
  `failed` as `infrastructure-failure` before its session opens.

An explicit `base_branch` stays the **root** of assembly, while stack parents set
the checkout and change-request base. Without one, the root is the base the
lowest stack's root-placed change was drafted against. A stack parent whose
settlement recorded no commit for its branch, or several with no root on the
record, fail N as `infrastructure-failure` before it is dispatched, naming them. `publish: preserve`
stacking and its fan-in refusal (entry 112) are unchanged.

**What the worker and the drafter read.** N's rendered task ends with a `## Stack`
section naming each stack parent's node, branch and change request URL and N's
base. After a publication of N — failed ones included, since the change request
outlives the attempt — the engine writes into N's change request description,
through `onevcs::describe_change`, one block between the lines
`<!-- onepipeline:stack -->` and `<!-- /onepipeline:stack -->`: a `## Stack`
heading and the base N is drafted against, with each parent's change request URL.
It is appended where the description holds no block and replaced between its
markers where it holds one; no other text of the description is touched. The body
drafter's task carries the same block as a section to read, and the drafter writes
none.

**The settlement.** `node-settled` gains three optional keys, each omitted where
absent, so every record written before them reads as it did:

- `base` — the branch N's change request is based on: the root, a parent's branch,
  or the stack base. Written by every lifecycle settlement once N's session opened.
- `head` — the commit N's branch stands at, now written on success settlements too
  and not only on failures, by every lifecycle settlement once its branch exists.
- `stack` — `{parents: [{node, branch, head}], stack_base}`, present exactly when N
  had stack parents; `stack_base` is `null` for one parent.

A lifecycle failure before N's session opened carries neither `base` nor `head`.
The fold keeps them per node, so a later pass reads a node's stack from the journal
alone, and the store write-back projects them verbatim inside
`onepipeline.settlement`. A settlement that did not finish the node — failed or
cancelled — also names the change request a session of the node opened, which a
publication refused by its checks leaves open.

**Views.** `status` and `results` list every lifecycle node holding a change
request nothing has landed, in any state, with that change request and what it is
drafted against: the root, its parent's branch and change request, or the stack
base and the parents merged into it.

**The published bundle.** `schemas/events.json` is regenerated with the three keys
in `agent.pipeline.node-settled@2`, at the bundle version `1.1.0` the contract's
event bundle paragraph names; a reader of the earlier document reads every record
this build writes. **Proposed beside the rule**, as entry 113 proposes for its key:
the bundle rises to `1.2.0` for the additive keys.

**What would close it.** A ruling adding the placement rule and the Stack block to
the plan-schema paragraph, and the three keys to the `node-settled` payload.

```json
{
  "settlement": {
    "status": "done",
    "outcome": "change-review-draft",
    "branch": "me/e",
    "change_url": "https://github.com/owner/service/pull/4",
    "landing": "unlanded",
    "head": "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    "base": "me/stack-base/stack/e",
    "stack": {
      "parents": [
        {"node": "a", "branch": "me/a", "head": "1f2e3d4c5b6a79881726354453627180918a7b6c"},
        {"node": "c", "branch": "me/c", "head": "2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d"}
      ],
      "stack_base": "me/stack-base/stack/e"
    }
  },
  "block_markers": ["<!-- onepipeline:stack -->", "<!-- /onepipeline:stack -->"]
}
```

**What this build does.** `tests/e2e/stacked_drafts.rs` drives each rule through
the compiled binary and the real linked `onevcs` over a real origin, with GitHub at
`onevcs`'s `ONEVCS_GH` seam:
`landing_dependents_of_unlanded_parents_are_drafted_on_them` runs `a → b`,
`a, c → e`, `a, b → g` and `b, c → h` on a team identity, plus `f` stacked on `a`
whose checks fail; it reads each session's base, each change request's base and description,
each branch's diff against its base, the worker's and the drafter's tasks, and
`status` and `results` after the run settled.
`a_conflicting_stack_base_is_concluded_by_the_node_s_own_worker` has `a` and `c`
write one file and `e`'s worker conclude the stack base's merge.
`a_dependent_of_a_landed_parent_is_placed_on_the_root` holds the landed case,
`a_parent_spelled_by_another_name_for_the_repository_is_stacked_on` a parent named
by its checkout's path,
`an_explicit_base_branch_is_the_root_of_the_stack_base` the explicit root and an
assembly refused before any session opened,
`a_republished_stack_keeps_one_block_and_the_text_around_it` a second publication
over a description a reviewer edited, its stack base assembled again over a root
that moved,
`a_stack_block_the_host_will_not_take_leaves_the_publication_as_it_settled` a
refused write of the block, `an_unconcluded_stack_base_merge_fails_the_node_naming_it`,
`a_worker_that_fails_the_stack_base_merge_fails_the_node` and
`a_node_cancelled_while_concluding_its_stack_base_settles_cancelled` the three ways a
conflicted stack base ends without one, and
`a_stacked_settlement_is_projected_onto_the_store` the store write-back.
`tests/contract.rs`'s `the_stacked_settlement_is_what_the_divergence_record_names`
checks the block above against the registered `node-settled` document, and
`tests/e2e/publish_preserve.rs` keeps every preserve-stacking journey.

## 116. What the repository publication boundary decides beyond its approved interface — RESOLVED

**Ruling: the manager accepted 1, 2, 4, 5, 6 and 7 as built, and 3 as opt-in only;
`docs/contract.md`'s *Repository publication boundary* paragraph stands as the
amendment of record.** On 3, the user agreed the boundary is inactive for a store
whose configuration has not opted in, so the linked `WritePolicy` is never supplied to
every store write. On 5, `validate-envelope` passes a prospective plan that is not
mixed without resolving the nodes a command names, and returns unavailable (exit `2`)
for a command naming a node a mixed plan does not hold. On 7, a dispatch accepts a
consumer's pinned branch only where a recorded export of that consumer's own edge — its
producer, the consumer and both repositories — made that branch, so each record in
`exports.json` also names its consumer, by the id the plan launched it under, which a
retry's replacement keeps.

**Proposal, for the planner who owns the contract.** The design the user approved
for the repository publication boundary fixes the shared interfaces: the
`onepipeline.export_edges` shape, the mixed-only `boundary` template context, the
public and producer branch shapes, `onepipeline boundary validate-envelope --run`,
and the run term scope. `docs/contract.md`'s *Repository publication boundary*
paragraph states them. Building them took seven decisions that text does not make,
and this build makes each as follows until it is ruled on.

1. **A node naming no repository takes its dependencies' clearance**, the stricter of
   theirs, and is public with none; a plan is *mixed* only when it holds a private node
   and a public node naming a repository. Read literally, *the stricter of task
   classification and repository visibility* makes every repository-less node public,
   which makes every all-private plan holding a human or direct node mixed — paying the
   prompt cost the user ruled single-visibility plans never pay — and refuses its
   ordinary dependencies. Inheriting closes the other door too: a public node cannot
   reach private work through a repository-less one in between.
2. **The template context reaches a dispatch in its task**, as a `## Repository
   boundary` section carrying the `{"boundary": …}` object and its side's guidance,
   rather than as a field of `DispatchRequest`, a contract type a field would amend for
   every executor. The task is the one thing the worker and its judge both read.
3. **The engine supplies a store's `WritePolicy` only where the store's configuration
   opts into the boundary** — a `write_policy`, or a source declaring a `visibility`.
   `onetaskgraph` makes a linked policy activate the boundary whatever the
   configuration says, and an active store reads each destination's visibility before
   every narrow write; supplying one to every store would add those reads to every
   write-back the host makes today, against every existing request budget.
4. **An export is recorded in a private run file, `<run>/exports.json`**, with the
   producer, its kept branch and head, both directories and both repositories, and the
   public branch and commit it made — the evidence the design keeps in the private
   journal — rather than under a new pipeline kind, which would amend the closed
   `PipelineKind` set and every reader of it for a record no view renders.
5. **`validate-envelope` judges only a mixed plan, and exits `2` where it cannot
   decide.** A plan that is not mixed has nothing private that could reach anything
   public — an all-public one derives no term and an all-private one has no public node
   — so judging it could only refuse, on a scope naming a repository the host has not
   registered, what reaches nowhere public. The bus protocol reads `0`
   as a pass, `1` as a refusal and anything else as unjudged, which it never sends; `2`
   is this binary's existing refusal code, so no new code is minted. Its
   `--fingerprint` flag is what a bus pass cache's `bar_fingerprint` runs, so a cached
   pass is keyed by the scope, the clearances and the scoped terms as well as the bytes.
6. **Clearance is read by refreshing each repository's visibility through
   `onevcs::inspect_repository`** at load, at every live edit, and for every envelope
   judged — one host read per distinct repository — because a recorded visibility is
   never refreshed except at a write, and a stale `unknown` would make a public
   repository private and hide a mixed plan's dependency from the rule. A dispatch and
   a write-back read the resolution the run's plan last took, made again whenever an
   accepted edit changes what a node names, is classified as, or depends on — which is
   when the design recomputes the scope — so a visibility that changes under an
   unchanged plan reaches them at the next such edit, and reaches every load, live edit
   and envelope at once.
7. **A consumer's `branch` and `resume` are refused in a document, and checked at
   dispatch otherwise.** The engine itself pins both on a consumer it cancelled and
   requeued, to the export's own branch, so a live edit's check cannot tell that pin
   from an alternate context; a dispatch refuses any pinned branch that is not one of
   the run's recorded exports, before its session opens. A consumer's `base_branch` is
   refused at load and every live edit.

`tests/e2e/publication_boundary.rs` drives each against the real engine and the linked
`onevcs`: the load and live-edit refusals and the guidance they carry; the export base
through supersession, retry and requeue; an export changing a path outside its
directory; a producer named with a private term; the run term scope across
publication, export, store writes and the validator; the store's own command policy
beside the engine's linked one; the validator over the bus, directly, queued and
replayed; and every public surface of a mixed run.

## 117. A timed-out check wait whose merge `onevcs` left armed sent the worker back — RESOLVED

**Ruling: the plan node `engine-links-onevcs`, linking `onevcs` 0.48.0, has the
engine re-read an armed `checks-unsettled` rather than re-dispatch it, and
`docs/contract.md`'s publication-retry paragraph states it.** From 0.48.0 a
`change-auto` or `change-direct` publication whose check wait elapses with no
required check red lifts the draft, arms the host's own merge, and ends
`PublishOutcome::Failed { kind: ChecksUnsettled, armed: Some(ArmedMerge { change,
head }), .. }`. Before this, the engine routed every `checks-unsettled` alike: the
worker was sent back onto a branch whose change request was green or still
running, spent a dispatch, and the node settled `failed` while its work went on to
merge — holding every dependent and every release waiting on it.

**What the engine does.** `publish_rereading_the_merge_path` in `src/lifecycle.rs`
re-reads an armed `checks-unsettled` exactly as it re-reads `pushed-unverified`:
the same session published again, bounded by `ONEPIPELINE_MERGE_PATH_READS` with
its backoff. `merged` settles the node `done` with its landing; `checks-failed`
is re-dispatched onto the same branch; an armed `checks-unsettled` left when the
reads are spent takes today's `checks-unsettled` route. The settlement detail and
any re-dispatch's reason name the armed change and how many reads it took, and a
settlement written on a later attempt that armed nothing still carries the earlier
attempt's. An
unarmed `checks-unsettled` is unchanged. The engine passes `onevcs` nothing new for
it: both rules keys resolve inside `onevcs` from the identity.

**What else the link carried.** 0.46.0 and 0.47.0's `PublishRequest.defer_checks`
and `adopt` are left unset, so `PublishOutcome::ChangeReviewDraftUnchecked` — a
push into a review draft with its checks unread — answers no publication this
engine makes. Receiving it would mean `onevcs` and the engine disagree about the
request, so it settles the node `failed` as the residual `publication-failed`,
naming the outcome and its change request, and never `done`: nobody read its
checks. Adopting `defer_checks`, and any outcome word for it, is left to a later
change.

**Where it is held.** `tests/e2e/lifecycle.rs` drives the compiled binary over a
real origin with GitHub at `onevcs`'s `ONEVCS_GH` seam:
`an_armed_change_is_read_again_rather_than_redispatched_and_settles_on_its_landing`,
`a_direct_change_left_armed_takes_the_same_reading_and_settles_on_its_landing`,
`a_check_that_goes_red_after_the_arm_sends_the_worker_back_onto_the_same_branch`,
`an_armed_change_republished_unchanged_still_says_it_was_armed`,
`an_armed_change_the_host_never_lands_spends_its_reads_and_is_redispatched` and
`an_unarmed_unsettled_change_is_redispatched_as_before`. The residual for an
unchecked review draft is held by `vcs::tests` and `lifecycle::tests`, since no
publication this engine makes can produce it.

## 118. `onepipeline host` cost every run a root had ever kept, and printed nothing a script reads — OPEN

**Proposal, for the planner who owns the contract, approved by the plan
`host-view-speed` (node `op-host-view`), whose task states the reading below and
the manager's rulings on it: `host` gains `--json`, a version-1 reading, and `Host`
gains the field that reading is.** The sentences this would amend are the Views
(CLI) line, which names `host` with no flag, and the post-launch verbs paragraph's
"`host(root) -> Host` and `render_host`". Proposed, for the first: "`host
[--json]`"; for the second: "`host(root) -> Host` and `render_host` — `Host {
survey, reading: HostReading }`, where `reading` is what `host --json` prints as one
JSON line, at the version `schemas/host-reading.schema.json` states, and what
`render_host` renders, and `survey.views` is empty from this verb while
`survey.skipped` names every run root it refused". The contract's wording is
unchanged until it is ruled on.

**What was wrong.** The view opened every run a root held — its whole journal,
merge-sorted, the checkpoint's seal over the covered bytes, and the fold — before
it asked which nodes were running, so its cost grew with ended history rather than
with live work: minutes on a host keeping about 800 runs, for an answer of five live
dispatches. And a script could read the answer only by parsing text.

**What this build does.**

- `onepipeline host --json` prints one JSON object on one line and exits as the text
  form does. Its keys, every one always present: `schema_version`, always 1;
  `host`; `root`; `root_error`; `free_space`, each with `roots` (each `role` — the
  runs root or the workspaces — `path` and `measured_at`), `free_bytes`,
  `total_bytes` and `error`; `dispatches`, in the text form's order, each with
  `run`, `node`, `launcher`, `age_ms`, `proof` — `held` or `unproven` — and
  `unproven`; `gone`, each with `run`, `node` and `reason`, for stale registry
  entries and the dispatches of runs proven ended; and `skipped`, each with `path`
  and `reason` — the runs root itself is `root_error`, never here.
  `tests/contract.rs` holds this list to the schema.
- One type is the reading: `views::HostReading`, with `DispatchRow`, `ProofWord`,
  `Gone`, `SkippedRoot`, `FreeSpace`, `FreeSpaceRoot`, `FreeSpaceRole` and
  `HOST_READING_SCHEMA_VERSION` published beside it. The text form renders it, so
  the two forms cannot disagree; `schemas/host-reading.schema.json` is generated
  from it, and `tests/contract.rs`'s
  `the_host_reading_is_the_committed_schema_with_the_version_1_keys` holds the two
  equal and the keys to the list above.
- Two public source changes, the plan's ruling and no others: `cli::Command::Host`
  is `Host(HostArgs)`, carrying `--json`, and `verbs::Host` gains the public
  `reading` field. `verbs::host(root) -> Host`, `verbs::render_host(&Host) ->
  String` and `Host.survey.skipped` keep their signatures and meaning;
  `survey.views` is now empty, as its field documents.
- The view decides each run from the cheapest record that decides it: a current
  `summary.json` counting nothing running; the registry entries and the launch
  record's driver proof; a `checkpoint.json` covering the whole journal for a run
  proved ended. A cold run is folded once; no journal over 1 GiB is opened in any
  state, and a run that bound leaves undecided is refused into `skipped`, with its
  reason. A registry-less run whose last `run-stopped` records `teardown:
  signalled` (or none), with no `driver-adopted` after it, has its recorded-running
  dispatches counted in `gone` — "its run was stopped … ago and its workers
  signalled", never that their teardown was watched.
- One change to what is written: for a run the reader proved ended, `checkpoint.json`
  — same schema version 11, same seal, no new key and no new file — covers the
  records sharing the journal's last timestamp, which every writer otherwise holds
  back, written by atomic rename and only when its marker moves.
  At schema 11, `tests/release_channel/extended_checkpoint.rs` drove 0.65.0's
  `status`, `host` and `results` over such a document: each exited 0 and left it
  byte for byte. Entry 122 advances the fold schema; that journey now proves
  the preceding release refolds the journal at its own version.

`tests/e2e/host_view.rs` drives the compiled binary over generated runs roots for
every claim above. The `host-view-time` budget in `budgets.yaml` times the release
binary CI's `install` job builds, over the same generated root
(`scripts/host-view-measure.mjs`).

## 119. A project could be carried on only by the host that ran it, and nothing kept two hosts from driving it at once — OPEN

**Proposal, for the planner who owns the contract: a launch continues its project
from the store, and a best-effort claim on the project says which run drives it.**
The contract's plan-store paragraph has a launch read a project's plan and nothing
else: the `onepipeline.settlement` the write-back projects was skipped as
projection-only, `start` journalled no settlement before its loop, and so a relaunch
dispatched every node again on fresh branches — a second set of drafts beside the
ones reviewers were reading. The store recorded no run, host or base, and nothing
told a new host that another host's run was live. The rules below are the ones the
approved design of `authoring:pr-feedback-rework` states (node `op-continue`), with
the two readings its manager ruled on; the contract's wording is unchanged until it
is ruled on.

### The settlement, read

A task's `onepipeline.settlement` is now **read** on load into continuation state,
and still never into a plan field. It is the head's last `node-settled` payload,
verbatim — `status`, `outcome`, `detail`, `branch`, `change_url`, `landing`, and
entry 115's `base`, `head` and `stack` — and it is read through the registered
`node-settled` document, so a settlement that is not one refuses the launch naming
the node. The keys the write-back projects beside it —
`onepipeline.landing`, `onepipeline.landing_commit`, `onepipeline.change_url` and
`onepipeline.landing_evidence`, with entry 80's `onepipeline.node` and
`onepipeline.supersedes` and the two keys below — are read past as no node field.
Before this, a project whose published node had closed on them was refused at
relaunch, naming `change_url` as a field nobody authored.

**By the manager's ruling**, a retried lineage's settlement is the **head's** and is
journalled under the **plan node's** id — the lineage root's, which carries the
head's definition, since that is the node a relaunch launches (entry 80): a record
labelled with the head's own id would name a node the launched plan does not hold.

### `onepipeline.dispatch`

A task key, `{"branch": string, "base": string, "opened_at": RFC 3339}`, written by
the projection that follows a node's session opening and removed by the one that
follows its settlement. `branch` is the session's, `base` the one `onevcs`'s
`session-opened` names, and `opened_at` the time of the first record of that session the
journal holds — an open is journalled twice, as the dispatch relays it and as `onevcs`
streams it, and the second never moves the key. A cold host reads it
to pin an in-flight node to the branch it was working on.

### `onepipeline.driver`

A project key, `{"run": string, "host": string, "session": string | null, "pid":
integer, "claimed_at": RFC 3339}`, written with a driver's first projection — a
launch's and an adoption's — wherever what last landed is not that claim. It is
released at closeout and at `stop` only where the stored claim still names this run
(its `run` and `host`): the releasing projection reads the project first and writes
the claim `null` at once where it does, before any task it carries — so a status the
store refuses cannot leave it standing — and where it names another run writes
**nothing at all** to the project, neither the claim nor the closeout's release of
unstarted nodes, because that run drives it now. A closeout's projection is bounded
by its window; where the window ends with that projection still in flight against a
slow store, the driver releases the claim itself — the same read, then the same
write, each bounded — unless the store has asked to be left alone. `shutdown` keeps
it, so the run stays adoptable.

**By the manager's ruling**, a release writes `null` rather than removing the key:
`onetaskgraph` 0.4.0's narrow project write only adds or replaces a key — tasks have
`metadata_remove`, projects nothing — and every reader in this build reads `null`
exactly as it reads the key absent. A removal verb is proposed to `onetaskgraph` as a
follow-up.

### The launch

`onepipeline start <source:project>`, before its first dispatch:

- **continues** each lineage whose head settlement is `done`: it journals that
  `node-settled` with every stored field plus `continued: {"source": "store", "run":
  <the claim's run, or null where the project carried none>}`, so the fold restores
  the node's branch, change request, base, head, landing and stack, which entry
  115's placement reads; nothing is dispatched for it and no branch or change request
  is opened;
- **pins** a lifecycle node whose head settlement is `failed`, `cancelled` or
  `parked` with a branch, or which carries `onepipeline.dispatch` — the dispatch's
  branch first — to that branch, by the plan node's own `branch`, as `adopt` pins an
  abandoned dispatch: its next dispatch continues the branch, and its publication
  adopts the change request open from it (`onevcs`'s `find_changes`). A node the plan
  already pins keeps the plan's branch;
- restores only what it reads. A draft merged on the host since the store was
  written is the readjustment's to act on (node `op-readjust`), after this fold and
  before the first dispatch.

`status` and `results` read a continued node as `continued from the store on <branch>`
with its change request, and the run as `launched on this host from the store: <n>
nodes continued[ from run '<run>'], <m> nodes dispatched`, read off the run's own
records.

### `--fresh`

`start --fresh` ignores every settlement and dispatch key, which is the previous
behaviour, and is refused (`refused: --fresh refused: …`, exit 2) while any lifecycle
node's settlement holds a change request whose landing is not `landed`, naming each
node and its change request, because running it again would open a second one.

### `--take-over` and `ProjectDriven`

A launch reads `onepipeline.driver` off the same read as its plan, so a store read
that fails refuses the launch rather than defaulting to no claim. Any claim refuses
the launch with a new `Error` variant, `ProjectDriven { run, host, claimed_at }`, exit
2, its message starting `project driven elsewhere refused:` and naming `--take-over`
— and, where the claim's host is this one, `onepipeline adopt <run>`: a run of this
host is the one to carry on, whether its driver is live or gone. `--take-over` passes
any claim, journals `driver-taken-over {previous: <claim>}` beside `run-started`, and
the run's first projection writes its own claim.

What a store holds is external input, so each of the three documents is read through
its own shape and refuses the launch, naming the node or the key and what is wrong,
where it is not one: a settlement carrying a key no settlement carries — at its top, in
its `stack` or in a stack parent — a stack with no usable parent, or a `remote` no
preservation answers with; a dispatch missing a field, carrying one it does not have,
naming a branch or base no session can, or an `opened_at` that is not an RFC 3339
instant; and a claim of the wrong shape, with a `run`, `host` or `session` a line
cannot carry or a `claimed_at` that is not an instant. `--take-over` passes even a
claim that is not one, and says so, so a mangled claim never leaves a project that
cannot be launched.

### The supersession check

*Entry 128 replaces when this check reads the claim, and adds the takeover's wait and the
acknowledgement; what follows is what this entry proposed.*

A live driver reads the claim at launch — the launch's own read, which refused or
admitted it, covers its driver's first pass — and at adoption, before its first
projection; once at the start of each pass that would dispatch or publish — at the first dispatch
the pass is about to make, or for the publications waiting on it, one read covering
every dispatch and publication that pass makes — and on its idle loop every 600
seconds, and never before an individual dispatch or publication. Each read is bounded
at 20 seconds and skipped while the store has asked to be left alone; a read that
fails or is skipped answers nothing, and the driver goes on. A claim naming a run
other than this one (its `run` and `host`) and other than the one this launch took
over **supersedes** it: it dispatches and publishes nothing more, journals
`driver-superseded {by: <claim>}`, raises a non-blocking `driver-superseded` surface,
projects nothing more to the store, and ends once its dispatches in flight have
settled. A dispatch whose publication was withheld closes its session, puts its branch
on the origin (`onevcs::preserve`) and settles `cancelled` naming where its work is,
which a later launch pins. A publication cleared by a pass that read the claim before
a takeover still runs; that is the bound's cost, by the manager's ruling, which holds
the plan store's share of a review round's GitHub quota down.

### What the claim does not prevent

The store offers no compare-and-set on any write — `onetaskgraph`'s plugin protocol
says so, and neither GitHub Projects nor Linear has a conditional update — so the
claim is a non-atomic record. **A race between two launches on different hosts at the
same moment is not prevented**: both can read no claim and both launch; the later
claim wins on the store, and the other driver stops at its next check. The window
runs from a takeover to the previous driver's next check; it is narrowed, not closed.
The duplicate guards on remote writes are the ones already in force: a publication
adopts the change request open from its branch and never opens a second, and replies
carry idempotency keys (node `onevcs-review`). A branch's **first** change request has
no such guard — each host cuts its branch under its own prefix — so two hosts
first-publishing one node at the same instant can each open one; that is an accepted
limit, by the manager's ruling.

**A test seam.** *Retired by entry 128, whose setting replaces it.*
`ONEPIPELINE_IDLE_CLAIM_CHECK_SECONDS` shortened the 600-second idle check, in whole seconds. It exists so a journey can show an idle driver noticing a
takeover without waiting ten minutes; nothing an operator configures sets it.

**What would close it.** A ruling adding the read settlement, the two keys, the
launch semantics, both flags, the variant and the two kinds to the plan-store,
CLI and event paragraphs.

```json
{
  "event_kinds": ["driver-taken-over", "driver-superseded"],
  "store_keys": {
    "task": ["onepipeline.settlement", "onepipeline.dispatch"],
    "project": ["onepipeline.driver"]
  },
  "dispatch": {"branch": "me/c", "base": "me/b", "opened_at": "2026-10-11T17:40:58.551Z"},
  "driver": {
    "run": "drafts",
    "host": "builder",
    "session": "claude-code:3f9a1c2e",
    "pid": 41790,
    "claimed_at": "2026-10-11T17:40:58.551Z"
  },
  "settlement": {
    "status": "done",
    "outcome": "change-review-draft",
    "branch": "me/c",
    "change_url": "https://github.com/owner/service/pull/3",
    "landing": "unlanded",
    "head": "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    "base": "me/b",
    "stack": {
      "parents": [{"node": "b", "branch": "me/b", "head": "1f2e3d4c5b6a79881726354453627180918a7b6c"}],
      "stack_base": null
    },
    "continued": {"source": "store", "run": "drafts"}
  },
  "start_flags": ["--fresh", "--take-over"],
  "refusal_prefix": "project driven elsewhere refused:",
  "surface_kind": "driver-superseded",
  "idle_claim_check_seconds": 600,
  "test_seam": "ONEPIPELINE_IDLE_CLAIM_CHECK_SECONDS"
}
```

**What this build does.** `tests/e2e/continuation.rs` drives each rule through the
compiled binary over a real `local-md` store and the real linked `onevcs` over a real
origin, with GitHub at `onevcs`'s `ONEVCS_GH` seam shared by every host — a second
host being `World::on_host`, the same store, origin and GitHub with an empty runs root,
a fresh `ONEVCS_HOME` and a `HOSTNAME` of its own:

- the launch: `a_cold_host_continues_a_drafted_stack_from_the_store_and_dispatches_none_of_it`
  (three drafts continued, every stored field, `status` and `results`),
  `a_node_added_on_a_continued_node_is_drafted_on_its_recorded_branch`, and one pin per
  source — `a_failed_node_…`, `a_cancelled_node_…` and
  `a_parked_node_is_continued_pinned_to_its_branch_and_adopts_its_draft`, and
  `an_in_flight_dispatch_left_on_the_store_is_continued_by_a_host_that_takes_the_project_over`,
  which also reads `onepipeline.dispatch` and the claim off the board while a run
  works, and keeps both through a `shutdown`;
- `--fresh` and the landing keys: `a_landed_project_relaunches_continuing_it_and_runs_afresh_with_fresh`
  and `fresh_is_refused_while_a_node_holds_a_change_request_nothing_has_landed`;
- the claim: `the_claim_is_held_while_a_run_drives_and_released_at_closeout_and_at_stop`,
  `a_claim_of_this_hosts_own_run_refuses_a_launch_naming_adopt_live_or_gone`,
  `a_launch_whose_store_cannot_be_read_is_refused_rather_than_read_as_unclaimed`,
  `a_successors_claim_survives_the_closeout_and_the_stop_of_the_run_it_took_over` and
  `an_adoption_after_a_takeover_supersedes_before_it_projects_or_dispatches`;
- supersession, as entry 128 now has it: `a_driver_taken_over_mid_dispatch_withholds_its_publication_and_hands_over`,
  `a_pass_that_dispatches_three_nodes_reads_the_store_for_none_of_them` (the store's own
  count of project reads), and
  `two_cold_hosts_launching_one_project_at_once_leave_every_draft_alone`.

`tests/e2e/store.rs`'s two relaunch journeys now continue what they relaunch, the
retried one under the root's id. `tests/smoke/continuation.rs` is the live tier's:
`a_stored_project_is_carried_on_by_a_cold_host_that_takes_it_over` drives a project on
one local Markdown plan store every host shares, publishing to
`nickderobertis/onepipeline-smoke`, through a refusal, a takeover of a live driver, a
continuation and two racing launches, closing every pull request it opened. Which
plan-store backend a project lives on is onetaskgraph's to test, so the live tier needs no
store credential: no job passes one and `gh-secrets.json` declares none. `src/taskgraph.rs`'s
`what_a_run_projected_is_read_past_as_no_plan_field` reads every projected key past,
`src/writeback.rs`'s `the_driver_claim_differs_only_where_it_would_be_written` holds
when a projection writes or releases the claim, `src/continuation.rs`'s unit tests hold
the claim's shape, the refusal and the 600-second interval, and `tests/contract.rs`'s
`the_continuation_is_what_the_divergence_record_names` holds the block above to the
registered documents and the parser.

## 120. Whether a manager session owes a preserved branch was decided by a consumer's Python over a spawned `onevcs` — OPEN

**Proposal (for the planner who owns the contract): add `onepipeline unpublished
[--session <ID> | --host | --token <S-TOKEN>...] [--format text|json] [--disk]
[--acknowledgements <DIR>] [--pr-author-graph <PATH>]` and `onepipeline unpublished
--acknowledge <BRANCH> --reason <TEXT> [--repo <IDENTITY>] [--session <ID>]
[--acknowledgements <DIR>]` to the Views line beside `unwatched`, with
`verbs::unpublished`, `verbs::render_unpublished`,
`verbs::acknowledge_unpublished` and `verbs::render_unpublished_acknowledged` as its
SDK calls; and amend entry 85's
`stop-guard` with `--unpublished [--unpublished-acknowledgements <DIR>]
[--unpublished-pr-author-graph <PATH>]`.**

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] a register entry states
the surface it proposes so the planner who owns `docs/contract.md` can rule on it, and it is
not a second source of the build. The JSON block below is held field by field, in order, to
the types `src/unpublished.rs` serializes by that module's
`the_documented_shapes_are_the_ones_this_build_writes`; the synopsis is held to `--help` by
`tests/e2e/unpublished.rs`; and the same row is held to `docs/stop-guard.md`'s statement of it
by the same unit test. -->
A harness's Stop hook asks whether the manager session still owes a preserved
branch — one its runs left on a branch that never reached its base. That question
lived in ai-orchestrator's `orchestrator/unpublished.py`, run as a `stop-guard
--source`: Python start-up, then `onevcs recoverable --json --label launcher=<id>`
as a process. On a busy host that cost 2–50 s against a hook given 20, so stops were
refused with nothing owed and a manager was interrupted mid-closeout to run it by
hand. The engine stamps the `launcher` label on every session it opens and already
answers the hook, so it owns the decision. This build ports that module's **rules**
— not its code — and reads the rows in process through the linked `onevcs`
(`recoverable_matching(Scope::All, …)` at `Detail::Decision`), so the only process a
decision starts is the `git` that library runs.

**The decision.** For the session target the selection is the `launcher=<session>`
label; a returned row whose `labels["launcher"]` is not that session makes the
whole read **unanswered** (a filter that did not filter). A row is **counted** when
all three hold: `held_by` is absent (a held row is *in flight*: shown, never
counted, whatever its `holding`); `landed.state` is `no`, `unknown` or `in-part`;
and no acknowledgement stands for it. An acknowledgement **stands** only when its
`identity` and `branch` match the row and its `tip` equals the row's `tip`; a row
whose `tip` is `null` has none standing and counts, said on an unresolved line. The
verdict is `none` (nothing counted), `owed` (at least one counted) or `unanswered`
(the read failed, a row could not be read whole, or the filter did not filter).
**`unanswered` is never `none`.**

**Targets.** `--session` defaults to `ONEPIPELINE_LAUNCHER_SESSION`, as
`unwatched`'s does, and blank is refused. `--host` is an empty selection: every
registered identity. `--token` is `Selection.sessions`; a token no record names is
refused as onevcs refuses it. The session target applies that session's
acknowledgements; the other two apply `ONEPIPELINE_LAUNCHER_SESSION`'s where one is
set.

**Exit statuses:** `0` nothing counted, `7` at least one counted, `1` unanswered,
`2` refused. `7` is `watch`'s run-changed return too; a code above `3` belongs to
one verb's protocol by the reading entries 58 and 68 rule on, so no caller meets
both, and `7` is what ai-orchestrator's `scripts/plan.sh` already branches on. The
manager confirmed `0`/`7`/`1`/`2` on that reading (planner reply
`c-b79809b04658ae71057f6eddbf84b100`).

**The JSON document** (`--format json`, one object on standard output) is
`{"target", "verdict", "rows", "unresolved"}`: `target` is `{"kind": "session",
"session"}`, `{"kind": "host"}` or `{"kind": "tokens", "tokens"}`. A row's fields
are those listed below, in order: `landed`, `retirement` and `recover_command` are
onevcs's own values whole; `land_command` is the argv the listing prints (`[]` where
`recover_command` is); `run`, `node` and `manager_session` are the session labels
`run`, `node` and `launcher`, or `null`; `acknowledgement` is the standing entry or
`null`; `disk` is `null` without `--disk`. `--format text` lists every row, then
each counted row with its `land_command` and the `--acknowledge` line that
acknowledges it — a `superseded-with-changes` row with its evidence and the `onevcs
reclaim` line first — and a summary line; unresolved lines go to standard error.

**Landing commands run this host's drafter.** A raw `onevcs publish-branch` reaches
below the drafter and opens a change request with an empty description. With
`--pr-author-graph <PATH>` (on `stop-guard`, `--unpublished-pr-author-graph`), a
row whose verb is onevcs's `publish-branch` prints `onepipeline publish-branch
<the same arguments> --pr-author-graph <PATH made absolute>` and one whose verb is
`recover` prints `onepipeline repo-recover … --pr-author-graph <PATH>`;
`integrate` and `reclaim` stay onevcs's verbs, since neither opens a change request.
Without a graph those two print `--no-draft` and the listing says no drafter is
configured. A graph that is not a readable file is refused (exit `2`) before
anything is read.

**`--disk`** reads the run root — the parent of a worktree at
`<…>/<s-token>/worktree` — in allocated bytes, never following a symbolic link,
and each of the build-output directories below under the worktree by name. It is
off by default and `stop-guard` never runs it.

**The acknowledgement** is ai-orchestrator's version-1 format, adopted verbatim so
files already written keep working: `<DIR>/<sha256 hex of the session id's UTF-8
bytes>.json`, `<DIR>` defaulting to `$XDG_STATE_HOME` (absolute only, else
`~/.local/state`) joined with the directory below. `tip` is 40–64 lowercase hex,
`at` is UTC `%Y-%m-%dT%H:%M:%SZ`, and `reason` is one line with something visible in
it. A write replaces the file whole through a temporary file and a rename, keeping
the session's other entries and replacing any for the same identity and branch.
On read, an entry failing any rule is left out with an unresolved line; a duplicate
identity-and-branch pair applies neither entry; and a file that is not version 1,
or cannot be read, applies none, so every row counts, with an unresolved line.
`--acknowledge` refuses — before writing, the file left byte-for-byte as it was — a
blank or multi-line reason, a session nothing identifies, a branch no `--host` row
names, one several identities name without `--repo`, and an existing file it
cannot read whole. After recording it answers as the session listing does: `0`
when nothing else counts, `7` when another branch still does.

**The stop guard.** `stop-guard … --unpublished` runs the session target's decision
in its own process, concurrently with its own `unwatched` check, and combines it
strongest-wins: `owed` blocks, its reason the text listing; `none` adds nothing;
`unanswered` **blocks** naming why — never a warning and never silence, the turn
declared sources take. Its continuation memory is its own file beside the guard's,
`<sha256(session)>.unpublished`, under the guard's rule: a continuation over an
unchanged reason answers `none`. A memory that cannot be read or written never
turns an unanswered decision — a missing state root included — into anything but a
block; an `owed` listing over a failed memory warns, as the guard's own memory does. Without `--unpublished` the guard is exactly what
entry 85 states.

**The SDK calls are already named** in `docs/contract.md`'s verbs paragraph, by the
planner's ruling of 2026-10-09 (c-3c26234902e71ed808cd4ae732f261f4): that paragraph
must name every function `src/verbs.rs` publishes, and `tests/contract.rs` holds the
four signatures to it. The CLI and the `stop-guard` flags remain this proposal.

**Its latency is budgeted** in `budgets.yaml` — 0.2 s warm, 0.5 s cold and 1.0 s
warm at ten times the host-shaped workload, plus a 180 s journey time — read from
the telemetry `tests/stop_verdict/` writes and judged on the merge-path CI runner.
Warm and cold are the design targets; the 10x bound is a temporary relaxation from
its 0.5 s design target, by the user's ruling of 2026-10-11 to land now, and a
later gap-closing run owns the remaining 10x warm cost. Each was last measured on
onevcs 0.48.0, whose decision read reads only the sessions the launcher label
selects (onevcs #356, first released in 0.45.0); this build links 0.52.0, on which
none was re-measured.

```json
{
  "document_fields": ["target", "verdict", "rows", "unresolved"],
  "row_fields": ["identity", "branch", "base", "provenance", "tip", "landed", "change_url", "stopped_because", "session", "run", "node", "manager_session", "recover_command", "land_command", "retirement", "in_flight", "counted", "acknowledgement", "disk"],
  "disk_fields": ["run_root", "run_root_bytes", "build_output"],
  "build_output": ["target", "node_modules", ".venv", ".nx", "dist"],
  "acknowledgement_file_fields": ["version", "acknowledged"],
  "acknowledgement_fields": ["branch", "identity", "tip", "reason", "at"],
  "acknowledgement_version": 1,
  "acknowledgements_under": "onepipeline/unpublished/acknowledged",
  "exit": {"none": 0, "owed": 7, "unanswered": 1, "refused": 2}
}
```

<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 121. A draft in review could not be reworked in place, and nothing moved the drafts stacked on it — OPEN

**Proposal, for the planner who owns the contract: two planner-channel ops, `rework`
and `retitle`; two compiled operations, `rework-requested` and `retitled`; and four
journal kinds, `change-retitled`, `title-unverified`, `node-restack-started` and
`node-restacked`.** The contract's ops all refuse a node settled `done` — `retry`
takes a running, failed or cancelled node, and `amend` refuses a done one — so review
feedback on a draft of a stack (entry 115) could only be answered by improvising a
new node, which opened a second change request beside the first and left the run's
record wrong; and nothing moved a draft stacked on a parent whose branch moved. The
rule below is the approved design of `authoring:pr-feedback-rework` (node
`op-rework`, which owns it; `op-readjust` and `op-review` restate it), and this build
implements it; the contract's wording is unchanged until it is ruled on.

**`rework`.** `{op: rework, id, reason, instruction, comments?: [{id, url}], title?,
replacement?}` supersedes a lifecycle node settled `done` with a replacement in its
lineage, exactly as a `retry` builds one — the board item is reused and
`onepipeline.supersedes` names the lineage — under `replacement` or, by default,
`<lineage root>-rework-<n>` for the first `n` no node of the run has used. Its
definition is the node's own with `branch` pinned to the branch the node's
settlement recorded, the same `deps`, `consumes`, `delivers` and `task_record`, the
op's `title` or the node's, and its task the node's rendered task followed by a
`## Rework` section stating the reason, the instruction and each comment's URL. Its
direct dependents are rewired onto the replacement and are **not** reset: they stay
`done`. It compiles to `rework-requested` `{node, replacement, reason, instruction,
comments, title}` beside the `node-added`, edges and `node-dropped` a retry records,
journalled in `edit-committed`. A run that had settled comes back to life as any
accepted edit makes it, and the run-end hook's epochs are as before.

Each refusal is an `Error::Refused` naming why: the node is unknown; it is not a
lifecycle node; a dispatch or a restack is in flight for it, for a node of its
lineage, or for a draft stacked above it; it is not `done`; its landing is `landed`
(naming `add` as the way to build on landed work); it has no recorded branch;
`reason` or `instruction` is blank; `title` fails the title rule — a Conventional
Commit subject, `type(scope)!: description`, within `onevcs`'s 120-character limit;
or `replacement` names an id the run has used.

**Republication.** The replacement's worker works on the node's branch, on top of
its commits, based on the stack base `stack::placement` resolves; its publication
adopts the change request already open from that branch — never a second one — and
keeps it a draft (`change-review-draft` again under `change-open` with approvals
required). The replacement's task on the store carries `onepipeline.rework` —
`{replaces, reason, instruction, comments: [{id, url}]}` — written with the
replacement itself, so any host knows which comments a rework answers.

**Title.** The body drafter's structured result gains an optional
`title_check: {verdict: keeps | replaced, title?}`, read beside `body` off the same
result; a result without it is accepted exactly as before outside a rework. On a
rework's publication the drafting task carries the `## Rework` section, a
`## Current title` section and a `## Net diff` section holding the change's actual
patch against its base — committed or not, new files included — capped at 204800
bytes with a line saying where and how much was cut, and asks for `title_check`.
Precedence: the op's `title`; else a valid `replaced` subject; else unchanged. A
changed title is written through `onevcs`'s `describe_change` and journalled
`change-retitled` `{node, from, to, by: op | drafter | retitle}`, and the node's title
in the graph moves with it, so the write-back projects it. Where the drafting was
unavailable — the dispatch failed, or no body drafter is configured — or its result
carried no valid `title_check` — none, an unknown verdict, or `replaced` with a
subject the title rule refuses — and the op stated no title, the title is left as it
is, the node still settles as a review draft, `title-unverified` `{node, title,
reason}` is journalled, `status` and `results` show the title as unverified, and a
non-blocking `title-unverified` surface names the node, its title, its change request
and the remedy: `{op: retitle, id, title, reason}`, which writes the title through
`describe_change` with the body the host holds, journals `change-retitled` with
`by: retitle`, and clears it. `retitle` is refused for an unknown or non-lifecycle
node, one with no open change request on the run's record, an invalid title, or a
blank reason. Its write is made in the envelope's delivery phase, as a note's
conversation is reached there: an envelope refused after it — a later command of the
same envelope refused — leaves the title on the host and nothing of it journalled,
the same residue `deliver_envelope` states for a note.

**Restack.** Once a stack member pushes new commits — a rework's replacement, or a
restacked draft whose merge added commits — every draft stacked on it, directly or
through a stack base, is restacked, and so on up the stack. The run sees the move off
the parent's accepted `push`, folded into the record the moment it is relayed, so a
draft waits for its parents' pushes and never for their checks; restacks of
independent drafts run concurrently within the plan's concurrency, and a restack is
in flight as a dispatch is. For each: a stack base is advanced first with
`assemble_stack_base`, a `Conflicted` outcome handed to the node's worker as entry
115 hands it; then the draft's own branch is opened on its base, `onevcs` merging the
base's new head in at the open. A clean merge is published with **no agent dispatch
and no drafting** — body and title untouched — and settles again as a review draft;
a conflict dispatches the draft's own worker with the merge-in-progress task, and is
then published with drafting. Merge only: never a rebase, a squash or a force-push,
so each draft's diff against its base stays its own. `node-restack-started`
`{node, onto: [{branch, head}], cause: rework | restack}` is journalled when it
starts and `node-restacked` `{node, head, agent_dispatched, outcome}` when it
ends, its `outcome` the node's settlement (`failed`, with the branch unmoved, when the
draft's worker could not conclude the merge), followed by the node's ordinary
`node-settled`; a restack its publication
refused follows the retry-on-the-same-branch rules, and a spent conflict budget
raises the `session-conflict` finding. A driver adopting a run whose restack its
predecessor died in reads that node `done` again and restacks it afresh. A lifecycle
settlement's `head` is now the commit its publication pushed, off the session's own
`push` record, where the worktree's own `HEAD` differs from it.

**Views and retirement.** `status` and `results` read a reworked node as reworked,
with its reason and the comments it answers, a restacked one as restacked onto its
parent at a commit, with or without an agent turn, and a node restacking now as
running and restacking onto its parents. The idle pass's exclusions name the branch
of every `done` lifecycle node whose landing is `unlanded`, so a draft awaiting review
is never retired from under a rework.

**Grants.** The planner is the only author granted either op: the compiled-in
allowlist grants every op to the planner and declares no other author, and a bus
configuration that grants an author its other ops refuses it these two.

**The published documents.** The reply envelope stays at version 3, by entry 57's
ruling that an addition rides it: the profile's version-3 document admits each op's
own fields. By the manager's ruling, `schemas/planner-channel.json` and `schemas/events.json`
both rise from the released `1.1.0` to `1.2.0` and are regenerated from this build:
the planner bundle adds the two ops, and the events bundle adds the four kinds.
Entry 119's approved `1.1.0` is unchanged; its approval covers the continuation,
not these additions.

**What would close it.** A ruling adding the two ops and their refusals to the
channel table, the restack to the stacked-drafts rule entry 115 proposes, and the
four kinds and the drafter's `title_check` to the event and drafting paragraphs.

```json
{
  "ops": [
    {
      "op": "rework",
      "id": "reader",
      "reason": "the reviewer asked for a retry instead of a cache",
      "instruction": "remove the read-through cache and retry a failed read",
      "comments": [{"id": "2001", "url": "https://github.com/owner/service/pull/4#discussion_r2001"}],
      "title": "feat(reader): retry a failed plan read",
      "replacement": "reader-retry"
    },
    {
      "op": "retitle",
      "id": "reader-rework-1",
      "title": "feat(reader): retry a failed plan read",
      "reason": "nothing verified the title the rework kept"
    }
  ],
  "bundle_versions": {"events": "1.2.0", "planner_channel": "1.2.0"},
  "monitor_may_issue": [],
  "default_replacement": "{root}-rework-{n}",
  "operation_kinds": ["rework-requested", "retitled"],
  "event_kinds": ["change-retitled", "title-unverified", "node-restack-started", "node-restacked"],
  "records": {
    "change-retitled": {
      "node": "reader-rework-1",
      "from": "feat(cache): add a read-through cache to the plan reader",
      "to": "feat(reader): retry a failed plan read",
      "by": "drafter"
    },
    "title-unverified": {
      "node": "reader-rework-1",
      "title": "feat(cache): add a read-through cache to the plan reader",
      "reason": "the drafter's answer carried no `title_check`"
    },
    "node-restack-started": {
      "node": "parser",
      "onto": [{"branch": "me/reader", "head": "1f2e3d4c5b6a79881726354453627180918a7b6c"}],
      "cause": "rework"
    },
    "node-restacked": {
      "node": "parser",
      "head": "2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d",
      "agent_dispatched": false,
      "outcome": "change-review-draft"
    }
  },
  "retitled_by": ["op", "drafter", "retitle"],
  "restack_causes": ["rework", "restack"],
  "title_check": {"verdict": "replaced", "title": "feat(reader): retry a failed plan read"},
  "title_check_verdicts": ["keeps", "replaced"],
  "net_diff_cap_bytes": 204800,
  "surface_kind": "title-unverified",
  "rework_metadata_key": "onepipeline.rework",
  "rework_metadata": {
    "replaces": "reader",
    "reason": "the reviewer asked for a retry instead of a cache",
    "instruction": "remove the read-through cache and retry a failed read",
    "comments": [{"id": "2001", "url": "https://github.com/owner/service/pull/4#discussion_r2001"}]
  }
}
```

**What this build does.** `tests/e2e/rework.rs` drives each rule through the
compiled binary and the real linked `onevcs` over a real origin, with GitHub at
`onevcs`'s `ONEVCS_GH` seam:
`a_draft_in_review_is_reworked_on_its_own_branch_and_change_request` reworks a node
settled `change-review-draft` from the planner's channel — one change request across
the journey, still a draft, its dependent `done`, `rework-requested` on the record and
`onepipeline.rework` on the store;
`a_rework_restacks_every_draft_stacked_on_it_by_merges_alone` reworks the bottom of
`a ← b ← c` and `a, d ← e` at a concurrency of 3 under an origin refusing
non-fast-forward pushes, reading the order of the records, each branch's history and
change request, and a review thread's hunk;
`a_rework_conflicting_with_the_draft_above_is_concluded_by_that_draft_s_worker` the
conflicted restack; `a_restack_starts_before_its_reworked_parent_s_checks_have_settled`
a restack started while its parent's checks are held running;
`a_rework_whose_change_outgrew_its_title_is_retitled_by_the_drafter` the net diff and
the drafter's `replaced` verdict, projected onto the store and kept by a later restack;
`the_op_s_title_outranks_the_drafter_s_and_a_keeps_leaves_the_title_alone`;
`a_title_nothing_verified_is_left_unverified_until_a_retitle_sets_one` and
`a_rework_with_no_body_drafter_configured_leaves_its_title_unverified` every
unverified case, the `retitle` that clears one and each `retitle` refusal;
`a_retitle_reaching_a_driven_run_is_applied_by_its_driver` a `retitle` a live
driver stages and applies;
`a_rework_of_a_settled_run_makes_it_live_and_its_hook_fires_again_at_the_new_ending`;
and `only_the_planner_may_rework_or_retitle`. Each `rework` and `retitle` refusal has a
unit test in `src/edits.rs`, and `src/maintenance.rs`'s
`a_done_unlanded_lifecycle_node_names_the_branch_it_settled_on` the retirement
exclusion. `tests/contract.rs`'s `the_rework_surface_is_what_the_divergence_record_names`
holds the block above against the public types, the registered documents and the
compiled-in allowlist; `src/edits.rs` and `src/lifecycle.rs` hold its operation kinds,
default replacement, verdicts and cap against the private ones.

## 122. Draft review feedback never reached its owning node — OPEN

**What the code does.** An explicit `onepipeline review RUN [--json]` discovers
comments only on unlanded lineage heads with a change request. It never schedules
work, starts a driver, or projects review state onto the plan store. Driven runs
request the pass through the durable command queue; undriven runs take the ownership
lock and require the launching session. The receipt is `performed` or `requested`
within `ONEPIPELINE_REPLY_TIMEOUT_SECONDS`. A performed receipt optionally names
its `error`; `ReviewReceipt::exit_code` reports 1 for that host failure. Empty passes exit 0, refusals exit 2,
and host failures exit 1 after recording the successful reads. Human failed
receipts print on stderr; JSON receipts remain one stdout document. The existing
String SDK status/results views retain their diagnostic line on an unreadable
host, by the planner's ruling; results --json instead returns its read error.

**Proposal.** Adopt the dispatch's review discovery contract: marked host replies
answer the current revision's SHA-256 key (`<lineage root>:<comment id>:<updated_at>`),
with `label=declined` recording a decline; the current lineage head's
`onepipeline.rework` provenance names comments being reworked only while no
marked reply to that comment exists
for **any** revision; other comments except `ours` are pending. This is the
planner's ruling over the dispatch's ambiguous prose: an edit after a reply must
be pending even when old rework provenance still names the comment. A new rework
of an edited comment consequently reads pending until its current reply posts;
this keeps new reviewer feedback visible without adding review state. The
planner further ruled that only the current head's provenance derives this state:
a later rework replaces the store record, so an unanswered comment named only by
an older rework becomes pending again on warm and cold hosts alike. A pending
revision is surfaced once as non-blocking `review-comment`, attributed by `workstream`
and correlation `review-comment:<id>:<updated_at>`. The message carries the node,
change URL, author, location, comment URL, body, and the `rework` and `decline` ops.
The pass's `review` queue command has no graph effect. No cadence or quota is added.
`review-comments-read` carries `node`, `change_url`, `marker`, `unchanged`, `cost`
and comment metadata; bodies live in the envelope's `review-comment-bodies` artifact.
The correlation uses `:` rather than the dispatch’s proposed `@`, by the
planner’s ruling: the bus’s validated correlation grammar does not admit `@`.
Markers and surfaced revisions belong to the journal and channel only.
Discovery passes `since: None`, by the planner's ruling: full snapshots derive
state from the current host, including deletion of replies; GraphQL charges the
same with or without a marker. `planner-surface-queued` carries the optional
`correlation` for a surfaced review revision. Continuation's optional
`continued.rework` carries `replacement`, `replaces`, and `comments` from existing
`onepipeline.rework` metadata. The checkpoint advances to version 12 with its
golden so a cached fold cannot drop that provenance.
`tests/release_channel/extended_checkpoint.rs` drives 0.65.0 over an extended
version-12 checkpoint: it recovers a version-11 checkpoint from the journal,
returns the same `status` and `results`, and leaves the journal byte-identical.
A continued rework's
projection preserves the existing `onepipeline.rework` and `onepipeline.node`
from the seeded write-back baseline, byte-for-byte, until a live rework supersedes
it. A missing, malformed or incompatible baseline refuses projection rather than
erasing the store's record. Its rework value passes the same strict provenance
reader as continuation and must agree with the journalled predecessor/comments.
The events and planner-channel bundles advance to 1.3.0 together with their goldens.
The SDK's corresponding surface is `verbs::review(&RunPaths, session, timeout)`
returning `ReviewReceipt`, with `render_review` and its typed `exit_code`. The CLI
parses `ReviewArgs` for this verb and `ResultsArgs` for the new `results --json` option. The latter
renders through `verbs::render_results_json` as schema version 1: `run`, and
`nodes` carrying `id`, `status`, optional `outcome`, and optional `comments`
(omitted when empty). Each comment carries `id`, `author`, `url`, `updated_at`,
and its `state`; `being-reworked` names `rework`, and `answered` / `declined` name
`reply_url`. `tests/golden/review-results-v1.json` pins a live reworked node's view.

**Test seam.** Debug binaries compile `ONEPIPELINE_REVIEW_FAILPOINT`, a directory
containing a stage file (`before-submit`, `after-read` or `after-surface`). A matching stage writes
`<stage>.reached` and waits for `<stage>.release`, permitting a journey to stop the
identified subprocess at an exact write boundary. Release binaries ignore it.
This is a test seam, not a public interface or launch setting.

```json
{
  "verb": "review",
  "surface_kind": "review-comment",
  "record_kind": "review-comments-read",
  "event_kinds": ["review-comments-read"],
  "sdk_verbs": ["review", "render_review", "render_results_json"],
  "correlation": "review-comment:<id>:<updated_at>",
  "states": ["pending", "being-reworked", "answered", "declined"],
  "bundle_versions": {"events": "1.3.0", "planner_channel": "1.3.0"},
  "store_review_keys": [],
  "results_schema_version": 1,
  "results_golden": "tests/golden/review-results-v1.json"
}
```

**What this build does.** `tests/e2e/review.rs` drives the compiled binary over a
local Markdown store, real git and the linked `onevcs`, with review feedback
served by `onevcs-testing` through the `fake-gh` GraphQL adapter:
`discovers_all_comment_kinds_once_per_revision_without_starting_work_or_writing_the_store`
reads two drafts, every kind, same-login marked replies, edits and unchanged
passes; it checks the write-back projection file stays byte-identical and a long
comment stays whole in the surface and artifact while its journal message is
bounded. It also holds a thread without a line and a reply's non-null parent
metadata. `an_ungranted_review_command_is_refused_at_submission_and_by_the_live_reader`
drives both authorization boundaries, including an envelope sent through the
bus's raw durable queue. `state_comes_from_current_host_replies_and_rework_provenance` holds the
five states against the version-1 JSON golden and both terminal views.
`a_mixed_run_reads_only_the_continued_draft_and_the_unlanded_lineage_head` excludes
landed, superseded and URL-less nodes from both the journal and the host's ledger.
`discovery_is_explicit_and_a_live_driver_answers_the_durable_request` and
`a_driver_that_cannot_finish_within_the_reply_window_returns_requested_without_reading_stdin`
hold the live command path, timeout and absence of cadence.
`refuses_unknown_or_foreign_runs_and_journals_successful_reads_before_a_host_failure`
holds refusal and partial-read exits; discovery starts no work, and the existing
`rework::only_the_planner_may_rework_or_retitle` holds the second author's refusal.
`an_undriven_pass_holds_the_lock_without_reopening_the_run_or_firing_its_hook`
interleaves a channel reply with the pass, checks its lock and unchanged launch,
and leaves the success hook at its one original invocation.
`a_crashed_pass_recovers_each_write_boundary_without_losing_or_duplicating_feedback`
stops at both failpoints and holds queue/journal recovery.
`a_cold_host_restores_rework_provenance_from_the_store_without_review_state_keys`
loses the original runs root and `ONEVCS_HOME`, checks both cold views and discovery,
and continues on a third host to hold the two preserved store values byte-for-byte.
It then reworks that continued lineage naming the other comment, checks fresh
provenance replaces the preserved values, and continues on a fourth host: the
first comment is pending on both hosts and is surfaced once on each.
`continuation_refuses_malformed_rework_provenance_at_the_store_boundary` refuses
unknown or blank provenance and a missing replacement;
`an_edit_after_a_rework_reply_is_pending_and_surfaced_again_including_on_a_cold_host`
holds the planner's edit rule on both hosts.
`a_live_driver_records_a_failed_review_outcome` holds the failed durable outcome;
`driver_closeout_hands_review_to_the_owner_and_refuses_a_foreign_session` stops
before submission to prove both closeout branches;
`a_continued_rework_refuses_projection_when_its_seeded_baseline_cannot_preserve_it`
corrupts the saved baseline at each preservation boundary and checks the store
provenance remains unchanged. The state journey also deletes a marked reply and
holds the newly pending state; refusal journeys hold mixed-command refusal,
terminal diagnostics, human receipts and results JSON read failures.
`tests/parity.rs` holds the new verb
and JSON results renderer to their SDK calls. `tests/contract.rs`'s
`review_discovery_is_the_recorded_contract_and_registered_payload` reads the block
above, and the recorded `review-comments-read` in `tests/recorded/pipeline-kinds.jsonl`
comes from the discovery journey.

The planner's dependency ruling retained `onevcs` 0.48.1 and `onevcs-testing` 0.17.0
for this change: those releases already carry this API; testing 0.18.0 requires
onevcs 0.49.0 and would have resolved a second engine under the manifest's pin of the
time. The link has since moved to `onevcs` 0.52.0 and `onevcs-testing` 0.19.4.

## 123. A manager's own landing could die or block with nothing holding its session — OPEN

**Proposal, for the planner who owns the contract: supervise every landing a
manager starts directly — `onepipeline publish-branch`, `repo-recover` and the
new `onepipeline integrate` — as work of that manager's flow, as the *Manager
landings* surface of the Flows section states it.** This entry records why it
exists, what it adds to the contract's declarations, and where it departs from
the task that specified it.

**What was wrong.** A landing a manager ran by hand was one blocking call the
manager's watch and stop hook knew nothing about. A required check failing, a
change opened and held, or the landing process killed mid-push left nothing owed:
`unwatched` reported no line, the stop guard let the turn end, and an
`unwatched --acknowledge` or `unpublished --acknowledge` could close the very run
or branch the live landing was advancing.

**What this build does.** With `ONEPIPELINE_LAUNCHER_SESSION` naming a manager,
each of the three verbs resolves every subject — an integration train's every
member — and registers it, before drafting or forwarding anything, as one
landing of a flow: the live flow of the same session it runs in, or a flow
registered for that landing alone. Registration writes the additive sidecar
`landings/<landing_id>/request.json` under the flow, whole and renamed into
place under the lock a branch acknowledgement takes; one that fails starts no
work, and a flow of another session is refused. The verb then prepares the
linked `onevcs` operation handle, keeps its id in `operation.json`, calls the
matching `*_in_operation` entry point, and relays every event that invocation
records — into the landing's own `events.jsonl` and every associated originating
run's journal — while the call runs, draining before it settles. Its own
transitions are six new pipeline kinds, stamped with the producer's
`significance` word; the forwarded status is recorded in `ending.json`, and a
process proved gone with none is written `landing-died` by the reader that proves
it, never a completion. A flow is live while any of its landings is; `watch
--flow` gains `--until landing-progress` among its defaults, a `--filter`, and a
cursor that places each landing; `next --flow` and `monitor --flow` read the
landings' journals through the same profiles; and the shipped `planner` profile
now leaves out pipeline progress and lets in `vcs` milestones and blockers.

**Shared declarations this adds.** The sidecars, payloads and words below are
declared once — the sidecars and payloads in `src/flow.rs`, the CLI in
`src/cli.rs` — and the block is what `tests/contract.rs` and `src/flow.rs`'s own
tests drive through those types, so this record and the types cannot drift.
`onevcs::Significance` is re-exported at `onepipeline::vocabulary::Significance`,
and `MatchFields` gains the optional `significance` field, first, as `onevcs`'s
does; it travels among the labels' extras as `onevcs` writes it. The
`agent.event-filter@1` document gains that one optional property, which admits
filters the capture refused and refuses none it admitted, so its id stays at `@1`
and the events bundle advances to `1.4.0`. A matcher naming `significance` is
refused by `oneagentgraph`, which declares no such field, if it is ever handed
one at its JSON form; no shipped filter is.

**Breaking for an exhaustive Rust caller, and nothing else.**
`cli::WatchUntil::LandingProgress`, `cli::Command::Integrate` with its
`IntegrateArgs`, `cli::MonitorArgs::read` becoming `TargetArgs` (so `monitor` takes
`--flow`), `watch_conditions()` answering seven words, and the new field on
`vocabulary::MatchFields`. Every command line and every stored record that read
before reads unchanged: a flow with no `landings/` holds none, a `flow:1:` cursor
still resumes, and the launch config's own `planner` override is the operator's.

**Departures from the task's wording, ruled or forced.**

1. *Where operation progress is filed.* "The flow journal" is each landing's
   own `events.jsonl` under the flow: a flow holds several landings, a death is
   written by whichever reader proves it, and the landing's directory is the one
   place both writers and every reader already agree on.
2. *A failed relay.* A landing whose operation progress could not be relayed is
   settled `landing-refused` — a blocker — and its own flow ends non-zero, owed
   closure, while the verb's exit status is still the forwarded one.
3. *A refused command line.* A command line `onevcs` refuses as it stands is
   still registered and forwarded, so it is refused in the sibling's words; no
   operation is prepared for work that never starts.
4. *The bus.* `onevcs` 0.51.0 requires `onemessagebus` 0.9.1, whose YAML parser
   places a filter refusal by line and column rather than by list path; the
   contract's marked copy of the bus grammar is re-decided against it unchanged.

   *2026-10-18, re-decided against 0.9.2.* The lock takes `onemessagebus` 0.9.2,
   which `^0.9.1` permits. Between the two releases only `src/inbox.rs`,
   `src/spool.rs` and `src/lib.rs` change, and `src/shared_clock.rs` is added: a
   bounded offer and withdrawal on the inbox. The envelope, the filter grammar and
   the matcher are byte for byte the same in both, so the manager ruled that
   `docs/contract.md`'s marked copy is re-decided against 0.9.2 with no change to
   its text. Only the release it names moves. The filter paragraph's line-and-column
   placement, re-decided against 0.9.1 above, is the same in 0.9.2.

```json
{
  "verbs": ["publish-branch", "repo-recover", "integrate"],
  "event_kinds": [
    "landing-registered",
    "landing-drafting",
    "landing-started",
    "landing-finished",
    "landing-refused",
    "landing-died"
  ],
  "significance": {
    "landing-registered": "progress",
    "landing-drafting": "progress",
    "landing-started": "progress",
    "landing-finished": "milestone",
    "landing-refused": "blocker",
    "landing-died": "blocker"
  },
  "terminal_kinds": ["landing-finished", "landing-refused", "landing-died"],
  "bundle_versions": {"events": "1.4.0"},
  "watch_condition": "landing-progress",
  "flow_watch_default_until": ["surface", "node-settled", "run-joined", "landing-progress"],
  "flow_cursor": "flow:2:<flow>:<landing>@<byte>/...:<run>@<byte>/...",
  "legacy_flow_cursor": "flow:1:<flow>:<run>@<byte>/...",
  "request": {
    "schema_version": 1,
    "landing_id": "landing-0123456789abcdef0000",
    "flow_id": "integrate",
    "session": "manager-1",
    "operation": "integrate",
    "subjects": [
      {"identity": "github.com/owner/service", "branch": "a"},
      {"identity": "github.com/owner/service", "branch": "b"},
      {"identity": "github.com/owner/service", "branch": "c"}
    ],
    "runs": ["build"],
    "pid": 4242,
    "host": "builder",
    "started": "linux-proc-stat:1",
    "began_at": "2026-10-13T00:00:00.000Z"
  },
  "ending": {
    "schema_version": 1,
    "landing_id": "landing-0123456789abcdef0000",
    "status": 0,
    "at": "2026-10-13T00:01:00.000Z"
  },
  "operation": {"schema_version": 1, "operation_id": "o-0123456789abcdef0000"},
  "transition": {
    "landing_id": "landing-0123456789abcdef0000",
    "flow_id": "integrate",
    "operation": "integrate",
    "subjects": [{"identity": "github.com/owner/service", "branch": "a"}],
    "message": "registered for session [0123abcd]"
  },
  "terminal": {
    "landing_id": "landing-0123456789abcdef0000",
    "flow_id": "integrate",
    "operation": "integrate",
    "subjects": [{"identity": "github.com/owner/service", "branch": "a"}],
    "message": "the forwarded verb finished with status 0",
    "status": 0
  },
  "labels": ["landing_id", "flow_id", "operation_id", "significance"],
  "planner_profile": {
    "include": [
      {"source": "pipeline"},
      {"source": "vcs", "significance": "milestone"},
      {"source": "vcs", "significance": "blocker"}
    ],
    "exclude": [{"source": "pipeline", "significance": "progress"}]
  }
}
```

**Observation placement, ruled by the manager.** A standalone flow has no graph
and gains no paid observer: its owning manager watches milestones and blockers,
and every detail is read with `monitor --flow <ID> --filter detailed` and the
landing's journal. Where an originating run exists, every operation event is
mirrored into its journal, which an already-live run observer reading `detailed`
sees; no settled run is revived and no monitor is started for a flow.

**What would close it.** A ruling adding the *Manager landings* surface to the
contract's views and channel paragraphs, the six kinds to its kind list, and the
new `planner` profile to its read-time profiles paragraph.

**How it is held.** `tests/e2e/manager_landings.rs` drives the three verbs through
the compiled binary over registered disposable repositories and real bare
origins — ownership before the drafting or operation hook, watch progress and
cursors, terminal outcomes, deaths by `SIGKILL`, acknowledgement refusals and
fail-closed Stop decisions. `tests/contract.rs`'s
`the_manager_landing_contract_is_what_the_divergence_record_names` reads the
block above, and `src/flow.rs`'s own tests read the same sidecar examples
through the declared types.

## 124. Review discovery reads each repository's drafts together — OPEN

**What the contract says.** Entry 122 reads feedback per draft. The approved
readjustment task replaces those calls in `onepipeline review` with the sibling's
combined standings and review read; `review-comments-read` keeps its existing
payload shape.

**Proposal (approved by the readjustment task).** The explicit discovery pass
uses `onevcs::review_standings` over the drafts of each repository and root,
passing no review marker so discovery can derive replies and rework state from
the full feedback. Discovery takes each draft's feedback from that answer and
journals it with the unchanged registered payload. A repository read that fails
contributes no feedback from that repository, and the performed receipt reports
the failure. View reads keep their existing per-draft operation.

```json
{
  "verb": "review",
  "discovery_read": "review_standings",
  "record_kind": "review-comments-read",
  "record_shape_changed": false,
  "view_read": "review_comments"
}
```

**What this build does.** `tests/e2e/review.rs` drives the compiled binary,
real linked onevcs and real git with the GraphQL response delegated to
onevcs-testing's remote double. The discovery journey asserts one
`review_standings` ledger entry for two drafts and no `review_comments` entry,
while retaining the feedback surfaces. The repository-read refusal journey
asserts an unsuccessful batched read produces neither feedback records nor
comment surfaces. The mixed-lineage journey holds the requested draft set. Additional journeys
hold alias/origin normalization, separate roots, successful discovery alongside
a failed repository, an unregistered host followed by recovery, and retained
records lacking a root or naming a foreign change request. The adapter journey
round-trips open, merged and closed states (including a deleted base), body,
head, draft state and every checks verdict through the real onevcs CLI against
the remote double's typed standings, and refuses a malformed query.
`tests/contract.rs` holds the block above and the unchanged payload registration.

## 125. Review draft republications defer their check watch — OPEN

**What the contract says.** A first publication watches its checks. The approved
readjustment task makes a review draft's republication settle at its push, with
its verdict held for the next explicit trigger.

**Proposal (approved by the task and its fallback amendment).** A republication
adopts the recorded change request with `defer_checks`. Its engine outcome is
`change-review-draft-unchecked`, its status is `done`, and its landing remains
`unlanded`. A clean restack reads no description and writes none. Reworks and
conflicted restacks keep their existing drafting. The distinct producer refusal
`UnrecordedChangeHead` falls back to the existing watched publication on the
same change request; a record naming a different branch stays a refusal.

```json
{
  "deferred_outcome": "change-review-draft-unchecked",
  "status": "done",
  "landing": "unlanded",
  "first_publication": "watched",
  "republication": {"defer_checks": true, "adopt": true},
  "fallback_refusal": "UnrecordedChangeHead",
  "fallback": "watched",
  "branch_mismatch": "refused",
  "bundle_versions": {"events": "1.4.0", "planner_channel": "1.4.0"}
}
```

**What this build does.** The private publication seam defers a recorded review
republication, falls back only for the producer's missing-record refusal, and
names that fallback on stderr. The rework journey drives the real binary and
onevcs over real git and the fake host: first publications watch checks, while
its rework and clean restack make no check-watch call. The cold-host journey
continues from the Markdown store with no change-head record, reworks the
same branch, observes the fallback, and holds the single original change request
open as a draft. Unit tests hold the outcome, status and landing classifier;
`tests/contract.rs` reads the block and the generated events bundle together.

## 126. Nothing kept a stack of drafts true while people merged drafts on the host — OPEN

**Proposal, for the planner who owns the contract: one verb, `onepipeline readjust RUN
[--json]`, and its planner-channel op `readjust`; eight journal kinds, `node-landed`,
`node-absorbed`, `change-reopened`, `node-readjusted`, `stack-landed-out-of-order`,
`change-closed`, `node-checks-read` and `readjust-read-failed`; seven surface kinds;
two outcome words, `change-review-draft-unchecked` (entry 125) and
`merged-during-rework`; and a `readjust` restack cause.** A draft's placement was
decided once, at dispatch, from the landings the run had recorded, and the run asked
the host again only at its end; so the drafts above one a person merged kept targeting
a landed branch, showing diffs full of merged work. The rule below is the approved
design of `authoring:pr-feedback-rework` (node `op-readjust`, which owns it; `op-review`,
`ui-relink` and `aio-adopt` restate it), and this build implements it.

**Readjustment, run first by every trigger and by nothing else.** Every *draft* of the
run — each lineage head on a repository with its lineage's change request, not recorded
landed, absorbed or closed, in any status — is read in **one batched standings read
per (normalized repository, root) group**: `review_standings` in `onepipeline review`,
whose discovery then reads each draft's feedback out of that same answer, and
`change_standings` everywhere else. Each answer is journalled once per change: merged
into the root `node-landed {node, change_url, commit, detected_by: readjust, trigger}`,
landing it, and `node-landed {…, detected_by: absorber-landed, via}` for what was
absorbed into it; merged into another node's branch `node-absorbed {node, into,
change_url, commit}` with a non-blocking `stack-merged-out-of-order`; merged into the
root while unlanded ancestors' work rode along, `stack-landed-out-of-order {node,
carried}` with a surface of that name; closed under a parent the same read reports
merged, its base deleted, recovered — `reopen_change` restoring the parent's branch at
its merged head, journalled `change-reopened {node, change_url, restored_base}`, the
retarget then passing `remove_restored_base`; closed otherwise `change-closed {node,
change_url}` with a non-blocking `change-closed`; merged into a branch neither the
root nor any node's, **nothing journalled about the node** and a **blocking**
`change-merged-elsewhere` question naming it, its change request, the merge commit and
the branch, the node and everything depending on it readjusted by nothing until it is
answered. A repository whose read failed journals `readjust-read-failed {repo, detail}`
and its drafts are left exactly as they were; the trigger goes on with the rest. Every
unlanded draft connected to a landed or absorbed node by same-repository dependency
edges, in either direction, is then owed a readjustment, folded from the record.

**Placement and the restack.** Each owed draft waits while it, or a dependency's
lineage head, is in flight or itself owed one — so each parent's push precedes the
restack of the draft above it — and is then placed by `stack::placement` over the
fresh record (a landed dependency dropped, an absorbed one replaced by its absorber) and
restacked by entry 121's procedure: `node-restack-started` with cause `readjust` — onto
the root's branch at the landing commit for a draft placed on the root — a session on
its own branch with the new base merged in at the open, a stack base advanced over the
root before its remaining parents. Whatever the identity's `base_merge` policy, a
session that opened clean on a base whose head its branch does not carry has that head
merged into its worktree by the engine — `onevcs`'s `on-conflict` open merges only on a
conflict or a host requiring up-to-date branches — and a conflict there is handed to the
draft's worker exactly as one the open stopped on. A clean merge publishes with `defer_checks` and
`adopt` and no drafting; a conflict is concluded by the draft's worker. After the push,
and only then, one `retarget_change` moves the change request and writes its
description with the Stack block rewritten between its markers from the body the read
returned (`retarget: unchanged` where the host already targeted the base, and no write
where the placement did not move); the change request stays a draft. `node-readjusted
{node, from: {base, stack_parents}, to: {base, stack_parents}, cause, head,
agent_dispatched, retarget: retargeted | unchanged | none, content: merged | pending}`
is journalled ahead of the node's ordinary `node-settled`. A draft failed or parked
holding its change request is retargeted at once with no merge (`content: pending`)
and a non-blocking `readjust-pending` names `retry`, whose placement merges the base;
a draft a person retargeted by hand is moved back, its `from` naming the replaced base,
with `change-base-overridden`. A tree-identical republication that answers
`NothingToPublish` puts its merge head on the origin with `preserve_branch` onto the
same change request and settles `change-review-draft-unchecked`; one the origin refuses
settles `failed`, records no readjustment, and stays owed. A retarget the host refuses
leaves the pushed draft's settlement saying so, records no readjustment and leaves it
owed, and the next trigger moves it — the host's base, as the latest read saw it,
counted beside the record's. A reopen the origin or host refuses is said in the receipt
(exit 1), records nothing and moves nothing of the still-closed draft until a later
trigger's read recovers it, from a parent recorded landed when that read no longer
carries the parent. A closed draft, and one merged into an unknown branch, is never
restacked; once the question about the latter is answered — claimed and answered on
the planner's queue, as every decision point is — the drafts above it are readjusted
again.

**Verdicts.** A republication of a review draft — a readjustment's, a restack's, a
rework's and a repair's — settles `done` at its push as `change-review-draft-unchecked`
(entry 125); a first publication still watches its checks. Every later trigger's read
records `node-checks-read {node, head, verdict: pending | passed | passed-with-skipped
| failed | none-required}` for each draft whose verdict is owed, and for a settled
review draft whose head on the host moved past the recorded one — a cold host's case —
once per head. A green verdict reads as `change-review-draft`; `failed` re-dispatches
the node onto its same branch with the failed checks as its refusal, as a
`checks-failed` publication's re-dispatch does; `pending` leaves it outstanding and is
read again by the next trigger — a moved head read `pending` included, which then reads
as `change-review-draft-unchecked` until a verdict is reached.
`status`, `results`, and the `review` and `readjust` receipts name every draft whose
verdict is outstanding.

**Rework.** Applying a `rework` — by the driver or by a `reply` to a run nothing drives
— readjusts first, so a node found landed is refused naming `add` and one absorbed is
refused naming its absorber. The read immediately before a rework's republication
continues that trigger, batched across the republications ready in one pass: a
replacement whose change request a person merged after it was dispatched — into the
root, into another node's branch, or into a branch this run does not know — publishes
nothing, settles `failed` with `merged-during-rework`, keeps its work on its branch,
and a non-blocking `merged-during-rework` names what goes on: `add`, the absorbing
node, or the question about the unknown merge. A deferred republication whose change
request this host's newest record says carries another branch is refused by `onevcs`
before anything is pushed; it never falls back to a watched publication, settles the
replacement `failed` saying so, and raises a non-blocking `finding` to the planner. A replacement placed anywhere
but where its lineage's change request was drafted is retargeted after its push,
journalled `node-readjusted` as above.

**Triggers.** `trigger` names the one whose read found it: `review`, `readjust`,
`rework` (applying one, or its republication), `placement` (a restack, or a placement
of a lifecycle node on unlanded drafts at dispatch — read once per pass and once per
node however long it is held) and `continuation` (a continuing launch and an adoption,
after the store and journal are folded and before the first dispatch). Nothing polls:
no timer, idle pass or interval flag reads anything, and `start` takes no interval.

**The store.** A restack or readjustment in flight projects as the settlement it
started from, an outcome as `change-review-draft` whether its verdict is read or not,
and a clean restack's or readjustment's settlement that left its base and stack
placement (its parents' branches and stack base) where they were writes no task; a
landing, an absorption, a moved draft's base and stack, a recovery, a red verdict's
repair and a rework's own fields are written. A cold host reads a draft's head off its
branch on the origin and its verdict off its first trigger's read.

**The host's calls, counted.** A readjustment's own calls are one batched standings read
per group and one `retarget_change` or `reopen_change` call per affected change request,
none bypassing `onevcs`; a retarget writes the description the driver's own batched
read returned, which a whole-journal re-fold keeps, and a draft no such read answered is
left owed rather than read alone. Inside each call the linked `onevcs` 0.52.0 — whose two calls
are unchanged since 0.49.0 — makes its own: a
`retarget_change` two single-change standings reads (before and after its write) and
the repository's visibility read its write guard makes; a `reopen_change` two
single-change standings reads, the same visibility read and the restore push. The
restack's session open declares that the engine merges the moved base itself
(`onevcs`'s `caller_merges_base`), so it asks the repository's visibility and never
whether the host requires an up-to-date branch (`rules/branches/<base>`); the busy review
round (`the_busy_review_round_ends_answered_and_true_and_records_what_it_spent`) holds
that none of its restacks or readjustments makes that read.

**The SDK.** `verbs::readjust(paths, session, timeout) -> Result<ReadjustReceipt>`,
`verbs::render_readjust` and `ReadjustReceipt::exit_code` (the `review` verb's shape,
exit 1 for a failed host read); `ReviewReceipt::Performed` gains `outstanding:
Vec<String>`, omitted when empty — a **source-level break** for a consumer that
constructs or exhaustively destructures it; `cli::Command::Readjust(ReadjustArgs)`;
`channel::Command::Readjust {}` and `channel::layout::Op::Readjust`. The published
documents: `schemas/events.json` stays at the unreleased `1.4.0` entry 125 raised it
to and adds the eight kinds and the `readjust` cause; `schemas/planner-channel.json`
rises from `1.3.0` to `1.4.0` for the op.

**The host double, substituted.** The task names `onevcs-testing`'s remote double for
these journeys, but that double is an in-process `RemoteHost`, and the compiled binary
reaches a host only through `onevcs`'s `gh` subprocess (`ONEVCS_GH`), so it cannot drive
that double. By the manager's ruling on this node, the journeys run on this repository's
own `ONEVCS_GH` double, `fake-gh`. Every person move is made through its hidden `__person`
entry: a squash or merge commit written onto the on-disk origin, the head kept or deleted
with dependants retargeted or closed, a close, a retarget by hand, and a per-head check
verdict. The host-call bounds are asserted on its recorded `gh` invocations. The review
journeys keep reading feedback from `onevcs-testing`'s `FileHost` through `fake-gh`'s
GraphQL adapter.

**A test seam.** The idle journey shortened the idle claim interval through
`ONEPIPELINE_IDLE_CLAIM_CHECK_SECONDS`, entry 119's seam; entry 128 retires it, and the
journey shortens the claim interval through that entry's setting instead.

```json
{
  "verb": {"name": "readjust", "op": "readjust", "json_flag": "--json"},
  "sdk_verbs": ["readjust", "render_readjust"],
  "receipts": {
    "performed": {"state": "performed", "error": "github.com/owner/other: the standings could not be read", "outstanding": ["b"]},
    "quiet": {"state": "performed"},
    "requested": {"state": "requested", "request": 7}
  },
  "triggers": ["review", "readjust", "rework", "placement", "continuation"],
  "event_kinds": ["node-landed", "node-absorbed", "change-reopened", "node-readjusted", "stack-landed-out-of-order", "change-closed", "node-checks-read", "readjust-read-failed"],
  "records": {
    "node-landed": {"node": "a", "change_url": "https://github.com/owner/service/pull/1", "commit": "1f2e3d4c5b6a79881726354453627180918a7b6c", "detected_by": "readjust", "trigger": "readjust"},
    "node-absorbed": {"node": "b", "into": "a", "change_url": "https://github.com/owner/service/pull/2", "commit": "2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d"},
    "change-reopened": {"node": "b", "change_url": "https://github.com/owner/service/pull/2", "restored_base": "me/run/a"},
    "node-readjusted": {"node": "b", "from": {"base": "me/run/a", "stack_parents": ["a"]}, "to": {"base": "main", "stack_parents": []}, "cause": ["a"], "head": "3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e", "agent_dispatched": false, "retarget": "retargeted", "content": "merged"},
    "stack-landed-out-of-order": {"node": "b", "carried": ["a"]},
    "change-closed": {"node": "a", "change_url": "https://github.com/owner/service/pull/1"},
    "node-checks-read": {"node": "b", "head": "3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e", "verdict": "passed"},
    "readjust-read-failed": {"repo": "github.com/owner/other", "detail": "the standings could not be read"}
  },
  "absorbed_landing": {"node": "b", "change_url": "https://github.com/owner/service/pull/2", "commit": "1f2e3d4c5b6a79881726354453627180918a7b6c", "detected_by": "absorber-landed", "trigger": "readjust", "via": "a"},
  "detected_by": ["readjust", "absorber-landed"],
  "retarget": ["retargeted", "unchanged", "none"],
  "content": ["merged", "pending"],
  "verdicts": ["pending", "passed", "passed-with-skipped", "failed", "none-required"],
  "surfaces": {
    "change-closed": false,
    "stack-merged-out-of-order": false,
    "stack-landed-out-of-order": false,
    "readjust-pending": false,
    "change-base-overridden": false,
    "merged-during-rework": false,
    "change-merged-elsewhere": true
  },
  "outcomes": ["change-review-draft-unchecked", "merged-during-rework"],
  "restack_cause": "readjust",
  "test_seam": "ONEPIPELINE_IDLE_CLAIM_CHECK_SECONDS",
  "bundle_versions": {"events": "1.4.0", "planner_channel": "1.4.0"}
}
```

**What this build does.** `tests/e2e/readjust.rs` drives every rule through the compiled
binary and the real linked `onevcs` over a real origin on disk, with GitHub at
`onevcs`'s `ONEVCS_GH` seam: the `fake-gh` double answers the batched standings read,
the retarget and the reopen out of the change requests it holds, and a person's moves —
a squash or merge commit written onto the origin, a head kept or deleted with the host
retargeting or closing what was based on it, a close, a retarget by hand, a verdict on a
head — are made through its hidden `__person` entry, which validates every argument
before it writes and is recorded on no ledger. The journeys: case 1 with the head kept,
deleted and retargeted, and deleted and closed (`a_parent_merged_*`); case 2
(`one_of_several_parents_landing_*`); case 3 (`a_whole_lower_stack_landing_*`); a
failed read, undriven and driven (`a_repository_whose_read_failed_*`,
`a_driven_readjust_whose_read_fails_says_so`); the landings around a rework
(`a_rework_after_a_landing_*`, `a_landing_during_a_rework_*`,
`a_change_merged_during_its_own_rework_*`, `a_change_absorbed_during_its_own_rework_*`,
`a_change_merged_elsewhere_during_its_own_rework_*`, `a_rework_of_a_node_merged_since_*`);
the out-of-order merges (`a_draft_merged_into_its_parent_s_branch_*`,
`a_draft_above_two_absorptions_*`, `a_draft_merged_into_the_root_ahead_*`,
`a_failed_draft_is_retargeted_*`, `a_draft_retargeted_by_hand_*`,
`a_draft_closed_unmerged_*`); the refusals (`a_refused_reopen_*`, `a_refused_retarget_*`,
`a_tree_identical_republication_the_origin_refuses_*`,
`a_republication_onto_a_draft_recorded_as_another_branch_s_*`) and a conflicted
readjustment (`a_conflicted_readjustment_*`) and one under `base_merge: on-conflict`
over a host not requiring up-to-date branches
(`a_readjustment_merges_the_root_in_where_the_policy_merges_only_on_a_conflict`);
deferred verdicts
(`deferred_republications_*`, `every_deferred_verdict_word_*`,
`a_cold_host_reads_a_moved_heads_pending_verdict_*`); store writes
(`the_store_is_written_only_*`); a journey per trigger and the idle driver
(`review_readjusts_before_discovery`, `a_restack_readjusts_before_it_starts`,
`a_placement_at_dispatch_*`, `a_continuing_launch_*`, `an_adoption_*`,
`an_idle_driver_asks_the_host_nothing`); the verb's requested receipt and its refusal
beside another op (`a_driven_readjust_the_driver_cannot_answer_in_time_*`,
`a_readjust_beside_another_op_is_refused`); the amendment's two-root grouping and
unknown branch (`drafts_on_two_roots_*`, `a_draft_merged_into_an_unknown_branch_*`); a
branch name read as its own repository's, for an absorption and a recovery
(`drafts_merged_into_same_named_branches_*`, `drafts_closed_under_same_named_branches_*`);
an absorption and its absorber's landing found by one read
(`an_absorption_and_its_absorber_s_landing_*`); and a failed read holding a draft an
earlier trigger left owed (`a_failed_read_leaves_a_draft_*`). The
rework and restack journeys of entry 121 read a republication
`change-review-draft-unchecked` at its push and `change-review-draft` once `readjust`
reads it green. `tests/contract.rs`'s `the_readjustment_is_what_the_divergence_record_names`
holds the block above against the public types, the registered documents and the
published bundles.

## 127. Dispatch scratch accumulated for the lifetime of the run directory — OPEN

**Departure.** Divergence 48 says dispatch scratch is thrown away with the run.
Run directories retain journals and reports indefinitely, so scratch never ended.

**Proposal, approved for the scratch-reclamation plan.** A run reaching
`SETTLED` removes every directory beneath its `scratch/`, then that root. At
`ENDED failed`, `ENDED unfinished`, `ENDED stopped` and `PAUSED`, it measures and
keeps scratch. The first ending producer journals exactly one account: the driver
letting go, stop after `run-stopped`, or a reply applying an edit to an undriven
run. This is independent of run-end hooks. A run made live and ending again gets
a fresh record. `HOST SHUTDOWN` and run-level `PARKED` get none.

The two new `PipelineKind`s register at `agent.pipeline.<kind>@2`:

```json
{
  "event_kinds": ["scratch-removed", "scratch-retained"],
  "scratch-removed": {"trigger": "success", "dirs": 3, "bytes": 4096, "failed": []},
  "scratch-retained": {"ending": "failed", "dirs": [{"path": "/absolute/run/scratch/dispatch", "bytes": 4096}], "total_bytes": 4096},
  "bundle_versions": {"events": "1.5.0"}
}
```

Removal's `trigger` is `success` or `discard`; each `failed` item is an absolute
`path` and nonempty `error`. Retention's `ending` is `failed`, `unfinished`,
`stopped` or `paused`. Bytes are allocated disk usage, measured in one walk at
that ending or removal, never by a view. Existing journal envelopes stay at 2;
the additive published events bundle rises to 1.5.0 and is regenerated.

`status RUN` beside free space and `results RUN` after hooks and maintenance read
the latest scratch record. A retained record prints:

```text
  scratch kept: <N> dir(s), <X.X> GiB — remove with: onepipeline scratch discard <run-id>
    <absolute dir>  <X.X> GiB
```

Directories are largest first. Status lists five, then
`    … and <k> more, <X.X> GiB — full list: onepipeline results <run-id>`;
results lists all. While paused the header ends
`— kept while paused; discard with onepipeline scratch discard <run-id> once the run ends`.
A partial removal prints in both views
`  scratch: <k> dir(s) could not be removed: <first path>: <error>`.
A run whose reading is neither an ending nor a pause (`ACTIVE`, `PARKED`,
`DRIVER DEAD`, `HOST SHUTDOWN`), including one made live again after an ending,
prints neither line until its next ending writes a fresh record.
Neither view walks scratch. `RunReading` and planner surfaces do not change.

`onepipeline scratch discard RUN` resolves exactly one id under the runs root,
admitting only undriven `SETTLED` or `ENDED failed|unfinished|stopped`, including
old runs without scratch records. It refuses all other states, unknown and
path-like ids, and a symlink scratch root, with exit 2 and nothing deleted.
Links within scratch are removed as links. No journal, report, launch record or
other run file is removed. Complete removal (including nothing) exits 0;
partial filesystem failure exits 1 and names every failure on stderr.

Stdout is `removed <N> scratch dir(s) of run <run-id>, <X.X> GiB freed:`, then
`  <absolute dir>  <X.X> GiB` per removed directory, largest first. With nothing:
`removed 0 scratch dir(s) of run <run-id>, 0.0 GiB freed` without a list.
Stderr refusals are `onepipeline scratch discard: run <run-id> is <WORD>, not ended; its scratch is kept and nothing was deleted`,
`onepipeline scratch discard: <run dir>/scratch is a symlink; nothing was deleted`,
or `onepipeline scratch discard: no run named '<arg>' under the runs root; deleted nothing`.
Each filesystem failure is `onepipeline scratch discard: could not remove <absolute dir>: <error>`.

**Manager ruling.** The plan fixes this behavior, revoking divergence 48's lifetime
restatement. The manager approved the next free entry, then 123 (114 and 122 were
occupied), and the events bundle's next minor, then 1.4.0 (1.3.0 is entry 122's), with
new payloads at 2. Entry 123 and bundle 1.4.0 were then taken on `main` by the manager
landings, so merging `main` moved this record to 124 and the bundle to 1.5.0 under that
same next-free ruling; a later merge of `main`, whose review readjustment took 124
through 126 at bundle 1.4.0, moved this record to 127, its bundle staying 1.5.0. Public `verbs::` functions keep CLI parity:
`scratch_discard(root: &Path, run: &str) -> Result<ScratchDiscard>`,
`ScratchDiscard::exit_code()`, `render_scratch_discard` for stdout and
`render_scratch_discard_errors` for stderr. `cli::ScratchCommand::Discard { run }`
is parsing over that call. Land's temporary drafting scratch and historical
automatic cleanup are outside this proposal.

The manager also ruled that `summary.json` and `checkpoint.json` may refresh as
normal derived caches when discard appends or reads; all other files outside
scratch retain their bytes, including the prior journal as an unchanged prefix.

Driver handling uses its own settlement fold, inside the final handover before
releasing ownership, rather than inferring an ending from its still-live pid.
The manager directed this after the released-driver liveness investigation.

The manager approved the conservative unreadable-journal guard: a non-strict
fold cannot prove its displayed ending. Discard refuses it with exit 2 and the
existing known-run refusal line naming that displayed word; automatic handling
keeps scratch untouched. No new word, field or planner surface is introduced.
The driver and an undriven replying writer record scratch inside their final
handover before releasing ownership, using their own settlement fold.

For partial removal the manager ruled that the public `scratch-removed.dirs` and
`bytes` count only fully removed dispatch directories, agreeing with stdout.
Failed directories remain named in `failed`; private workload telemetry separately
accounts for every entry, directory and byte walked.

The manager approved prevalidating every top-level dispatch path before any
walk or deletion. A non-UTF-8 path cannot be represented by the fixed payload:
automatic handling keeps scratch with a diagnostic, and discard refuses with
exit 2 naming `scratch path is not UTF-8`, leaving scratch and journal unchanged.
This is the same invalid-filesystem-input class as symlink and unreadable roots.

## 128. Every running driver read its project's claim at every pass that would dispatch or publish — OPEN

**Proposal, for the planner who owns the contract: one setting,
`ONEPIPELINE_CLAIM_INTERVAL_SECONDS`; `acknowledged` and `lease` fields on entry 119's
`onepipeline.driver` claim; and one more project key beside it, `onepipeline.publishing`;
entry 119's idle check and its seam, `ONEPIPELINE_IDLE_CLAIM_CHECK_SECONDS`, are
retired.** Entry 119's supersession check had
every running driver read its project's claim at the start of each pass that would
dispatch or publish, so that a driver another one had taken over stopped at its next
pass. On a GitHub Projects board each read is a quota call, and a busy review round made
about 31 of them, almost every one confirming that nothing had changed. By the user's
ruling — "yes redesign adopter should read the claim" — the waiting moves onto the
adopter: takeovers are rare and deliberate, so the takeover, not every running driver,
carries the cost. The rules below are this build's; the contract's wording, and entry
119's, are unchanged until it is ruled on.

**Revised: no timed read, and no lapse.** This entry first had a running driver read its
claim once per claim interval and work on the lease that read gave it. A driver started
nothing on a read older than one interval, and ended every dispatch it had in progress
once no read had confirmed the project its own for two intervals. In one run every read
found no claim, because the board update carrying it was refused by the plan store's
write screening, and some reads timed out or were rate limited. Each lapse ended a
dispatch that was working correctly, six times on one node. The user ruled: "things
rarely change owners and it's always a very explicit thing by the user. we do not need
to be monitoring constantly to see if something else is taking ownership", and "even if
it did work properly and not cause other issues, it's just using a bunch of quota for no
reason when we're not expecting any change". Board quota is shared by every session on a
host. The manager then ruled the design below (option A, `c-bd079e31ab9bded2bbc47048ed23e9ed`)
and the publication hold (`c-9e201e02a82f09b267b00cf621fdfd24`).

### When a driver reads its claim

A running driver reads its project's claim in two places only. **An adoption reads it on
its first pass**, before it claims anything, as before. **A driver reads it once
immediately before each publication starts**, after the fence naming that publication has
landed. One read covers every publication the pass starts together. Nothing reads the claim
on a timer, nothing reads it before a dispatch, and no read renews or lapses anything. A
launch's driver starts on the read that let it launch. Each read is bounded at 20 seconds,
and none is made inside a wait the store asked for.

What a read answers:

- **another run's claim** — neither this run's nor the one its launch knowingly took
  over — **supersedes** the driver, as entry 119 says. A publication the read was made for
  is withheld, as is one the pass had not started;
- **this driver's own claim, the one it took over, or no claim** lets the publications
  go ahead. No claim can mean the claim never reached the board, or that a run that took
  the project over has finished and released it;
- **a read that fails, outlasts its deadline, or is not made inside a wait the store
  asked for** holds the publications it was made for, and only those. The read is made
  again five seconds later, or once the store's wait has passed, until one answers. A read
  the store refuses as rate limited, naming a wait, keeps that wait in the run's directory
  (`writeback-wait.json`, entry 72), so neither the next read nor write-back asks the store
  anything before it has passed. No dispatch is ended, no dispatch is kept from starting,
  and no publication already under way is interrupted. An adoption's own first read that fails is said on its log, and the
  adoption goes on driving.

The hold is what keeps the two drivers' publications apart, below. A read that publishes
regardless of its answer would let a displaced driver publish beside its adopter, and the
store offers nothing else to learn a takeover by: a project write is not conditional, and
answers only the value of the key it wrote, so the fence's own write cannot carry the
claim. A build that published on an unanswered read overlapped that way on Windows. The
manager ruled (`c-9393725b989e73d442cbf70b69d63302`, restated by its note
`driver-claim-no-polling-r2`, which replaces an interim note that had ruled out any hold)
that an unanswered or empty read never ends anything in progress and never stops a
dispatch starting, while the one publication it precedes waits until a read answers,
never re-reading faster than the store's own rate-limit wait allows.

**The fence.** Before any publication starts, the driver writes the project's
`onepipeline.publishing` — `{"run", "host", "nodes", "at"}`, the nodes whose publications
are under way — and reads the claim only once that write has landed. Once a publication has
settled, and its settlement has landed (entry 129), it writes the key again without that
node. Where that would leave the key naming none, a driver still driving leaves it standing
for ten seconds first, and then writes `null`. A publication starting inside that time
replaces the key in one write, as each draft of a restack does after the one below it, so a
review round does not pay one write clearing the fence and one naming the next. A fence
left naming a settled publication only holds a takeover up to ten seconds longer. A
superseded driver clears at once, and a closeout clears before its release. A write the
store refuses starts nothing, and is made again five seconds later. A superseded driver reads the key before it clears it, and clears only its
own.

A driver the read **supersedes** starts nothing more. A dispatch in flight settles
unpublished with its branch kept, and a publication already under way finishes. It goes
on projecting what it settles — never the claim, and no closeout's release — so the run
that took over starts from it. Once nothing of its own is in progress and that projection
has landed (waited for once, at most 20 seconds, entry 129), it retires its write-back and
**acknowledges the claim**. An adoption whose first read finds the takeover has started
nothing, so it owes no acknowledgement and writes nothing.

### The acknowledgement

The superseded driver writes the claim that superseded it back, exactly as it read it,
with one more key: `acknowledged: {"run", "host", "at"}` — its own run, its host and an
RFC 3339 instant. It is written once, bounded at 20 seconds, and not written inside a
wait the store asked for; what could not be written is said on standard error. A claim
carrying it reads as the claim it was everywhere a claim is read, so it refuses a launch
and admits a `--take-over` exactly as one without it; an `acknowledged` that is not that
shape refuses the claim as entry 119's keys do. A run that lets go of the project — at its
closeout, or at a `stop` whose teardown was clean — has nothing of its own in progress
either: where the read its release makes first finds another run's claim nothing has
acknowledged, it writes that acknowledgement instead of releasing. So a takeover of a
driver that ends before it ever reads the takeover starts then. The next projection of the
driver that took over writes its claim without it.

### The terms a claim states

Every claim this build writes states the terms its host was given — `lease:
{"interval_seconds", "cancel_grace_seconds"}`, the claim interval and the cancel grace —
because a run taking the project over waits out *that* host's grace, not its own: hosts
are configured one by one. A `lease` naming an interval outside 1 to 86 400 seconds, a
grace of zero, or any other key refuses the claim, as entry 119's keys do. It is optional:
a claim without one is a claim an older build wrote, which the events bundle still reads,
and it is omitted from no claim this build writes. The `DriverClaim` payload gains it, so
`schemas/events.json` rose to `1.6.0`. Merging `main`, whose scratch reclamation (entry
127) took that number and bundle `1.5.0` first, moved this record from 127 to 128 and its
bundle from `1.5.0` to `1.6.0`. The revision rewords the type's description, which entry
139 records.

**The setting.** `ONEPIPELINE_CLAIM_INTERVAL_SECONDS` — 300 seconds unless it names a
positive whole number of seconds, a day at most — now governs only what still reads the
claim on a timer: a takeover's poll while it waits, below. Its claim states it. A launch
that sets it is not refused, and a value outside the range falls back to the default.

### The takeover

`start --take-over` over a claim — or over a value that is not one — writes its own claim
on the project before it continues anything, after every check the launch makes, naming
the run it is about to mint, this host, the launching session, the launcher's pid and the
instant. It then **starts nothing** until the claim on the store carries an
`acknowledged`, or until **the takeover wait** — the cancel grace the displaced claim's
`lease` states, plus ten seconds — has passed since the adopter's write landed *and* a read
after that finds no `onepipeline.publishing` naming the displaced run on its host. A fence
that still names one holds the takeover for as long as it stands — until it is cleared or
the displaced driver acknowledges — and is said once, naming the nodes and when they were
fenced; one the read cannot make out holds it until an acknowledgement. A claim stating no
`lease` — or a value that is not a claim — names a driver whose fence this build cannot
vouch for, so its takeover starts **only on an acknowledgement**, which a driver of this
build writes once it reads the adopter's claim; taken over on the displaced run's own host,
that host's records prove a run that nothing drives, as before. Waiting, it reads the claim
every tenth of its own interval, at least one and at most thirty seconds apart, and says on
standard error what it waits on and how long. A claim naming another run that replaces its
own while it waits refuses the launch as `ProjectDriven`, exit 2. Once it may start, it
**reads the project again**, and continues and pins from that read — so what the displaced
driver settled while it was being taken over is continued rather than dispatched again —
and its write-back starts from it.

**Why the fence keeps publications apart.** The displaced driver writes its fence, and
reads the claim only once the fence has landed. It publishes only on a read that answered
without naming the adopter. The adopter writes its claim, and reads the fence only once its
claim has landed. So of the two reads, at least one finds the other's write. Either the
displaced driver finds the adopter's claim and withholds, or the adopter finds the fence
and waits for it to clear. A publication is not bounded by any wait — its push and its
change request are with the host — so this is what holds it. The wait itself proves
nothing about a driver that reads nothing on a timer. It gives a live driver the moment to
answer, and lets a dead one be taken over.

**What a dispatch may still do.** A dispatch is not fenced. A live displaced driver that
has not yet read the takeover — it reads at its next publication, its closeout or its stop
— may still start a dispatch after the adopter has begun. That dispatch publishes nothing:
its publication's read finds the adopter's claim, withholds it with its branch kept, and
the driver stops and acknowledges. The manager accepted this gap. Once the displaced driver
has read the takeover, it starts no dispatch and no publication.

**The same host.** A claim naming a run of this host, under this host's runs root, whose
ownership lock is free has no driver, which the host's own records prove: `--take-over`
writes nothing first and waits on nothing, as before. An `adopt` reads the claim on its
first pass, as before; a displacement the run's own records carry — its lock, its launch
record — works as it did.

### What this does not change

Entry 119's limits stand: the claim is not atomic, and two launches reading no claim at
the same moment both launch, the later claim winning; the other driver stops at its next
read, now its next publication's, and acknowledges as it lets go. The fence is not atomic
either: a write of it the store refused may still land later, over a newer one, and a
superseded driver's read and clear are two calls. Each costs a store write before a pass's
publications start and one once they have settled, the second saved where another
publication starts inside the ten seconds, which the comparable plan's record and the busy
review round count. The acknowledgement is written over the claim without a read beside it: a third
launch's claim written in that instant is replaced, and that launch is then refused at
its next look, which is the safe end of that race.

```json
{
  "setting": "ONEPIPELINE_CLAIM_INTERVAL_SECONDS",
  "claim_interval_seconds": 300,
  "max_claim_interval_seconds": 86400,
  "claim_read_deadline_seconds": 20,
  "claim_reads": {"timed": false, "before_dispatch": false, "adoption": "its first pass", "before_publication": "once, after its fence has landed"},
  "unanswered_read_before_publication": {"holds": "that publication", "retry_seconds": 5, "rate_limited": "waits out the wait the store named"},
  "takeover_wait": {"cancel_grace": "ONEPIPELINE_CANCEL_GRACE_SECONDS", "slack_seconds": 10, "terms": "the displaced claim's lease", "without_terms": "acknowledgement only"},
  "takeover_poll": {"per_interval": 10, "min_seconds": 1, "max_seconds": 30},
  "settlement_landing_wait_seconds": 20,
  "acknowledged_key": "acknowledged",
  "driver": {
    "run": "drafts-2",
    "host": "host-b",
    "session": "claude-code:3f9a1c2e",
    "pid": 41790,
    "claimed_at": "2026-10-16T09:40:58.551Z",
    "lease": {"interval_seconds": 300, "cancel_grace_seconds": 300},
    "acknowledged": {"run": "drafts", "host": "builder", "at": "2026-10-16T09:42:01.002Z"}
  },
  "publishing_key": "onepipeline.publishing",
  "publishing": {"run": "drafts", "host": "builder", "nodes": ["x"], "at": "2026-10-16T09:40:12.090Z"},
  "fence_retry_seconds": 5,
  "fence_linger_seconds": 10,
  "bundle_versions": {"events": "1.6.0"},
  "retired": ["ONEPIPELINE_IDLE_CLAIM_CHECK_SECONDS", "ONEPIPELINE_TEST_CLAIM_BEGIN_GATE", "ONEPIPELINE_TEST_CLAIM_READ_GATE"],
  "loop_stats_count": "claim_reads"
}
```

**What this build does.** `tests/e2e/continuation.rs` drives it through the compiled binary
over a real `local-md` store — the scripted one where a journey counts the store's own
calls — the real linked `onevcs` over a real origin, and GitHub at `onevcs`'s `ONEVCS_GH`
seam shared by every host, with two real drivers on two hosts:

- the reads: `a_running_driver_reads_its_claim_only_immediately_before_a_publication`
  counts, over a dispatch running for many of the old intervals, the driver's own
  `claim_reads` (its `ONEPIPELINE_LOOP_STATS` report) and the store's own count of
  project reads: none while it dispatches, and one before its publication.
  `a_pass_that_dispatches_three_nodes_reads_the_store_for_none_of_them` holds that a
  dispatch reads nothing;
- the four answers, each on a run with a dispatch in flight for longer than the old lapse,
  each showing the dispatch is not ended, a later dispatch still starts, another starts
  and settles while that one's publication waits, and the publication goes ahead once a read
  answers:
  `a_claim_read_that_fails_ends_no_dispatch_and_holds_only_its_publication`,
  `a_claim_read_that_times_out_ends_no_dispatch_and_holds_only_its_publication`,
  `a_rate_limited_claim_read_ends_no_dispatch_and_holds_only_its_publication` and
  `a_claim_read_finding_no_claim_ends_no_dispatch_and_publishes`. The rate-limited one also
  counts, off the store's own record, no project read inside the wait the store named;
- the takeover of a live driver mid-dispatch:
  `a_driver_taken_over_mid_dispatch_withholds_its_publication_and_hands_over`, which shows
  the displaced driver withholding at its publication's read, starting nothing after it,
  and acknowledging, and the adopter starting on that and continuing the node on its
  branch, with one change request per branch;
- the gap: `a_displaced_driver_that_has_not_read_the_takeover_publishes_nothing_it_starts_after_it`
  has the adopter start once its wait has passed while the displaced driver still runs, and
  shows the dispatch that driver starts after it withheld at its publication's read;
- the order: `a_takeover_recorded_before_an_unanswered_read_ahead_of_a_publication_publishes_nothing_of_the_displaced_driver`
  holds the displaced driver at a failpoint between its fence landing and its read, records
  the takeover there, and has the board refuse that read — the order a Windows run of
  `rework::a_takeover_before_a_reworks_push_leaves_the_restack_it_owes_unpublished` reached
  on a build that published on such a read. The publication waits, the next read finds the
  adopter's claim, and the displaced driver publishes nothing;
- a dead driver: `a_takeover_whose_displaced_driver_died_proceeds_once_its_wait_has_passed`,
  and `an_in_flight_dispatch_left_on_the_store_is_continued_by_a_host_that_takes_the_project_over`;
- the fence: `a_publication_held_past_the_whole_takeover_wait_holds_the_takeover_until_it_has_finished`
  holds the displaced driver's push at the host past the whole takeover wait — with the
  displaced host given a longer cancel grace than the adopter, so the adopter's own terms
  would have let it start — and asserts that the adopter mints nothing while it is held and
  says what it waits on; `a_publication_whose_fence_the_board_refuses_starts_once_a_later_write_lands`,
  `a_takeover_finding_a_fence_it_cannot_read_waits_until_it_is_cleared`,
  `a_takeover_finding_a_fence_naming_no_publication_waits_until_it_is_cleared` and
  `a_superseded_driver_whose_read_before_clearing_its_fence_fails_still_hands_over` drive
  the fence's failures;
  `a_publication_soon_after_the_last_replaces_its_fence_in_one_write` counts one store write
  between two publications one after the other, and shows the fence cleared once its linger
  has passed while the driver goes on dispatching, and none left after the closeout;
- the acknowledgement: `a_takeover_of_a_driver_with_nothing_to_publish_starts_on_the_acknowledgement_its_closeout_writes`,
  `a_successors_claim_survives_the_closeout_and_the_stop_of_the_run_it_took_over`,
  `a_takeover_over_a_claim_stating_no_lease_starts_only_on_an_acknowledgement`,
  `a_takeover_replaced_while_it_waits_is_refused_and_the_one_that_replaced_it_starts` and
  `a_withheld_publication_puts_its_branch_on_the_origin_when_nothing_else_has`;
- the board failing: `a_takeover_whose_claim_the_board_refuses_is_refused_before_anything_is_minted`
  and `a_takeover_waits_out_a_board_that_refuses_a_poll_and_the_acknowledgement`; and
  `a_settlement_dispatch_or_claim_that_is_not_one_refuses_the_launch` refuses an
  `acknowledged` that is not one;
- adoption: `an_adoption_after_a_takeover_supersedes_before_it_projects_or_dispatches`,
  and `an_adoption_whose_claim_read_is_not_answered_goes_on_driving`, which replaces entry
  119's journey of an adoption that went on driving past an unanswered read;
- `two_cold_hosts_launching_one_project_at_once_leave_every_draft_alone` and
  `a_claim_of_this_hosts_own_run_refuses_a_launch_naming_adopt_live_or_gone`, which takes
  a gone run of this host over without waiting, as `tests/e2e/bus_config.rs`'s two
  takeovers do. `tests/e2e/rework.rs`'s `a_takeover_before_a_reworks_push_leaves_the_restack_it_owes_unpublished`
  and `tests/smoke/continuation.rs`'s live journey wait on their takeover in the background.

`src/continuation.rs`'s unit tests hold the setting's fallback, the wait's sum over the
displaced claim's own grace, the poll's bounds, the acknowledged claim's shape and its
refusals, a claim's `lease` and a driver's publications and their refusals, and the block
above against the constants, the claim boundary and the README.

## 129. Entry 128's bounds let a takeover start before what the displaced driver settled was on the store — OPEN

**Proposal, for the planner who owns the contract, whose ruling kept the deferred
acknowledgement below: entry 128 promises that a takeover "reads the project again, and
continues and pins from that read — so what the displaced driver settled while it was being
taken over is continued rather than dispatched again". Two of its other rules let the
adopter start before that settlement was on the store, so that read missed it and the
adopter dispatched a published node again. This build keeps the continuation promise and
departs from those two rules as follows. Entry 128's wording is unchanged until this is
ruled on.**

- **The fence lets go of a settled publication only once its settlement has landed.**
  Entry 128 has the driver rewrite `onepipeline.publishing` without a node "once a
  publication has settled". This build drops the node only once a projection carrying the
  node's settlement has landed on the store. Before that, an adopter past its wait that
  found no fence started without the settlement. That was the Windows failure of
  `a_publication_held_past_the_whole_takeover_wait_holds_the_takeover_until_it_has_finished`,
  and `a_takeover_reading_before_a_settled_publication_has_landed_waits_until_it_has`
  drives it.
- **A superseded driver acknowledges only once what it settled has landed.** Entry 128
  first said it acknowledges once nothing of its own is in progress "and that projection
  has landed (waited for at most one interval)"; that wait is now 20 seconds. Read
  literally, a projection held longer than that one wait is acknowledged anyway: the adopter starts on the acknowledgement, reads
  the project without the settlement, and dispatches the node twice.
  `a_settlement_held_past_the_displaced_drivers_wait_holds_the_takeover_until_it_lands`
  is the evidence: it fails on the literal bound with the fence cleared and the takeover
  acknowledged. This build keeps the one bounded wait. Past it, the driver goes on passing,
  saying on standard error that the settlement "has not reached the store" and that it
  acknowledges once it has. It does not clear its fence, acknowledge, retire its write-back
  or close out until a projection carrying the settlement has landed.
- **A superseded driver that owes no acknowledgement still projects a settlement its
  fence holds the adopter for.** Entry 128 first had a driver whose lease had lapsed
  project nothing more, because the adopter "may be writing to the board already"; with no
  lease, the driver that owes none is an adoption whose first read found the takeover. An
  adopter held by that driver's fence has started nothing, so it writes nothing that
  projection could overwrite.
- **A run closing out with a settlement that has not landed leaves its fence naming it.**
  A later takeover then waits for an acknowledgement, as it does for a driver that died
  mid-publication.

Refused projections are untouched: entry 72 still attempts a refused snapshot again only
when the run's graph next changes, and republishing the same snapshot attempts nothing. A
settlement the store refuses is therefore not on the store, and the fence and the
acknowledgement wait for it like any other. If the graph never changes, the takeover waits
until somebody clears the fence, or until the displaced host's own records prove its run
gone. It never starts without the settlement. That remaining case is a follow-up, not part
of this record.

## 130. A reviewer was never answered where they left a comment — OPEN

**Proposal, for the planner who owns the contract: one launch flag and launch-config
key, `--review-reply-graph` / `review_reply_graph`; one reserved persona and history
scope, `review-reply`; one planner-channel op, `decline`, with its compiled operation
`decline-applied`; two journal kinds, `review-reply-posted` and
`review-reply-not-drafted`; one surface kind, `review-reply-pending`; the typed
refusal `channel::Refusal`, carried as an optional `refusal` beside `reason` on a
command's outcome; and a reply step at the end of `onepipeline review`.** Discovery
(entries 122 and 124) brought each comment to its node, and a rework (entry 121)
answered it with commits, but nothing told the reviewer: the user went back to each
thread to say what changed. The rule below is the approved design of
`authoring:pr-feedback-rework` (node `op-review`, which owns it; `ui-relink` and
`aio-adopt` restate it), and this build implements it.

**The pass, extended.** `onepipeline review <RUN>` — its exit codes and its driven and
undriven behaviour unchanged, the readjustment still its first step — gains one step
after discovery: it drafts and posts every **owed** reply. A comment is owed by a
rework replacement that names it in its `onepipeline.rework` and has settled as a
review draft (`done`, its outcome `change-review-draft` or
`change-review-draft-unchecked`), where no marked reply answers its current revision —
and, where an older reply answered an earlier revision, only where the rework's newest
commit is later than the edit, so a rework never answers an edit it did not see. One
drafting runs per replacement, and each reply is posted out of the read the pass has
just made. On a run nothing drives, `review` returns only once every step is done; on
a driven run it returns the driver's receipt within `ONEPIPELINE_REPLY_TIMEOUT_SECONDS`,
`requested` where the driver is still drafting, and the driver finishes after. A
drafting that cannot post — no drafter configured (`unconfigured`), a dispatch that
failed or answered nothing its schema accepted (`failed`), or a result the rules
refuse (`invalid`) — posts nothing, journals `review-reply-not-drafted {node,
comments, ending, detail}` and raises a non-blocking `review-reply-pending` once per
set of owed comments and ending; the next pass drafts it again, and the pass still
exits 0. A post the host refuses is the pass's host failure (exit 1).

**`decline`.** `{op: decline, id, comments: [{id, url}], reason}`, granted to the
planner alone as `rework` is. Applying it **is** posting its replies: one fresh read of
the change request (`review_comments(change, None)`), one drafting of the comments no
`declined` reply answers yet — `## Commits` empty, `## Reason` the op's `reason`
byte-for-byte, `## Worker transcript` the no-transcript sentence — and one POST per
reply labelled `declined`, before the edit commits as `decline-applied {node,
comments, reason, replies: [url]}` (each reply then journalled `review-reply-posted`).
Nothing is written to the plan store, no branch moves and no worker is dispatched. It
is refused, each as a `channel::Refusal`: `comment-not-read` for a comment no read of
the node's lineage journalled; `blank-reason`; `already-answered` naming the reply,
where a rework's reply answers a named comment, or every named comment is declined
already — so the same decline sent again posts nothing; and `decline-not-posted
{node, comments, detail}` where no drafter is configured, the read, the drafting or a
post failed, any reply posted before the failure staying on the host and the same
decline sent again posting only the rest. The two record-side refusals are judged by
the reconciler, so a driven run's outcome carries every one by kind. On a driven run
the driver applies it, and its receipt may be `queued`.

**The reply drafter.** `start --review-reply-graph <path>`, recorded in `launch.json` as
`review_reply_graph` and named in launch-config schema 13 by the same key, runs as the
reserved persona `review-reply` — refused for a node or a step where a plan is read —
composed without node overrides as `pr-author` is, and stamped under the history scope
`review-reply` (the contract's scope list names three). Its task is a fixed preamble,
then `## Change request`, `## Comments` (each comment's id, URL, author, location and
text), `## Commits` (each commit the rework added between the superseded node's
settled head and the replacement's: sha, subject and URL), `## Reason` (the rework's
reason and instruction, byte-for-byte, or the decline's reason) and `## Worker
transcript` (the retained transcript's path where this host's journal holds it, and the
sentence below otherwise). Its result, read from `results[].structured` where
`schema_valid` is true, is `{replies: [{comment, disposition: answered | declined,
body}]}`, held to: every named comment exactly once and no other, every body non-empty
and at most 500 characters, an `answered` body carrying a supplied commit URL, a
`declined` body carrying none, and — for a decline — every reply `declined` and no
commit URL at all.

**Drafting input from the store and the host alone.** By the manager's ruling on this
node, the replacement's `onepipeline.rework` carries one more field, `replaces_head` —
the superseded node's settled head — written with the rest of that record, optional
and read as before where absent; continuation's `continued.rework` carries it with the
rework's `reason` and `instruction`, so a cold host drafts what the original would. The
commits are read off the branch on its origin, fetched into a commit cache under the
run, so no checkout anybody works in moves; a record written before the field carries
none, and `## Commits` then holds what the store can show — the replacement's settled
head alone. The checkpoint advances to version 13 with its golden, because a version-12
fold would drop those three fields.

**Posting and recovery.** Each reply is one `reply_to_comment` with key
`sha256(<lineage root>:<comment id>:<revision>)`, label `declined` for a declined one,
and `verified_absent: true`: the read that decided it was owed has just shown no reply
carrying that key, so a reply is one POST and no plan-store write. No reply state is
kept anywhere but the host: a host lost before the post leaves the comment owed, and
one lost after the host took it leaves a marked reply the next read sees. No thread is
ever resolved. Two hosts posting the same key at the same instant are the accepted
limit, by the manager's ruling.

**The typed refusal, by the manager's ruling.** `channel::Refusal` is public and
`#[non_exhaustive]`, tagged `kind`; `CommandResult` gains the optional `refusal`
(omitted when absent, so every outcome written before reads unchanged), its `reason`
the refusal's text; `edit-rejected` carries the same optional `refusal`; and the error
behind it is the new `Error::Rejected`, which exits as `Refused` does.

**Views.** `status` and `results` name, beside an answered comment, the rework whose
provenance names it and the short sha of each commit its reply links; `results --json`
rises to schema version 2 for the two optional fields (`rework`, `commits`), omitted
where empty.

**What breaks, for an exhaustive Rust caller.** `cli::StartArgs::review_reply_graph`,
`filter::LaunchConfig::review_reply_graph` and `ledger::LaunchRecord::review_reply_graph`
are new fields; `agents::Scope::ReviewReply` and `agents::Launched::ReviewReply` new
variants, and `Scope::ALL` four long; `channel::Command::Decline` and
`channel::layout::Op::Decline` new variants; `CommandResult::refusal` a new field;
`event::PipelineKind` two new variants. `Error` is `#[non_exhaustive]` already.

**Test seams.** Debug binaries stop at three more `ONEPIPELINE_REVIEW_FAILPOINT` stages
(entry 122's seam): `after-reply-post`, after the host took a rework's reply and before
`review-reply-posted` is journalled; `after-decline-post`, after a decline's replies
were posted and before `decline-applied` is journalled; and `after-edit-rejected`, after
a driven reconciler journalled an envelope's `edit-rejected` records and before it
answered the envelope. Release binaries ignore them; none is a public interface or a
launch setting.

```json
{
  "verb": "review",
  "launch": {
    "flag": "--review-reply-graph",
    "config_key": "review_reply_graph",
    "launch_record_key": "review_reply_graph",
    "config_schema_version": 13
  },
  "persona": "review-reply",
  "history_scope": "review-reply",
  "op": {
    "op": "decline",
    "id": "reader-rework-1",
    "comments": [{"id": "IC_kwABzgAAAfU", "url": "https://github.com/owner/service/pull/4#issuecomment-501"}],
    "reason": "Out of scope for this change: the cache is tracked in #42."
  },
  "operation_kinds": ["decline-applied"],
  "decline_applied": {
    "node": "reader-rework-1",
    "comments": [{"id": "IC_kwABzgAAAfU", "url": "https://github.com/owner/service/pull/4#issuecomment-501"}],
    "reason": "Out of scope for this change: the cache is tracked in #42.",
    "replies": ["https://github.com/owner/service/pull/4#issuecomment-9001"]
  },
  "event_kinds": ["review-reply-posted", "review-reply-not-drafted"],
  "records": {
    "review-reply-posted": {
      "node": "reader-rework-1",
      "comment": "PRRC_kwABzgAAAlk",
      "disposition": "answered",
      "url": "https://github.com/owner/service/pull/4#discussion_r9002",
      "commits": ["1f2e3d4c5b6a79881726354453627180918a7b6c"]
    },
    "review-reply-not-drafted": {
      "node": "reader-rework-1",
      "comments": ["PRRC_kwABzgAAAlk"],
      "ending": "invalid",
      "detail": "comment PRRC_kwABzgAAAlk has no reply"
    }
  },
  "dispositions": ["answered", "declined"],
  "endings": ["unconfigured", "failed", "invalid"],
  "surface_kind": "review-reply-pending",
  "refusals": [
    {"kind": "comment-not-read", "node": "reader-rework-1", "comment": "IC_kwABzgAAAfU"},
    {"kind": "blank-reason", "node": "reader-rework-1"},
    {"kind": "already-answered", "node": "reader-rework-1", "comment": "IC_kwABzgAAAfU", "url": "https://github.com/owner/service/pull/4#issuecomment-9001"},
    {"kind": "decline-not-posted", "node": "reader-rework-1", "comments": ["IC_kwABzgAAAfU"], "detail": "the reply drafting settled without succeeding"}
  ],
  "command_result_refusal_field": "refusal",
  "task_sections": ["## Change request", "## Comments", "## Commits", "## Reason", "## Worker transcript"],
  "no_transcript": "No worker transcript is available on this host; draft from the sections above.",
  "result": {
    "replies": [
      {"comment": "PRRC_kwABzgAAAlk", "disposition": "answered", "body": "Retried instead: https://github.com/owner/service/commit/1f2e3d4c5b6a79881726354453627180918a7b6c"},
      {"comment": "IC_kwABzgAAAfU", "disposition": "declined", "body": "Left as it is: the cache is tracked in #42."}
    ]
  },
  "body_limit": 500,
  "declined_label": "declined",
  "key": "sha256(<lineage root>:<comment id>:<revision>)",
  "verified_absent": true,
  "rework_metadata": {
    "replaces": "reader",
    "reason": "the reviewer asked for a retry instead of a cache",
    "instruction": "remove the read-through cache and retry a failed read",
    "comments": [{"id": "PRRC_kwABzgAAAlk", "url": "https://github.com/owner/service/pull/4#discussion_r601"}],
    "replaces_head": "0a1b2c3d4e5f60718293a4b5c6d7e8f901a2b3c4"
  },
  "continued_rework_added": ["reason", "instruction", "replaces_head"],
  "store_review_keys": [],
  "results_schema_version": 2,
  "results_golden": "tests/golden/review-results-v2.json",
  "checkpoint_schema_version": 17,
  "test_seams": ["after-reply-post", "after-decline-post", "after-edit-rejected"],
  "bundle_versions": {"events": "1.7.0", "planner_channel": "1.5.0"}
}
```

Merging `main`, whose scratch reclamation (entry 127) and claim lease (entry 128) took
that number and the events bundles `1.5.0` and `1.6.0` first, moved this record from 127
to 129 and its events bundle from `1.5.0` to `1.7.0`: the next free entry and the
bundle's next minor. A later merge of `main`, whose takeover settlement record took 129
first, moved it to 130. The planner-channel bundle, which neither raised, stays `1.5.0`.
The engine's reading of turn content through transcript references, which keeps a
node's last activity in the checkpoint as the `transcript` reference it recorded, moved
the checkpoint to version 14 with its golden; the block pins the version this build
reads, so it moved from 13 to 14 with it.

**What this build does.** `tests/e2e/review_reply.rs` drives every rule through the
compiled binary and the real linked `onevcs` over real git, with GitHub at `onevcs`'s
`ONEVCS_GH` seam: `fake-gh` answers each reply POST — a thread's `replies` route, or the
conversation's `issues/<n>/comments` with its `Re:` line — through `onevcs-testing`'s
remote double, whose ledger and state the journeys read back, and the reply drafter is
the `oneagentgraph` double answering a `review-reply` dispatch from its task or a
scripted result held to the graph's own schema. The journeys:
`a_rework_s_replies_are_drafted_once_and_posted_one_post_each_in_their_threads` (one
drafting, each section of its task, a thread reply and a linked conversation reply,
each key, `review-reply-posted`, the ledger's one POST each with no read between, no
store write, no thread resolved, nothing posted again);
`a_decline_posts_one_declined_reply_and_is_the_whole_of_its_record_on_every_host` (its
task, its one reply labelled `declined`, posted before `decline-applied`, no worker,
branch or store write, `already-answered` on the identical decline, and `declined` on a
cold host); `every_decline_refusal_reaches_the_outcome_by_kind_and_posts_nothing_it_should_not`
(on a driven run, every refusal kind read off the outcome document — an unread comment,
a blank reason, a failed drafting and each invalid result, a second post refused and
the resend posting only the rest, and every comment already declined);
`a_decline_with_no_reply_drafter_is_refused_and_posts_nothing`;
`a_rework_s_drafting_that_fails_or_answers_against_the_rules_posts_nothing_until_it_drafts`
(each invalid result and a failed drafting, journalled, surfaced once per ending, and
posted once drafting succeeds); `with_no_reply_drafter_a_rework_s_replies_stay_owed_and_surfaced`;
`an_edit_after_its_reply_is_pending_again_and_a_rework_naming_it_answers_the_new_revision`;
`a_cold_host_reworks_a_stack_on_its_existing_branch_and_change_request_and_replies`;
the three lost-host journeys, `a_host_lost_after_the_rework_settled_leaves_its_replies_to_the_next_host`,
`a_host_lost_after_the_host_took_a_reply_leaves_nothing_to_post_again` and
`a_host_lost_after_a_decline_posted_leaves_the_decline_answered_on_the_next_host`, the
last two stopped at the seams above; `a_driven_review_still_drafting_at_the_reply_timeout_returns_requested_and_posts_after`;
and `both_views_on_both_hosts_name_the_rework_and_commits_that_answered_and_the_decline`;
`the_launch_config_names_the_reply_drafter_the_flag_overrides_it_and_a_blank_names_none`;
`a_drafter_answer_its_schema_refuses_is_never_read_and_the_one_after_it_is`;
`a_rework_s_reply_the_host_refuses_is_posted_by_the_next_pass_and_the_one_it_took_is_not_again`;
`a_stored_rework_record_naming_no_superseded_head_drafts_from_the_replacement_s_head_alone`;
`a_decline_whose_read_of_the_change_request_fails_posts_nothing_and_posts_once_it_reads`;
`a_decline_of_a_comment_a_rework_answered_is_refused_already_answered_and_posts_nothing`;
`a_decline_whose_drafting_cannot_start_or_be_given_a_directory_posts_once_it_can`;
`a_rework_whose_commits_cannot_be_read_surfaces_its_replies_and_posts_once_they_can`;
`a_decline_the_plan_refuses_names_why_and_posts_nothing`;
`a_rework_s_drafter_may_decline_one_comment_while_it_answers_another`;
and `a_typed_refusal_a_lost_driver_never_answered_is_answered_from_the_journal_by_kind`,
stopped at `after-edit-rejected`. `tests/e2e/agents.rs`'s `a_reply_drafting_is_its_own_scope_in_history_and_takes_none_of_the_node_s_sets`
runs the drafter through the real `oneagentgraph` and reads its history scope.
`tests/e2e/plan.rs` holds the reserved persona's refusal. `src/reply.rs` holds the
task, the rules and the commit links over its own types, and `tests/contract.rs`'s
`the_review_reply_surface_is_what_the_divergence_record_names` holds the block above
against the public types, the registered documents and both bundles.
`tests/e2e/review_round.rs`'s
`the_busy_review_round_ends_answered_and_true_and_records_what_it_spent` runs the busy
round `review-round-github-quota` states and records its telemetry, which
`scripts/review-round-quota-budget.sh` charges for that budget in the root `budgets.yaml`.
Every call the scripted store received is charged or is its session's handshake or close:
the driver's own writes of its claim and of entry 128's `onepipeline.publishing` fence,
which no projection record names, are charged as `driver-metadata-set`, and a store call of
any other kind fails the round. It also holds that the round makes no board write the store answers as changing nothing,
that each reworked node's item is written its Queued claim, start, dispatch and settlement
once each, and that no restack's or readjustment's open reads the base's branch rules.
The live tier's `tests/smoke/review.rs`,
`review_comments_found_on_one_host_are_reworked_and_declined_on_a_cold_one_from_the_store`,
drives the same rework and decline against real pull-request comments on the scratch
repository, its plan on a local Markdown store every host shares, its drafter the real `oneagentgraph` over the paid-turn stand-in,
which answers a drafting's turn from its task as the graph double does.

## 131. A plan read without a private source's answer was dispatched as if that source held nothing — OPEN

**Proposal, for the planner who owns the contract: a sixth hold reason, `source`; one
surface kind, `source-wait`; and one pacing variable, `ONEPIPELINE_SOURCE_POLL_SECONDS`.**
The planner ruled the behaviour over the planner channel while this build adopted
`onetaskgraph`'s partial dependency read — hold each affected node, re-read it on every
later pass, release it the pass the source answers with no relaunch, re-surface it on the
held-wait cadence naming the source, the nodes and what the reader lacks, and have
`plan check` say the same; neither refuse the whole load nor dispatch past a possible
prerequisite. The contract's hold list and kind lists do not name it yet, which is this
entry.

The store's dependency read now answers, by default, every edge the sources that could
answer hold, and names in `unanswered` each source declared private it could not ask what
that source records of the task — a credential absent or refused, a source unreachable or
rate-limited. A private task records the public tasks that depend on it on its own side,
so a reader without that source's credential cannot tell whether a node has a prerequisite
there. Before this entry the engine asked for a complete read, so one such source refused
the launch of every plan beside it.

What this build does is the block below, and the block is the source.

**The read.** `taskgraph` asks each task's edges with `Completeness::NamingUnasked`; a
failure in `errors` is still refused as a partial answer, and each entry of `unanswered` is
kept beside the node it was reported for, structured rather than as text. The plan loads.
Since `onetaskgraph` 0.12.0 a task's read consults only its own source and, per recorded
edge, the source that edge names — an opaque edge's designator resolved to whichever
configured source that tracker is — and asks a private source what it records of the task
only for a copy that does not carry `onetaskgraph.edges_on_record`; so a node is held only on
the sources its own read reported, and a plan whose records name no private item holds
nothing and asks no private source anything.

**The hold.** `start` journals, after `run-started`, one `node-held` per such node carrying
a `source` entry, and says on stderr, per source, the source, why it did not answer, the
nodes it holds and when it is read again; `plan check` says the same on stderr and keeps its
stdout and exit code. Each `unanswered[]` element keeps `source` and `reason` and carries
`cause` — `rate-limited`, `auth`, `unavailable` (unreachable, or refused for any reason no
wait or credential is known to fix), or `unconfigured` (an opaque edge's designator no
configured source resolves, named in `source` by that designator) — and, only where the
provider gave a reset, `retry_at_ms`: the epoch milliseconds the reset falls at, the read's
instant plus its `retry_after_seconds`. A `node-held` written before these fields carries
neither, and reads and renders exactly as it did. An element naming a `cause` this build has
no word for is not read.

**The schedule is per source, not per node.** The driver seeds the holds from the record —
no driver repeats the launch's read — and keeps each node out of `start_ready` as it does a
release hold. A source whose hold records `retry_at_ms` is read again one second after it,
whichever driver journalled it, an adopting one included. Any other is read again after a
backoff that starts at `ONEPIPELINE_SOURCE_POLL_SECONDS` — sixty seconds where it is unset or
is not a positive whole number of seconds — doubles after each re-read that source still does
not answer, stops doubling at thirty intervals, and returns to one interval once it answers;
a driver taking such a hold up — the launch's own, or an adopting one — reads it again one
interval later, and the backoff doubles from the re-reads that follow, so a source that never
answers is re-read 1, 2, 4, 8 and 16 intervals apart and then every 30. No source is read on
a fixed interval. A pass re-reads, in node-id order and off the loop's
thread, every held node one of whose sources is due and none of whose sources still waits out
a provider's reset, through the store configured from the launch directory, and stops asking a
source the moment it refuses again: a node held on it not yet read keeps its hold, restated
with that refusal, so one pass costs a source that still cannot answer one store operation
however many nodes it holds. A node's read asks every source it is held on, because the store
cannot leave one source out of a dependency read: a source waiting out a reset is asked by no
pass before that reset plus one second, a source due whose every node waits on such a reset is
next read with it, at that reset plus one second, and sources held only by backoff fall due
on their own schedules, independently of each other; the block's `reread_passes` are three
such passes, each driven through the schedule. A node held only for a `missing`
prerequisite is read once an interval. A re-read that asks every source and resolves no
prerequisite the run's graph does not already give the node clears the hold. One that resolves
such a prerequisite keeps the node held with it in `missing`, because starting the node then
would start it before that prerequisite; an edit giving the node the edge — a `reparent` — is
what the next read clears it on. A read the store fails outright leaves the holds as they are
and puts each source it set out to ask on its next backoff. A node that leaves the waiting
statuses holds nothing. Nothing times a hold out, and a run whose remaining nodes are held this
way is neither terminal nor `awaiting-planner`.

**The surface.** A held node raises `source-wait`, non-blocking, source proposal,
workstream the node, on the cadence `release-wait` uses, naming the source, its cause and
reason or the missing prerequisite, when it is read again — the reset as a UTC time where the
provider gave one, otherwise the backoff's next wait in seconds — what else would clear it,
chosen by `cause` (a credential for `auth`, reachability for `unavailable`, configuring the
tracker for `unconfigured`, and nothing for `rate-limited`, which is waited out), and that
nothing times it out. `status` renders the hold on the node's line, naming the reset, or the
backoff's next read as a UTC time and the wait it ends.

**The schedule beside the record — telemetry, not a field of it.** A backoff's next read is
not in the journal: `retry_at_ms` is a provider's reset alone, and a pass that changes no hold
journals nothing. So the driver keeps each held source's schedule in the run directory's
`source-schedule.json`, beside `writeback-wait.json`, rewritten whole — staged and renamed —
whenever it changes: `{"schema_version": 1, "sources": {"<source>": {"next_read_ms",
"backoffs", "wait_seconds"}}}`, `wait_seconds` `null` where a reset decided the read. Views
read it for a held source with no reset; where it is absent — a run no driver of this build
scheduled — unreadable, or of another schema, they say the backoff's first interval and cap
instead. The hold record above, and what the read API reads of it, are unchanged by it.
*Recorded on the ruling of the manager of this run's `engine` node.*

Driven end to end by `tests/e2e/store.rs` against local Markdown plans and a private
`scripted-source`: a plan whose records name no private item launches holding nothing while
that source is configured and rate limited, and the source is asked nothing; a task with an
opaque edge into it is held on it alone with `cause` and `retry_at_ms`, read again only after
the reset and then on the backoff, and released once it answers; three nodes held on one
source cost it one operation a pass; two sources on different schedules are each read on
their own; an adopted run honours a journalled reset; a journal written before these fields
reads unchanged; and authentication and prerequisite holds behave as above.
`unanswered::tests` holds the block below against the types.

```json
{
  "hold": {
    "kind": "source",
    "unanswered": [{"source": "vault", "reason": "authentication for this source failed: VAULT_TOKEN is missing or empty", "cause": "auth"}]
  },
  "hold_with_reset": {
    "kind": "source",
    "unanswered": [{"source": "vault", "reason": "rate limited, retry after 1800s", "cause": "rate-limited", "retry_at_ms": 1777895400000}]
  },
  "hold_unconfigured": {
    "kind": "source",
    "unanswered": [{"source": "alias/vault-tracker-alias", "reason": "not configured on this host", "cause": "unconfigured"}]
  },
  "hold_with_missing": {
    "kind": "source",
    "unanswered": [],
    "missing": ["review"]
  },
  "hold_before_cause": {
    "kind": "source",
    "unanswered": [{"source": "vault", "reason": "authentication for this source failed: VAULT_TOKEN is missing or empty"}]
  },
  "causes": ["rate-limited", "auth", "unavailable", "unconfigured"],
  "surface_kind": "source-wait",
  "surface": {"blocking": false, "source": "proposal", "workstream": "the held node"},
  "poll_env": "ONEPIPELINE_SOURCE_POLL_SECONDS",
  "default_poll_seconds": 60,
  "backoff_cap_intervals": 30,
  "after_reset_ms": 1000,
  "surface_cadence_env": "ONEPIPELINE_RELEASE_SURFACE_SECONDS",
  "reread_passes": [
    {"held": {"joint": ["archive", "vault"]}, "due": ["archive"], "awaiting_reset": [],
     "asks": ["archive"], "asked": ["joint"], "read_at_reset": []},
    {"held": {"joint": ["archive", "vault"]}, "due": ["archive"], "awaiting_reset": ["vault"],
     "asks": [], "asked": [], "read_at_reset": ["archive"]},
    {"held": {"alpha": ["archive"], "joint": ["archive", "vault"]}, "due": ["archive"], "awaiting_reset": ["vault"],
     "asks": ["archive"], "asked": ["alpha"], "read_at_reset": []}
  ]
}
```

## 132. The issues a landing closed stayed open work on every board the store configures — OPEN

**Proposal, for the planner who owns the contract: one narrowing of "onepipeline writes no
ticket itself", and one record kind, `landing-closures`.** The "Status writes back" text of
`docs/contract.md` — and entries 50 and 73 beside it — says the engine writes no ticket: the
tickets a node's `delivers` names move by the store's own relation. That still holds. What
this adds is narrower: the engine hands the plan store the GitHub issues a landing *reports
closed*, and the **store** decides which items of which of its configured sources those
issues move to `done`. A follow-up ticket whose issue the stack's own landing closed no longer
reads as open work on the board a person chooses work from, and no recurring scan of a whole
board spends shared GitHub allowance rediscovering closures the stack performed itself.

What this build does is the block below, and the block is the source.

**No setting.** The engine gains no option, no launch-record field and no flag for this, and
an adoption replays nothing new. The store configuration is the one the write-back already
loads for every other store read of the run — `Store::at` over the launch record's directory,
with every source it declares. The store asks each configured source able to hold an item for
a GitHub issue and sends every other source — a `local-md` folder, a Linear workspace — no
request, listing it `unsupported`.

**When, while a run relays a landing.** Once per landing commit: the first relayed `onevcs`
`merge-completed` or `change-merged` labelled for one of the run's nodes whose `closes` is
non-empty — the `change-merged` and `merge-completed` of one change request are one landing,
told apart by nothing but read as one by their commit. And once for each landing the engine's
own landing verbs perform: `publish-branch`, `repo-recover`, and `integrate`, whose linked
`onevcs` integrate train reports as `closes` the closing lines its squash carries — one per
branch the train lands. An event whose `closes` is missing or `[]` causes nothing, so a
landing that closes no issue costs no request at all.

**When, catching up a landing the run missed.** On a driver's first pass — after
`driver-adopted` and the adoption-time standings read, `readjust::run` — and whenever the run
meets a landing recorded for one of its nodes since that node settled — a `node-landed` a
readjustment journals, or a landing event on a settled node's session stream, which the
per-pass session read `release::Watch::relay_releases` reads — for a settled draft whose change
has not landed, whether or not its repository declares a release target, relaying nothing of a
repository that releases nothing — the driver reads, for every
node of the run with a recorded landing, that node's own `onevcs` session stream, and hands
over each landing commit whose `merge-completed` or `change-merged` carries a non-empty
`closes` and which no `landing-closures` record of the run's journal names yet. It reads only
the run's own sessions and journal: never a board, never another run. A landing no event of
the node's session carries with `closes` — an operator `settle` naming a landing, an event an
older `onevcs` wrote — causes nothing.

**What.** One `onetaskgraph_core::Engine::complete_issues(closes, &[], false)` call per
landing, naming no source, the landing's `closes` parsed as `IssueRef`s; the store decides per
source and issue what to write — `updated`, `unchanged`, `skipped` for an issue closed as not
planned or duplicate, `absent`, `failed` — and lists the sources it sent nothing `unsupported`.
In a run, the call is made on the write-back's own closure thread, off the reconcile loop and
best effort like every write-back: a transient failure is asked again on the worker's existing
retry schedule; a refusal, or an answer the store says failed — an item `failed`, or a ticket
an `updated` item delivers that the store could not keep in step, which that item's `delivered`
carries verbatim —
is the record's `failed` outcome and a **non-blocking** planner surface; none of it changes a
node's settlement, an edit ruling or a scheduling decision. `publish-branch`, `repo-recover`
and `integrate` load the store configuration from the directory they run in, as `Store::at`
does for a launch directory, make the call before they exit and print what the store answered
on standard error; a directory whose configuration declares no source is asked nothing, and
the verb says so. Neither changes the verb's exit status.

**The record.** One journal record per landing, kind `landing-closures`, written once the call
has finished — projected, or failed for good — in the shape below: `node` is `null` for a
landing a landing verb made outside a run, `items` and `unsupported` are the store's own,
verbatim, and `class` and `reason` are `null` unless `outcome` is `failed`. A run writes it to
its own journal; a landing verb to the landing's journal and every associated run's. It is
declared once in the event vocabulary, beside `node-settled`. A run whose every node has
settled waits for its closures still owed up to thirty seconds past the projection's close-out
window, since a board paces its writes and nothing adopts a finished run again; a run stopped
before then gets the projection's window. A landing whose call never finished — the driver
stopped while it was being asked again — has no record, so the next adoption makes the call. A
delivered ticket failing for now is asked again like any transient failure, but the store
re-evaluates delivered tickets only as it writes their deliverer, so a retry reads that item
back `unchanged` and says nothing of the ticket: where it finishes with nothing failed, the
record kept is the attempt that carried the ticket's failure.

Driven end to end by `tests/e2e/closures.rs`: a run on a real `local-direct` landing over two
loopback boards, a `local-md` source and a Linear source; a change request's
`change-merged`/`merge-completed` pair; a landing that closes nothing; catch-up after `stop` and
`adopt`, after a readjustment and after a late landing on a settled node's session stream while
the driver runs, and after a call the stopped driver never finished; a permanent
and a transient refusal; and `publish-branch`, `repo-recover` and `integrate` from a directory
declaring the board and from one declaring nothing. `tests/contract.rs` holds the block's
`record` and `failed` to the vocabulary's declaration of `landing-closures`, and the events
bundle `schemas/events.json` publishes at the next minor, `1.8.0`, which adds that one
document: a stream this build writes is one an earlier reader reads, less the new kind.

```json
{
  "kind": "landing-closures",
  "event_kinds": ["landing-closures"],
  "record": {
    "node": "service",
    "commit": "0123456789abcdef0123456789abcdef01234567",
    "closes": ["owner/service#7", "owner/service#8"],
    "outcome": "projected",
    "items": [
      {"issue": "owner/service#7", "source": "board", "task": "board:ISSUE-7", "from": "Todo", "to": {"category": "done", "name": "Done"}, "action": "updated"},
      {"issue": "owner/service#8", "source": "board", "task": "board:ISSUE-8", "from": "Todo", "to": null, "action": "skipped", "reason": "closed as not planned"}
    ],
    "unsupported": ["plans", "linear"],
    "class": null,
    "reason": null
  },
  "failed": {
    "node": null,
    "commit": "0123456789abcdef0123456789abcdef01234567",
    "closes": ["owner/service#7"],
    "outcome": "failed",
    "items": [],
    "unsupported": [],
    "class": "refused",
    "reason": "the source refused the write"
  },
  "bundle_versions": {"events": "1.8.0"}
}
```

## 133. A manager's note waited for the live turn to end, could not be bounded, and could not be taken back — OPEN

**Proposal, for the planner who owns the contract: three `deliver` values, an optional
`delivery_timeout_seconds`, a `withdraw-note` op, and a `turn` on a delivered note.** The
plan node `op-interrupting-notes` (ai-orchestrator#1902, #1622, #1834 and onepipeline#512)
states the surface as its task. The authority is `Command` in `src/channel.rs`, and the
block below is reconciled with it by `tests/contract.rs`'s
`the_interrupting_note_surface_is_what_entry_133_names`.

**What was wrong.** A correction a manager sent reached the worker or supervisor only once
the turn it was in ended, which can be hours. Nothing bounded that wait, and a note made
obsolete by a later decision could not be taken back before anyone read it. The record said
which party took a note, but not whether its turn was interrupted or only reached at its end.

**The rule this build applies.**

1. **`deliver` is `live` (the default), `turn-end` or `next`.** `live` offers the note with
   onejudge's `Delivery::Interrupt`: the addressed party's live turn is interrupted and its
   replacement opens on the note, or the note waits for the turn's end where that turn
   cannot be interrupted. `turn-end` offers it with `Delivery::TurnEnd` and never
   interrupts. `next` makes no live attempt. `persist` is unchanged, and `next` with
   `persist: false` is still refused.
2. **`delivery_timeout_seconds`** is optional, with no default; absent, a note waits for as
   long as the dispatch runs. It is refused at the envelope when it is `0` or beside
   `deliver: next`, and every other value is accepted. A deadline past
   `9999-12-31T23:59:59.999Z` — the latest instant RFC 3339, which `status` writes it in,
   can name — or past what the host's monotonic clock can name waits until the latest such
   instant: still a deadline, shown as the one the wait ends at, never an unbounded wait
   and never a panic. The manager ruled under correlation
   `c-c8c3785c69589b340261d344cb3e5d0f` to keep that surface and drop the 30-day cap this
   build first proposed. The RFC 3339 bound beside the clock's was this build's, and the
   manager agreed it under correlation `c-b0dede45f189ee2daf2990d7ed3dedcf`: a deadline
   written past year 9999 could not be read back, and the run's whole live-delivery reading
   then read as none. It is measured from the offer: a note no turn took by then is withdrawn
   whole (`NoteOffer::wait_until` answers `Expired`), and `persist` decides what follows.
   `true` records it `carried`, with a `reason` naming the deadline, into the node's next
   dispatch; `false` refuses it with an `edit-rejected` naming the deadline. That holds for
   a `live` note whose turn could not be interrupted, or whose redirect was refused, as
   much as for a `turn-end` one. `status` shows a pending note's deadline beside its
   `delivering` state, and `status --json` carries it as the `delivering` reading's
   `deadline`.
3. **A `note-delivered` record, and the note's result in the channel outcome, carry `turn:
   interrupted | turn-end`** exactly where `reached` is `worker` or `supervisor`, mapped
   from onejudge's `Accepted::Interrupted` and `Accepted::AtTurnEnd`. A record or outcome
   written before this has no `turn` and reads and renders as before. The record also
   names the note's 0-based `index` in its envelope beside the `envelope` it already named.
4. **`withdraw-note {envelope, index, reason}`** names the note at command position `index`
   of envelope `envelope`, and is never held behind any note. A blank `reason`, no such
   envelope or note, and a note already answered, already composed into a dispatch, or
   already withdrawn are each refused with an `edit-rejected` naming why, and change
   nothing. A carried note not yet composed into a dispatch is withdrawn: the run commits
   `note-withdrawn {node, envelope, index, reason, from: carried, text}`, the next dispatch
   is composed without it (every other note carried beside it stays in that dispatch's
   `## Planner context`, and replay reaches the same context), and the original envelope
   is answered again with that note's command `refused`, carrying the withdrawal's reason.
   **A later outcome for an envelope id supersedes an earlier one**: `outcome_of` reads the
   latest. A live note no turn has taken is withdrawn too, with `from: live`: one offered
   to its conversation through the offer's `NoteWithdrawer` (`oneagentgraph` 0.7.0), which
   succeeds exactly when no turn took it, while the delivery's wait on it answers
   `Withdrawn`; one queued behind an earlier note to the same node is never offered; and one
   whose envelope is held unjudged behind another is skipped when that envelope is judged.
   It is recorded once, by that `edit-committed`, and its envelope is answered with its
   command `refused`, carrying the withdrawal's reason. A live note a turn already took is
   refused naming its disposition, and its outcome is left as it was. A conversation has no
   undo, so a live note its withdrawer took back stays withdrawn when a later command of the
   same envelope refuses as it is delivered: its `note-withdrawn` is still committed once,
   and that envelope is answered applied in part — the withdrawal `applied`, the refusing
   command `refused`, every other command `validated`. **Ruled.** This was put to the
   manager as option A of question `c-1090d325ced7472d94d454f1673b7b9b`, and re-asked as
   `c-4f1358d1b14d36dd70b4c03e8c5f2c52` and `c-cbd47d568d8dd7c56b15aa135b142192`; all
   three timed out unanswered, and none was taken as approval. The manager approved it under
   correlation `c-41dfb3e80a73b07b16c16c2083ff9868` ("approve-A"), including the crash
   recovery — a driver that dies before answering such an envelope leaves the next driver
   to commit the kept withdrawal exactly once, never offering the note again meanwhile —
   and the optional `course` field on the engine's internal write-ahead file, omitted where
   the envelope delivered. The manager also directed that the reproduction and crash-seam
   journeys be kept, and that the rule be stated in `docs/contract.md`, where it now stands
   in the planner channel's envelope rules. It adds no op, field, verdict or record kind.
   The alternatives were (B) staying all-or-nothing, with the note answered by a
   placeholder reason and no record, and (C) refusing such envelopes at validation.

**On Windows a `live` note never interrupts.** onejudge 0.20.0 opens no out-of-band
control for a turn off unix, so no turn there can be interrupted whatever its harness
offers. A `live` note to a running turn there waits for the turn's end, which is rule 1's
fallback. It is recorded with `turn: turn-end` in the journal and in the note's channel
outcome, and a deadline bounds the wait as rule 2 says. `tests/note`'s
`a_live_note_to_a_held_worker_turn_with_no_lever_reaches_it_at_its_end` and
`a_live_note_to_a_held_judge_turn_with_no_lever_reaches_the_supervisor_at_its_end` hold
that on Windows with a harness that serves control. On other platforms they use a
harness that offers none. The journeys that interrupt a turn are unix-only.

**The record's `text`, ruled.** The manager approved the record's `text` under correlation
`c-6e20576dba29b78e543c876cbb9a85c8`: replay takes a withdrawn note's text off the node it
was carried onto, and nothing else; a `from: live` withdrawal takes nothing off any node. Beside it the record carries `alike_after` — omitted
where it is `0` — counting the notes still owed to the node, carried after this one, that
read the same — the same entry as the planner context writes them, so two texts differing
only where a blank line is written as a line holding a space count as alike — so replay takes out exactly this one of several identical entries, counted
back from the latest — approved under correlation `c-a8f7631e42a3be052eee59da9fdc9a9f`,
and held by `tests/e2e/store.rs`'s
`a_withdrawn_carried_note_leaves_its_twin_after_the_note_between_live_and_after_replay`,
which carries A, B, A, withdraws the first A, and reads B then A on the board and in the
next dispatch, live and after an adopting driver replays the journal. Inside a carried entry a blank line is written as a line holding one
space, so no entry holds the separator and the context always splits into its notes.

**Carried notes accumulate, ruled.** Before this entry each note carried to a node replaced
the one before it as the node's planner context, so a second carried note dropped the first
from the next dispatch's `## Planner context` and from the store's `onepipeline.context`.
The manager ruled under correlation `c-58311ba08bfab18210df2fcd2dd40dab` that this was a
bug: every carried note is now composed into the next dispatch's planner context, and
projected into `onepipeline.context`, in carry order, one paragraph each, and a withdrawal
removes exactly its own. The store journeys that drive repeated `deliver: next` notes read
the latest note as the context's last entry (`tests/e2e/harness.rs`'s `carries_latest`).

**Carried over.** `cancel`'s preemption of a note still being delivered to its node still
answers that note refused and ends the conversation that would have read it, and now also
takes an untaken note back through its `NoteWithdrawer`, so no turn is presented with it. **onepipeline#512**: v0.63.6 already answers a claimed envelope a dead driver left
exactly once. What remained was an envelope with no outcome for as long as a held turn ran;
an interrupt removes most of that, and `delivery_timeout_seconds` bounds the rest.

**Beside it.** onejudge 0.20.0's `agent.note@1` gains an optional `delivery`, defaulted to
the interrupt, which admits every note the 0.8.0 capture admitted; `tests/registry.rs`
tolerates exactly `/properties/delivery` and `/$defs/Delivery` there. `docs/contract.md`'s
marked copy of the bus contract is re-decided against `onemessagebus` 0.9.3, whose envelope,
filter and parser are 0.9.1's. The planner-channel bundle rises to `1.6.0` for the
outcome's `turn` and the `withdraw-note` op; the events bundle does not move, and stays at
the `1.8.0` entry 132 raised it to. Merging `main`, whose landing closures took entry 132
first, moved this record to 133.

```json
{
  "deliver": ["live", "turn-end", "next"],
  "default_deliver": "live",
  "note": {"op": "note", "id": "build", "addressee": "worker", "text": "stop editing src/old.rs", "deliver": "turn-end", "delivery_timeout_seconds": 2},
  "refused_at_the_envelope": [
    {"command": {"op": "note", "id": "build", "addressee": "worker", "text": "stop editing src/old.rs", "delivery_timeout_seconds": 0}, "refused": "`delivery_timeout_seconds` is 0"},
    {"command": {"op": "note", "id": "build", "addressee": "worker", "text": "stop editing src/old.rs", "deliver": "next", "delivery_timeout_seconds": 2}, "refused": "`deliver: next` waits on none"}
  ],
  "accepted_largest": {"op": "note", "id": "build", "addressee": "worker", "text": "stop editing src/old.rs", "deliver": "turn-end", "delivery_timeout_seconds": 18446744073709551615},
  "withdraw_note": {"op": "withdraw-note", "envelope": "3", "index": 0, "reason": "the fixture moved back"},
  "turn": ["interrupted", "turn-end"],
  "delivered": {"kind": "note-delivered", "node": "build", "addressee": "worker", "text": "stop editing src/old.rs", "reached": "worker", "turn": "interrupted", "envelope": 3, "index": 0},
  "delivered_before": {"kind": "note-delivered", "node": "build", "addressee": "worker", "text": "stop editing src/old.rs", "reached": "worker", "envelope": 3},
  "carried_expired": {"kind": "note-delivered", "node": "build", "addressee": "worker", "text": "stop editing src/old.rs", "reached": "carried", "reason": "no turn took it within its `delivery_timeout_seconds: 2`, so it was withdrawn untaken", "envelope": 3, "index": 0},
  "withdrawn": {"kind": "note-withdrawn", "node": "build", "envelope": 3, "index": 0, "reason": "the fixture moved back", "from": "carried", "text": "stop editing src/old.rs"},
  "withdrawn_from": ["live", "carried"],
  "result": {"index": 0, "op": "note", "outcome": "applied", "turn": "interrupted"},
  "result_before": {"index": 0, "op": "note", "outcome": "applied"},
  "delivering": {"envelope": "3", "state": "delivering", "node": "build", "since": "2026-10-19T09:00:00.000Z", "deadline": "2026-10-19T09:00:02.000Z"},
  "note_delivery_tolerance": ["/properties/delivery", "/$defs/Delivery"],
  "bundle_versions": {"events": "1.8.0", "planner_channel": "1.6.0"}
}
```

## 134. A plan's home stayed open work on its board after every node of its run was done — OPEN

**Proposal, for the planner who owns the contract: one further narrowing of "onepipeline writes
no ticket itself", and one record kind, `home-status`.** Entry 132 narrows that sentence of
`docs/contract.md`'s "Status writes back" text to the items the GitHub issues a landing closed
hold, which the store moves. This narrows it exactly as far again: the engine writes **one item
of its own — the run's home project, once, to `done`, through the store**. It still writes no
ticket a `delivers` names and no member project. Nothing in the stack ever marked a plan's home
finished, so the board a product owner reads every plan off kept every finished plan as open
work; written once, when every node of the run is `done`, a plan's card tells the truth at the
moment the plan finishes, for one store call per finished run and none for a run that did not
finish.

What this build does is the block below, and the block is the source.

**No setting.** The engine gains no option, no launch-record field, no flag and no environment
variable for this, and an adoption replays nothing new.

**When.** Once per run, when the run reaches the success ending — every node `done`: the ending
`src/hooks.rs`'s `verdict` calls success and the views print `SETTLED` — at the moment a driver
judges that ending as it closes the run out: the driver that settles the run's last node, and
an adoption that finds the run so ended, after `driver-adopted` and the adoption-time standings
read. A run whose journal already holds a `home-status` record writes nothing more, whatever
endings follow. A run that ends any other way — `ENDED failed`, `ENDED unfinished`, `ENDED
stopped`, a host shutdown — or pauses writes nothing to its home; one later carried to the
success ending — an operator `settle`, a retry that settles — writes it then, as the success
hook fires then.

**What.** One `onetaskgraph_core::Engine::set_project_status(home, StatusCategory::Done)` call,
`home` the run's project as its launch recorded it, through the store configuration the
write-back already loads for the run (`Store::at` over the launch record's directory). The home
only: no member project the home names at `onetaskgraph.members`, and no task. The call is made
on the write-back's closure thread, off the reconcile loop and best effort like every
write-back: a transient failure is asked again on the
closures' retry schedule, within the close-out window a settled run's closures have; a refusal
is recorded `failed` and raised as a **non-blocking** planner surface naming the home and the
store's words; and none of it changes a node's settlement, the run's ending, a hook, an edit
ruling or a scheduling decision. The call is made once the close-out's projection has landed,
so the two never write the run's items at once; a driver whose projection is instead waiting on
a failing store, or inside a wait the store asked for, makes no call, so a store that is failing
holds no run's ending any longer than it did. Neither that driver nor one still asking again
when it lets go leaves a record, so the next driver to close the run out — an adoption — makes
the call.

**The record.** One journal record per run, kind `home-status`, written once the call has
finished — written, or failed for good — in the shape below: `project` is the home's qualified
id, `status` the `ProjectStatusSet.status` the store answered, `null` unless `outcome` is
`written`, and `class` and `reason` are `null` unless `outcome` is `failed`. It is declared once
in the event vocabulary, beside `landing-closures`. `onepipeline results` names it under the
run's hooks: the home, the outcome, and the status it reads as or, when failed, the class and
reason.

Driven end to end by `tests/e2e/closures.rs`: a one-node run from a `local-md` home whose landing
closes a plan home's issue on one of two loopback boards; a two-node run from a board home,
written only once its second node settles, and not at all when that node fails or the run is
stopped — until the failed node is settled `done`; an adoption of a run that settled while the
board could not take the write; and a board refusing the write for good. And by
`tests/e2e/linear_writeback.rs`, for a home on Linear. `tests/contract.rs` holds the block's
`record` and `failed` to the vocabulary's declaration of `home-status`, and the events bundle
`schemas/events.json` publishes at the next minor, `1.9.0`, which adds that one document: a
stream this build writes is one an earlier reader reads, less the new kind.

```json
{
  "kind": "home-status",
  "event_kinds": ["home-status"],
  "record": {
    "project": "plans:ship-the-widget",
    "outcome": "written",
    "status": {"category": "done", "name": "done"},
    "class": null,
    "reason": null
  },
  "failed": {
    "project": "board:PLAN-12",
    "outcome": "failed",
    "status": null,
    "class": "refused",
    "reason": "the source refused the write"
  },
  "bundle_versions": {"events": "1.9.0"}
}
```

## 135. A run named after a private repository named it on every public tracker and branch it wrote to — RESOLVED

**Ruling: every run has a public id — decided by the planner who owns the contract in
ai-orchestrator's node `op-link-linear-store`, whose follow-up flow (`aio-adopt-linear-road`)
reads it.** `docs/contract.md`'s run-reading paragraph and its example now carry `public_id`;
the field name, its derivation and `schemas/run-reading.schema.json`, which declares it
required, are fixed by that ruling.

**What was wrong.** A run id is minted from its plan's name, so a plan titled after a private
repository minted an id carrying that repository's name, and the run wrote it into the driver
claim and publication fence of every plan store it projected onto, the plan's name beside them,
and into the branches it cut — on a public tracker and a public repository as on a private
one. A store whose boundary is switched on refused those writes, so such a run could not report
its work in public at all.

**The rule.** `public_id` is the run id itself where the linked `onevcs`'s public-output check
(`check_public_output`) passes the id as metadata bound for a public destination with the term
scope left out — every private identity registered on the host — and otherwise `run-` followed
by the first 12 lowercase hex digits of the SHA-256 of the run id's UTF-8 bytes. It is decided
once, where the id is minted, and kept in the launch record as `public_id`, beside
`name_withheld` — whether the plan's own name failed the same check — both omitted when empty,
so every record an earlier build wrote reads unchanged. A record holding no public id reads the
same derivation over its id, and the hashed form where the check cannot answer, because a read
must answer and that form names nothing. A launch whose check cannot answer is not refused: its
public id is the hashed form and the plan's name is withheld, neither carrying a word of the
plan's title. The node's task first stated a refusal there; the planner who owns the contract
ruled it out once this build showed it refused every launch on a host holding one private
repository whose committed declaration cannot be read — including plans naming no private
repository, which `publication_boundary` and `lifecycle` journeys run on such a host — and the
hashed form keeps the privacy the refusal protected. The reading's `schema_version` stays `1`,
which the planner who owns the contract ruled when this build proposed `2`. The run-reading
contract is frozen for this run, the field is additive, and the schema closes no object, so a
reader of version 1 keeps reading it, and a bump would break every reader pinned to `1` for no
gain. A consumer that needs `public_id` checks that the field is present rather than branching on
the version.

**Where it is written.** On a plan store whose project's source is not declared
`visibility: private` — the store's own declaration — `onepipeline.driver.run` and
`onepipeline.publishing.run` carry the public id, and `onepipeline.name` carries it where the
plan's name is withheld; the driver reads its own claim and fence back by that name, and a
takeover finds a claimed run of this host by it. A branch rendered for a node whose repository
the linked `onevcs` reports public renders `plan.name` as the public id where the plan's name is
withheld. Every other write is unchanged, and a run whose id and name pass writes exactly what
it wrote before.

**What this build does.** `src/publicid.rs` decides and derives it; `tests/e2e/public_id.rs`
drives every rule above through the compiled binary.


## 136. An envelope carrying a live note went unanswered for as long as its receiver's turn ran — OPEN

**Proposal, for the planner who owns the contract: the Channel paragraph's sentence on what
holds an envelope behind a live note, and the outcome vocabulary it implies, take the rule
entry 108's [*Answered at hand-off*](#answered-at-hand-off--ruled) states.** The manager
ruled that rule on the plan node `op-envelope-outcome`, and this build implements it;
`docs/contract.md`'s own wording is unchanged until the planner rules on it. The rule is
stated where it amends what it amends: entry 108 for the reconciler, the sidecar and
`status`, and entry 64 for the receipt's `notes` key. This entry records what it raised in
the published bundles.

`CommandVerdict` is a public exhaustive enum of the crate and of the published channel
layout, so its new `queued` word is one a reader of the layout before it cannot read: the
planner-channel document's major is raised. The `edit-rejected` record's optional `index`
is additive, so the events bundle's minor is raised.

**Four Rust source-compatibility breaks, ruled.** The public exhaustive enums gain
`CommandVerdict::Queued` and `Delivery::Queued` (`Delivery` is re-exported by `views`).
The public structs gain `Receipt::notes` and `RunReading::inbox`, which also change
struct literals and exhaustive destructuring. The manager accepted all four in this
same breaking change under correlation `c-f1a4f2c43bc78b8cb14a6a962a0b97f3`.
**Additive means wire-additive:** changed wire and disk shapes only add optional fields
or values; the new receipt and inbox fields are omitted when empty. Every other
public-type change is a new type.

```json
{
  "command_verdict": ["applied", "validated", "delivered", "refused", "queued"],
  "bundle_versions": {"events": "1.10.0", "planner_channel": "2.0.0"}
}
```

## 137. Withdrawn project tasks are outside the executable plan — RESOLVED

**Ruling:** The manager of issue #789 approved excluding withdrawn tasks before node ids
are claimed or the first launch projection runs. A store task with status category
`Cancelled` is withdrawn unless its stored `onepipeline.settlement` has status `cancelled`
and its `onepipeline.projected_status` is `cancelled`. This new additive, projection-only,
onepipeline-owned metadata key records the board word projected beside a settlement;
it changes no public type or serialized schema. An engine park records `parked`, so a
person closing that task afterwards withdraws it. A task the engine itself cancelled stays
eligible for continuation. The one residual is a `cancelled` settlement with no recorded
board word, which is kept for compatibility with older projections. Tasks in other status
categories remain eligible. Dependencies from remaining tasks onto excluded tasks refuse
launch, naming both qualified ids and the cancellation status name the store reports.
Excluded tasks receive no queued projection and are never reopened by that launch.

**Proof.** `src/taskgraph.rs` tests the partition and refusal. `tests/e2e/withdrawn.rs`
launches the real binary over a local-md project and checks exclusion, stored status, and
dependency refusal. `tests/e2e/continuation.rs` parks through the engine's real projection,
then proves both continuation of the parked task and exclusion after a person's close.

## 138. Creating write-back copies lost a task's held images — OPEN

**Proposal — implement the manager-approved image-carrying seam below; its addition
to the verbatim contract remains with that contract's planner.**

**Ruling:** The manager's decision for issue #805 adds one optional public `Node` field,
`assets_from`, a qualified onetaskgraph task id (`<source>:<native-id>`). It is
absent by default. An edit may state it on `add` and a `retry` replacement. A node
loaded from a plan never states it: `onepipeline.assets_from` metadata is refused
at load as not a node field, as `task_record` is. `requeue` cannot amend it.

The edit compiler reads the named task's held images through onetaskgraph 0.10.0's
public `Engine::task_assets` read (the otg-task-images release). An unreadable
`assets_from` refuses the edit before it is journalled, naming the qualified id
and the store's reason. Before a creating copy, write-back reads the held images
through that public API and writes them beside the created document through the
shadow local-md store's public write path. It never reads a source plugin's
storage layout. A stored root supplies its own assets from the source its
`task_record` names, with no field. The current head's stated authoring task supplies
images too, taking precedence over the stored root under the same reference name.
A reference neither those tasks nor the root holds still refuses
`asset-not-held`. Nodes carrying no field retain their existing behavior.

`assets_from` takes effect when write-back creates the lineage's item. A retry
onto an existing item keeps what that item holds and adds nothing: the store's
public update path has no asset input. The manager confirmed that limit
(`c-33c7ad95cc704ad5948ee874f15a78ff`) and directed a follow-up for that missing
update-path input, leaving the update/copy work to its separate owner.

A stored root normally already has its board item: a retry updates that one item
in place and retains its held images. There is no ordinary start/reply path that
creates a lineage from an extant stored root. The manager ruled that the real
start/retry journey proves that retention, and a test across the real local-md
read/write/copy seam covers the otherwise unreachable creation branch. Live
`add`, a retry replacement with `assets_from`, an image-free add without it, and
the unreadable-source, missing-image and plan-metadata refusals are exercised
through the compiled binary and its real channel in `tests/e2e/store.rs`.

## 139. A claim's published `lease` described reads and a lapse no driver makes any more — OPEN

**Proposal, for the planner who owns the contract: the events bundle's description of a
claim's `lease` follows entry 128 as it now stands.** Entry 128 no longer has a running
driver read its claim on a timer or end its dispatches when no read confirms it. The
`ClaimLease` document in `schemas/events.json` still described its terms as "how often it
reads its claim, and how long a dispatch its lease ends has to stop before it is killed".
The manager ruled that the published description is a document a consumer reads, so it is
reworded to what the two fields mean now. `interval_seconds` is the host's claim interval,
which paces only a takeover's reads. `cancel_grace_seconds` is the host's cancel grace,
which a run taking the project over waits out before it starts without an acknowledgement.

The shape is unchanged: the same two required positive integers, and the same optional
`lease` on `DriverClaim`. Only the descriptions differ, so the events bundle takes a patch
release.

```json
{
  "bundle_versions": {"events": "1.10.1"}
}
```

## 140. A public task of a private coordinating project was made private by its project — RESOLVED

**Ruling: the store owns task visibility, and the contract is amended on this plan's approved
proposal** (the plan carrying screened generalize-and-export work). `docs/contract.md`'s node
**classification** bullet and the publication boundary's guidance sentence and fenced block now
say what this entry says; no new human approval was asked.

**What was wrong.** The read took a node's classification as the stricter of its task's and its
project's, so a private project made every task in it private. A plan that coordinates private
work and the public task consuming its export needs a private home — its graph names private
work — so its public consumer was refused as "an export consumer must be a public lifecycle
node", and the only plans that loaded were the ones whose board was not private.

**The rule.** A node's classification is its task's own `classification` as the linked store
answers it: onetaskgraph 0.12.1 classifies a task by its own declaration and its own
repositories, never by its project, and keeps a project holding a private task private. The
engine reads that value and adds no second inheritance rule, no classification mode, setting or
metadata key, no refusal for a missing one and no repair that enables one. A task recorded or
copied private stays private — the read does not loosen what the store holds, and a retry
replacement, a requeue amendment and an adopting driver's replay keep the stricter of the
node's classification and what it replaces, as before. The engine's own repository clearance
(`src/boundary.rs`) is unchanged and stays defense in depth: a public task naming a private or
unknown repository is private there whatever the store says. A single-visibility plan reads and
dispatches exactly as before.

**One canonical graph, and public projections that are only views.** The run reads the home
project and its members; a public task's neutral public projection, which the store makes in a
public source when it copies a private plan and records on the home's
`onetaskgraph.public_projections`, is never a member and never read as a node. The engine
writes status to the canonical task, and the store mirrors only that status to the view; the
engine neither restates that map's schema nor copies, sanitizes or writes a view itself.

**The guidance**, `onepipeline boundary guidance [--json]`, is raised to `schema_version` 2. It
keeps its four `steps`, its `producer` requirements — a change outside the edge's
`source_directory` refuses the export, commit subjects and messages are screened with the files,
and the producer's opaque `<host prefix>export/<opaque id>` branch keeps its name — and its
`summary`, and adds `coordination`, saying one private plan's canonical home holds the whole
graph and the export dependency, that visibility is each task's own with no plan-level setting,
that a public task's projection carries no private dependency or backlink, and that screening
stays on; and `example`, a synthetic private `publish: "preserve"` producer and public consumer
joined by an `onepipeline.export_edges` entry naming `from`, `to`, `source_directory` and
`target_directory`, with the consumer's neutral projection. The version is raised because a
reader of version 1 knows neither field.

**The store's 0.12 release, linked.** Its dependency read names, beside a private source it
could not ask, a far end recorded under a tracker this host does not configure; the read does
not refuse it but holds the node on that tracker with `cause` `unconfigured`, named by its
designator, and a later re-read releases it once a configuration layer declares a source as
that tracker. Its five new refusals are named by the write-back in the store's own words.

**Release.** Breaking, the next minor: the public `Node.classification` and
`TaskRecord.source` carry the store's `Classification` and `SourceName`, and the store moved a
minor under them.

**Proof.** `tests/contract.rs`'s
`the_publication_boundary_block_is_the_schema_and_the_guidance_the_binary_prints` holds the
amended block to the binary. `tests/e2e/publication_boundary.rs`'s
`a_private_coordinating_project_runs_its_public_consumer_from_a_screened_export` authors a plan
privately, has the released store CLI route it into a private home with screening on — which
makes the consumer's projection — and checks, launches and settles it through the compiled
binary over real git and `onevcs`, and
`the_guidance_coordinates_one_private_plan_by_each_tasks_own_visibility` reads the guidance as
the host does. `src/taskgraph.rs`'s
`the_boundary_fields_reconcile_with_the_records_they_are_read_from` reads a private project
holding a public and a private task.

## 141. A fast node on an identity that opens no change request could not wait for its release — OPEN

**Proposal, for the planner who owns the contract: add one node status,
`complete-but-held`, and one settlement outcome beside it, `held-for-release`;
state that a `fast` node whose publication opens no change request, and whose
release it adopted early is still out, is held unlanded on its origin until that
release exists and is then re-dispatched and landed; give `node-settled` an optional
`awaiting`; and give `status <RUN> --json` a per-node `nodes` list at run-reading
schema version 3.** The plan this was built on states the shape, and the manager
ruled the merge path's timing (`c-1e3731485a275a94025d526589aa677c`), `awaiting` as
data (`c-d3ab23a843798ad5ee25f02e67ada63f`) and the reading's `nodes` with its
version (`c-70b85c0d5fcfc95e6340da9c0c7b9fae`).

Entry 51's draft is a state of a change request, so a `local-direct` identity —
which squashes a branch onto its base with git alone — had nothing to hold a `fast`
node's temporary pin in, and the loader refused every `consumes` on one. Waiting on a
release and publishing without a change request are independent decisions, so the
refusal is withdrawn: the loader accepts `consumes` on any publication under either
adoption, and plan load and every live edit give one answer by construction.

**The hold.** Where `release::awaiting` answers a release still out at the
publication closeout, and the node's publication — its own `merge_policy`, else its
identity's as `onevcs::rules_check` resolves it, read through
`destination::opens_a_change_request` — opens no change request, the closeout calls
no `onevcs` publish. It closes the session and puts the branch on the identity's
origin through `onevcs::preserve`, and the node settles `complete-but-held` with
`{outcome: "held-for-release", detail, branch, head, remote, awaiting}`. The detail
reads `complete, and held unlanded: awaiting the <target> release of <producer>,
kept on <branch> at <commit> (<pushed|already on origin|no origin>); it lands when
that release arrives`. A preservation `onevcs` refuses settles `failed` under
`infrastructure-failure`; a policy the closeout cannot read publishes with the reason
as before, so `onevcs` decides. The hold is reached only after the dispatch's judge
accepted the work. The identity's merge path does not run at the hold, because the
preserving push carries no gate; it runs once, at landing, over the re-pinned tree.

**The lift mirrors entry 51's exactly.** `complete-but-held` is read everywhere
`complete-but-draft` is, through the one predicate `NodeStatus::awaits_release`: not
settled, no dependent starts, a run holding only these is waiting and fires no hook,
write-back projects it in progress, maintenance keeps its branch, `changes` books its
time to the release wait. When every release it awaits answers released, the engine
journals `release-adopted`, delivers the arrival note and returns the node to the
frontier pinned to its branch; that dispatch's publication carries no reason and the
normal `local-direct` publication lands it. A release of a target it does not await
lifts nothing.

**`awaiting`** is `[{producer, target}]`, one entry per release still awaited in the
order the node's reference rows list them, written on every `complete-but-held`
settlement and every awaiting-release `complete-but-draft` one, and absent from
every other — so an older reader and every existing record are unaffected.
`status <RUN> --json` carries it per node on the new `nodes` list, and a view reads
it rather than the detail prose.

```json
{
  "bundle_versions": {"events": "1.11.0"},
  "run_reading_schema_version": 3,
  "node_statuses": ["complete-but-held"],
  "outcomes": ["held-for-release"],
  "node_settled_fields": ["awaiting"]
}
```

## 142. A driver's cost grew with its run's history, and every member heartbeat was a journal record — OPEN

**Proposal, for the planner who owns the contract: the Merged stream paragraph, the
`PARKED` paragraph and the `watch` verb take the three changes below.** The manager ruled
each on the plan node `op-journal-scaling` (correlations
`c-1d51b107c05330156c86c648645884bf` and `c-3135b48c5c7173b19043b7f00c2ae8ae`), and this
build implements them; `docs/contract.md`'s own wording is unchanged until the planner
rules on it.

1. **Member liveness is kept beside the journal, not in it.** A driver no longer appends a
   `member-heartbeat` to `events.jsonl`. It keeps each in-flight dispatch member's latest
   beat in `<run>/liveness.json` — `{"schema_version": 1, "members": [{"node",
   "graph_run", "member", "last_heartbeat_at"}]}`, one entry per member keyed by the
   first three, written whole and atomically when a beat advances an entry, dropped when
   its dispatch settles (the block after this list is one such document, which
   `heartbeat::tests` reads into the type) — and a reader takes a member's last beat as the later of the
   journal's and the file's, so a run an earlier build journalled reads as it did. Every
   other record a member emits is still journalled.
2. **`PARKED` counts a dispatch member's heartbeat as activity, and an observer's not at
   all.** The paragraph's "its journal has been quiet" reads "its journal and its
   dispatch members' heartbeats have been quiet". An observer's members belong to no
   dispatch: their beats are neither journalled nor kept, so they no longer keep a run
   from reading `PARKED` — **a run with no dispatch in flight and a live observer can now
   read `PARKED` where it read `ACTIVE`.** `OBSERVER DEAD` and `OBSERVER NOT RESTARTED`
   read the launch record and `oneagentgraph`'s own history, as before. A heartbeat no
   longer wakes an armed watch; every other record that woke one still does.
3. **A `watch` given no `--cursor`, and an attached driver's first render, start at the
   byte the run's checkpoint covers** rather than at the journal's first byte: they print
   the records past it — the whole journal of a run with no checkpoint yet — and then
   everything as it arrives. What a watch returns on is unchanged: it still returns at
   once on a planner surface left unread before it armed, its heartbeat and ending lines
   count every unread surface off the channel's own state, it returns only on
   settlements after it armed, and its ending cursor resumes with nothing skipped or
   repeated. A watch given a cursor is unchanged, and so is one given `--all`: it asks
   for every event in the store, so with no cursor it still reads from the journal's
   first byte.

```json
{"schema_version": 1,
 "members": [{"node": "build", "graph_run": "graph-run-1", "member": "worker",
              "last_heartbeat_at": "2026-10-23T12:00:00.000Z"}]}
```

Behind the three, and inside the existing contract: every per-pass, per-append and
per-call reader on the driver's path, `status <run>` and `status --json`, `watch` and
`reply`'s read before it queues resumes from `checkpoint.json` (schema 15, still the one
journal-derived snapshot, still regenerable and safe to delete) and the bytes appended past
it, never from byte 0; a record arriving past the checkpoint that the merge order would
place in front of a covered one is folded after the covered history; and a checkpoint of
another schema is rebuilt by one streaming read. `RunView::open` keeps its whole-store
`events`, and its state is that same fold. Entry 130's block names the checkpoint schema
this build writes, so it reads 15 with it. The plan stated this snapshot's move as 13 to
14; merging `main`, whose transcript references (entry 130's last paragraph) took 14 for
a different document — its seal still over the covered bytes, with no tally — moved this
one to 15 (ruled by the manager, correlation `c-d02b1d64475c6b7ed6664d80d23372a6`), so a version-14 document is one this build refuses and rebuilds like any
other it does not write, rather than one number naming two shapes.

**The publication fence (entry 128) narrows only when it grows or empties.** Entry 128's
driver writes `onepipeline.publishing` again without each node once its publication has
settled and its settlement has landed. A driver of this build, still driving, writes it
only when the nodes under way include one it does not name, or none at all: a fence naming
every publication under way and some that have settled stands until then, and the next
write names exactly what is under way. Such a fence is empty exactly when the exact one
would be, so a takeover starts at the same moment as before. The takeover's waiting line
no longer says the named publications are under way or gives a since-time: it says the
displaced driver's publication fence still names them, set at the time it was written, and
that the run starts once that fence clears or that driver acknowledges. A superseded
driver, and the move to none (still lingering ten seconds first), are unchanged. Why: a
driver whose passes are faster observes each overlapping publication start and settle
separately, and wrote the fence once per settlement, so its store writes grew with how
often it passed. The busy review round's quota budget went over its threshold on that
alone, and is back under it: 157 quota units in each of three runs on this host, against
171 and 171 on `main` at `2f569b5b` (ruled by the manager, correlation
`c-77cf790d4e5ce3690a9c0a640758389c`).

## 143. The bus's derived counts and byte-offset cursors added four files to a run's channel directory — RESOLVED

**Ruled by the planner on the plan node `op-journal-scaling`, and `docs/contract.md` edited to
match.** This build links `onemessagebus` 0.9.4, the newest release `Cargo.toml` permits.
0.9.4's envelope and filter grammar, its parser included, are 0.9.3's unchanged, so the
contract's marked copy of them is re-decided against 0.9.4 with its wording kept. What 0.9.4
changes is how its queues are counted and claimed:
- It keeps a record count beside each numbered queue's log, once that log is counted with a
  record already in it: `replies.jsonl.count` and `commands.jsonl.count`.
- It keeps a byte offset beside each cursor a single reader claims from:
  `replies-cursor.json.offset` and `commands-cursor.json.offset`.

So the contract's list of the layout's files goes from seven to eleven. **The public
`onepipeline::channel::layout::FILES` changes type from `[&str; 7]` to `[&str; 11]`**, a
breaking change to the library's surface. All four files are the core's derived state,
regenerable from its logs as its cursors are.

**A read over a channel written by an earlier build now leaves the two cursor offsets** beside
its cursors. The core writes a cursor's offset whenever a reader claims through it, so a
read-only pass over a channel directory is no longer write-free. Every file the earlier build
wrote is left byte for byte as it was, and each offset written holds the position its cursor
names (`tests/channel_layout.rs`, `tests/e2e/recorded_channel.rs`).

**Ruling:** the planner ruled the 0.9.4 link and these contract edits (correlation
`c-82fe4a181e152433729ebea43a33067d`), and that a read may create the core's derived cursor
files (correlation `c-ac162df8dd377e864a0238c2006a76ee`).

## 144. The live human-item surface names what its task did not — OPEN

**Proposal, for the planner who owns the contract.** The manager ruled on node
`item-runtime` (correlation `c-3012f5f639768f99ac429e40c0f9bb4a`) that `docs/contract.md`'s
Human items section is rewritten to describe the live surface the task specifies, and that
anything this build adds beyond that task is proposed here rather than written there. The
section names some of these because the live surface cannot be described without them;
each is a proposal until ruled.

1. **`human-items watch [--session ID] [--timeout SECONDS]`** is how an owning session's
   watch reads its item events: one `onemessagebus` local-transport queue per owning
   session under `human-items/bus/`, consumer `watch`, the cursor committed after printing,
   exit 5 when nothing was pending. The run-scoped `onepipeline watch` is unchanged; a
   session with no run has no run to watch, which is why this is its own verb.
2. **`human-items config [--json]`** prints the effective configuration and its source
   files — the effective-config read the task asks for, as a verb.
3. **`raise --phase PHASE --context FILE`** is the phase CLI form, and the context is
   `{owner, dedup_key, node?, vars?, approval?, tickets?}`, unknown keys refused; titles and
   bodies are minijinja templates over `vars`, `session`, `run`, `plan` and `node`, an
   undefined variable refusing the raise.
4. **`human_items.approval_adapters: {NAME: {command: [...]}}`** is where the trusted
   commands live, a hook naming one as `approval: {adapter: NAME}`, and a hook selects the
   ticket review as `aggregate: ticket_review`. A hook's `block` is the scope alone; the run,
   node and plan come from the context's owner and node. The phase a completion consults
   is read off the item's `phase:PHASE:` dedup-key prefix.
5. **`task_record.priority`** carries a `kind: human` node's store priority into the run, so
   the item a legacy node raises uses it. Optional and omitted when absent on the wire; a
   Rust literal of `TaskRecord` gains the field.
6. **Item ids are `hi-` and a digest of the dedup key**, and raising an open item's key
   again with new title, body or priority updates it in place under `human-item-raised`.
7. **Actor attribution is read from the environment**: `session:<ONEPIPELINE_LAUNCHER_SESSION>`
   on behalf of `user:<login>`, or `user:<login>` alone. No flag names either.
8. **`ONEPIPELINE_HUMAN_ITEMS_TELEMETRY`** names a file each read appends its cost to —
   mode, records and bytes replayed, runs rederived, index I/O, discovery, replay,
   blocked-work and render milliseconds — which the budget target reads.
9. **A human-item hold is not a `node-held` reason.** A held node is paused like a release
   hold, but `node-held` names no `human-item` kind: adding one changes that record's
   registered payload, which is not this task's to version.
10. **Beside the journal the store keeps `probes.json`** — how each open host condition is
    probed — and **`projected.json`**, each task's last projected state and the content it
    was first projected with. A lost or unreadable projection record costs a replay the
    store answers without a second ticket; a lost or unreadable probe record is said, and
    the outage it described is not probed again until it is raised again — a person may
    dismiss its item meanwhile.

## 145. The live list and report are brief and scoped to the asking session — OPEN

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] this entry is the proposal AGENTS.md routes every divergence through: it restates the departure from `docs/contract.md` so the planner can rule on it, and the behaviour it describes is held by `tests/human_items_live.rs`, `tests/e2e/human_items.rs` and `tests/contract.rs`, not by this text. -->

**Proposal, for the planner who owns the contract.** The task for node
`human-item-report-summary` asks for a manager's human-items read to fit a phone, so
the live surface now departs from three sentences of `docs/contract.md`'s Human items
section, which is left as approved:

1. *"List and report print every full body beneath compact metadata"* — without
   `--json`, the live `list` and `report` print each item as one compact entry: its
   title and id, then priority, kind, what it blocks and its source, then at most one
   line of its body (80 characters), ending in `…` whenever the body was cut.
   `--full` prints every item as before, full body included.
2. *The CLI block's `list` and `report` selectors* — both verbs gain `--full` and
   `--all`. With no selector given, they show what the asking session
   (`ONEPIPELINE_LAUNCHER_SESSION`) raised or a run it launched raised — ownership
   judged as the run views judge `[mine]` — plus every open blocking item from
   elsewhere that holds its work: a host hold, or a hold on a plan or run it
   launched. A line after the count says how many other open items the host holds
   and names `--all`, which lists every one; a process with no session sees the
   whole host and that line says so. Any selector keeps today's meaning across the
   whole host, and `--json` is never narrowed. `--sample` reads are unchanged: a
   fixture bundle names no runs to own, and keeps printing every full body.
3. *`tickets: [{id, url, priority}]`* — a ticket gains an optional, nonblank `title`,
   omitted when absent, and a `ticket_review` body (and its no-priority finding)
   names each ticket as a markdown link, `[title](url)`, with no board id; a ticket
   without a title is linked by `<repo>#<number>` read off its URL, or by the URL
   itself when its path names no repository and number. `schemas()` now exports the
   phase context as `PhaseContext`, published in `schemas/human-items.schema.json`
   with the fixture `tests/fixtures/human-items-phase-context.json`.
4. *The phase context is unversioned* — it gains an optional numeric
   `schema_version`, omitted when absent and written back as given. By the
   manager's ruling for this node it introduces no version and gates nothing: a
   ticket `title` is additive and accepted whatever number the context declares,
   or none, and no declared number is refused.

<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 146. A failing check that blocks nothing, a check finishing after the watch, and what holds a release were invisible to the manager — OPEN

<!-- llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] this entry is the proposal AGENTS.md routes every divergence through: it restates the departure from `docs/contract.md` so the planner can rule on it, and the behaviour it describes is held by `tests/contract.rs`, `src/checkwatch.rs`'s and `src/payload.rs`'s tests and `tests/e2e/check_visibility.rs`, not by this text. -->

**Proposal, for the planner who owns the contract.** The plan node
`onepipeline-check-visibility` states this surface as its agreed contract with the browser
view, built on `onevcs`'s check-visibility release (onevcs #598: the `attention`
significance, `url` on `change-check`, `follow_checks` and `release_holdup`).
`docs/contract.md` is left as approved; this build departs from it as follows.

1. **The shipped `planner` profile admits `attention`.** It is
   `include: [{source: pipeline}, {source: vcs, significance: milestone}, {source: vcs,
   significance: blocker}, {source: vcs, significance: attention}], exclude: [{source:
   pipeline, significance: progress}]`. A landing flow's watch reads through it, so its
   default wake set admits `attention` too. No existing member moves.
2. **One requirement label.** `onepipeline::vocabulary::requirement_label(required: bool)`
   answers `required — blocks the merge` or `not required — does not block`, and every
   rendering below reads it.
3. **A `change-check` line.** Wherever the run's events are rendered as lines —
   `monitor`, `watch`, a flow's `watch` — a `change-check` reads
   `change-check '<check>' <state> (<requirement label>) [<significance>] log: <url>`,
   ending at the label's bracket where the record carries no `url`. `next`'s one JSON
   object gains `check_lines`, that line for each `change-check` among its `events`,
   omitted when there is none; `Next` itself is unchanged.
4. **`check-failed`.** Every relayed `change-check` whose state is `failed` or
   `no-verdict`, required or not, raises one non-blocking surface of kind `check-failed`
   (source `proposal`, `workstream` the node) once per run per (change request URL, head
   commit, check), and then a `check-failed` record `{node, change, head, check, state,
   conclusion, required, requirement, url}`. Its message is one line:
   `check '<name>' failed on <change> (node '<node>', head <12>): <label>; log: <url, or
   "the host reported no address for this check">. <consequence>`, with
   `got no verdict (<conclusion>)` for a no-verdict check and the consequence
   `Nothing is held, failed or retried for it.` or
   `The publication's own outcome decides what happens to the node.`
5. **Following checks after a publication returns.** While a settled node's change
   request carries a check its session last recorded unsettled, the driver calls
   `onevcs::follow_checks`, one call per repository for every change of it, at most every
   `ONEPIPELINE_CHECK_FOLLOW_SECONDS` (default 60, fractions accepted), relays what each
   call appended to the session's stream, and stops on `outstanding: false`,
   `superseded: true`, or once `ONEVCS_CHECKS_TIMEOUT_SECONDS` (default 3600) has passed
   since the publication returned. It moves no node, dependent or publication. An
   adopting driver resumes it from the session streams and the run's own records.
6. **`checks-unfollowed`.** At that timeout with checks still running, one record
   `{node, change, head, reason: "timeout", checks: [{check, required, requirement}]}` and
   one non-blocking surface of kind `checks-unfollowed`, once per (change request URL,
   head commit): `stopped following <n> check(s) still running on <change> (node
   '<node>', head <12>) after the checks timeout: '<check>' (<label>), …; a later result
   of these is not shown.`
7. **The run's ending.** `driver-exited` gains `checks_running` and `checks_unfollowed`,
   each `[{node, change, head, check, required, requirement}]` and omitted when empty, and
   `results` and `status` print `checks still running at run end:` and
   `checks no longer followed (timed out):`, each check as
   `<check> on <change> (node '<node>') — <label>`.
8. **What holds an awaited release.** An automated wait whose last answer is
   `not-released` reads `onevcs::release_holdup` for its identity immediately and then at
   most every `ONEPIPELINE_RELEASE_HOLDUP_SECONDS` (default 600, fractions accepted), one
   read shared by every node awaiting it. The `release-wait` surface's line for that
   dependency gains one continuation line per open release change request —
   `  held by <url> (the release's own change request): failing — <check> (<label>), …;
   pending — <check> (<label>), …`, or `  held by <url>: its required checks passed and it
   has not been merged`, or `  no release change request is open` — and its `awaiting`
   entry gains `holdup: {read_at, changes: [{url, draft, verdict, failing: [{check,
   required, requirement, url}], pending: [{check, required, requirement}]}]}`, only where
   the identity declares a `release_change`. A failed read keeps the previous answer.

```json
{
  "bundle_versions": {"events": "1.13.0"},
  "event_kinds": ["check-failed", "checks-unfollowed"],
  "surface_kinds": ["check-failed", "checks-unfollowed"],
  "planner_profile_adds": {"source": "vcs", "significance": "attention"},
  "driver_exited_fields": ["checks_running", "checks_unfollowed"],
  "release_wait_awaiting_fields": ["holdup"],
  "next_fields": ["check_lines"],
  "environment": ["ONEPIPELINE_CHECK_FOLLOW_SECONDS", "ONEPIPELINE_RELEASE_HOLDUP_SECONDS", "ONEVCS_CHECKS_TIMEOUT_SECONDS"]
}
```

<!-- llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate] -->

## 147. The marked bus copy re-decided against onemessagebus 0.9.5 — RESOLVED

**Ruled by the planner, and `docs/contract.md` edited to match.** This build links
`onemessagebus` 0.9.5, the newest release `Cargo.toml` permits, and the npm-pinned
`onemessagebus-cli` the channel-layout journeys drive is 0.9.5 with it. The contract's marked
copy of the bus's envelope shape and filter grammar is re-decided against 0.9.5 with its
wording kept: its two statements of the release it was decided against name 0.9.5 where they
named 0.9.4, and nothing else in either paragraph changes.

**Evidence.** The published 0.9.4 and 0.9.5 crate sources differ only in `src/inbox.rs` and
`src/spool.rs`, beside their manifests and VCS stamps: 0.9.5 adds an inbox `lapsed` check by
which a receiver drops a message its sender withdrew or whose deadline passed, and splits the
spool's deadline read out of its expiry. The envelope, the filter grammar, its parser and the
files a run's channel directory holds are 0.9.4's unchanged, so the eleven files of
`onepipeline::channel::layout::FILES` stand as entry 143 left them.

**Ruling:** the planner ruled the 0.9.5 re-decision and these contract edits (correlation
`c-f9b1963b0152220a8a18992ffa7e83af`).

## 148. `--envelope-reviewer` is a hook in behaviour — OPEN

**Proposal (for the planner who owns the contract): state the envelope reviewer's protocol as a hook's. The contract's reviewer text predates it and is not amended here.**

**The break.** The envelope reviewer now runs on the bus's hook runner and passes as a
hook keeps a message: **by printing the document it read, byte for byte**. A change or a
drop of that document is read as unjudged, and the refusal says the reviewer changed or
dropped a document it reviews but cannot change, so none of the envelope's edits were
applied. An existing reviewer that prints nothing on a pass is refused as unjudged.

**Ruled.** By the manager, on this workstream's `onepipeline` node: a reviewer judges a
document it derives and never edits, and the bus removing validators must not strand it.
Its bar's passes are kept through `HookCache`, which reads a pass recorded earlier as a
keep, so a run's recorded passes survive the change. Its stdout is the document now, so
narration belongs on stderr.

## 149. `planner-surface-dropped`, and the marked bus copy re-decided against onemessagebus 0.10.0 — RESOLVED

**Ruled by the planner, and `docs/contract.md` edited to match** (correlation
`c-8ec31cb727186aa1d2ce82367746f747`). A surface a hook kept off the channel is journalled
under a new kind, `planner-surface-dropped`, carrying the surface's `kind`, `message`,
`source` and `blocking`, its `correlation` where it names one, and the dropping `hook` or
the `refused` reason; the kind joins the contract's closed set and `schemas/events.json`, at
bundle `1.13.0`. Reusing `planner-surface-queued` was declined: that kind means sent, and it
is counted as sent. A dropped surface is never delivered or counted as queued.

The contract's marked copy of the bus's envelope shape and filter grammar is re-decided
against 0.10.0 with its wording kept: its two statements of the release name 0.10.0 where
they named 0.9.5, and nothing else in either paragraph changes. 0.10.0 adds hooks and drop
logs; the envelope and the filter grammar are 0.9.5's.

**Ruling:** the planner ruled the new kind and this re-decision (correlation
`c-8ec31cb727186aa1d2ce82367746f747`).

## 150. The engine's built-in clock reset on `next` is deprecated, and every observer graph follows its run's journal — OPEN

**Proposal to the planner who owns `docs/contract.md`, which is committed verbatim and
still calls the reset on `next` the check-in reset contract.** `oneagentgraph` 0.10.0's
`reset_on` restarts a clock on what a graph declares, against the stream it follows, and
every observer graph the engine launches, restarts or adopts now follows
`<runs>/<run>/events.jsonl`: `run::Request::follow_events` in the linked library and at
the hidden `drive` verb's `--follow-events`, and `run --follow-events` at
`ONEPIPELINE_ONEAGENTGRAPH_BIN`. The engine names no member and signals nothing for it.

`next` still sends the bare per-member reset after journaling `planner-surfaced`, which
the linked `oneagentgraph` honours only on a schedule declaring `resettable` and never on
a scheduled note's clock. Where the launched observer graph declares `resettable: true`
on any member's schedule, `start` and `adopt` each print one standard-error line saying
the automatic reset on `next` is deprecated and will be removed, naming `reset_on`; a
graph declaring none prints nothing.

`tests/e2e/observer_follow.rs` holds both halves over all three launch paths, an observer
restart and an adoption.

Entry 155 removes the reset this entry deprecated, and the warning with it.

## 151. `start --heartbeat-interval` is removed, and a new launch records no interval — OPEN

**Proposal to the planner who owns `docs/contract.md`, whose driver invocation still
names the flag.** It was recorded from the engine's first implementation and never paced
anything. `start` no longer accepts it, and clap's unknown-argument error is the whole
refusal. A new launch writes no `heartbeat_interval` into `launch.json` or the
`run-started` payload; readers keep accepting the field where an earlier engine wrote it,
so runs already on disk are still viewed and adopted, and a record is rewritten with the
value it carried. `tests/contract.rs` holds the rest of the documented invocation and the
flag's refusal.

The `run-started` schema stops requiring the field, so the events bundle moves to a new
major: a stream this build writes is one a validator pinned at the previous bundle refuses,
which is the rule `EVENTS_BUNDLE_VERSION` states.

```json
{
  "bundle_versions": {"events": "2.0.0"}
}
```

## 152. Command steps, launch checks and the plan-edit hook — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided
beyond the ruling for node `op-generic-primitives`.** The ruling states the three
primitives; the amendments under *Command steps*, *Registered checks at launch* and *A
plan-edit hook on live edits* restate it with these decisions made:

- **A command node records `running` with `command-started`, never `node-dispatched`.** It
  dispatches no agent, so a reader counting dispatches counts none for it. An adopting
  driver drops it from `running` exactly as it drops an abandoned dispatch, which is what
  runs the command again from the start.
- **`results --json` moves to `schema_version` 4** so that a failed command's exit status
  and stderr tail are readable there: every settled node carries its standing
  settlement's `detail`, omitted where there is none, read as `status --json` reads it.
- **A cancelled command settles `cancelled`**, its process tree stopped, where a `cancel`,
  `drop` or `retry` reaches it while it runs.
- **The fields a command node never reads are refused by name** rather than ignored —
  `persona`, `max_turns`, `context`, `executor`, `agent_graph`, `repo`, `steps`, `resume`,
  `expects_no_diff`, `draft`, `branch`, `base_branch`, `sets`, `publish: "preserve"` — and a
  step of `kind: command` is refused, since a command runs in the launch directory rather
  than on a node's branch.
- **A config check's `source` is its argv joined by one space**; a `--check` keeps the path
  as given, as `plan check` does. A config argv runs as written from the launch directory;
  `--check <PATH>` and `--plan-edit-hook <PATH>` each name one executable, the hook's at the
  default 600 seconds and replacing the config's hook entirely (the manager's ruling,
  relayed while this was built).
- **The hook runs where the edit is applied, and is shown exactly the task the node's next
  dispatch is given** — *ruled by the manager while this was built, so not a divergence of
  this build's own:* the hook runs in the live driver's validation of the envelope, after the
  engine's own checks and before any command of it is applied or journalled as an edit, or in
  the replying process's own apply phase when nothing drives the run. "Before anything is
  appended or applied" is read as appended to the run's journal. The body is composed by the
  one function the dispatch is composed by (`src/composition.rs`), from the inputs that
  process dispatches from: the out-of-repository reference block, the stack the node is
  drafted on, the notes an attempt waiting to resume carries, and the mixed plan's boundary
  section; for a node of `steps`, the step its next dispatch is. Only what a session itself
  reports on its first turn — a provisioning failure, a merge left in progress — is added
  after the session opens and is not in it. The one visible consequence, also ruled: a hook
  slower than the reply's own wait leaves the reply answering *queued*, and its refusal then
  arrives as the journalled `edit-rejected` naming the hook and the node. An envelope a host
  bus writes to the queue directly is judged by the hook as one sent through `reply` is.
  Journeys in `tests/e2e/publication_boundary.rs`, `adoption.rs`, `stacked_drafts.rs`,
  `lifecycle.rs` and `plan_edit_hook.rs` hold each addition byte for byte against the task
  the node is then dispatched with.

Two journal kinds are added, so the events bundle moves to a new minor: a stream an
earlier build wrote still validates, and one this build writes carries kinds a validator
pinned at the previous bundle has no document for.

```json
{
  "bundle_versions": {"events": "2.1.0"}
}
```

## 153. Bus validators are removed, and a run launched with them refuses every offer — RESOLVED

**Ruled by the planner, and `docs/contract.md` edited to match** (correlation
`c-2754696f9652b3420e0ad6754137b217`). The contract's marked copy of the bus's envelope
shape and filter grammar is re-decided against 0.11.1 with its wording kept: its two
statements of the release name 0.11.1 where they named 0.10.0. The published 0.10.0 and
0.11.1 crate sources carry the same `src/envelope.rs` and `src/filter.rs`; what changed is
the configuration, hooks, ask, queue and schema modules, `validate.rs` removed and
`when.rs` added. The clause naming "the command validators that judge what is offered to
a queue" among the core's is dropped from the same paragraph, since the core no longer has
them. The contract's paragraph on the repository publication boundary (its entry 115)
called `onepipeline boundary validate-envelope` "a `command` validator under the message
bus's own protocol", which this same link makes stale; under the same ruling (manager,
correlation `c-5b64fd6e1aecb9d759baa655de4f54cf`) it now says what is true on 0.11.1: the
verb and its exit statuses are unchanged, and a bus runs it as a hook through a wrapper
that keeps the message on a pass. `tests/e2e/publication_boundary.rs`'s two bussed
journeys run it so, through the `bus-hook` fake's `judge` verb. Nothing else in the
contract changes.

This build links
`onemessagebus` 0.11.1, which removed validators in favour of the hooks this crate
already runs (entry 148 is the envelope reviewer's move onto them); `oneagentgraph` 0.12.0, `onejudge` 0.23.1 and `onevcs` 0.65.1
move with it so the lock resolves the bus once. Nothing here reads a configuration's
`validators` any more, and a `--bus-config` or launch config declaring them is refused at
the launch by the bus's own unknown-key check, before any run exists. The bullet of the
earlier entry saying the engine's own surfaces are "not offered to the validators" no
longer describes anything: there are none to offer them to.

**A run launched with validators stays readable.** A launch record whose bus
configuration declares `validators:` is read best-effort, as the contract already reads
a codec an older bus wrote: the recorded document is kept byte for byte, and the configuration this build runs is built
without that key. `status`, `results`, every other view and `adopt` read such a run, and
`adopt` writes its bus configuration back exactly as it was recorded.

**What validators would have judged is refused, with nothing appended.** This engine
cannot judge an offer the way such a run was launched to judge it, and taking it unjudged
would let a correction past a bar that never saw it. So, ruled by the manager on this
workstream's `onepipeline` node, every offer to that run's channel is refused: a reply
carrying commands, a verdict carrying none and a surface the `surface` verb raises, each
exiting `2`; a question `ask` raises, answered `refused` with this reason at exit `1`; and a
surface the engine raises, which is
journalled as `planner-surface-dropped` with the reason as `refused` while the run carries
on. The reason names validators, says this engine no longer runs them, and says what to do:

> this run was launched with onemessagebus validators, which this engine no longer runs,
> so nothing offered to its channel can be judged as the run requires and nothing was
> appended; let the run settle, or stop it with `onepipeline stop`

`tests/e2e/older_launch_record.rs`'s
`a_run_launched_with_validators_is_read_and_adopted_and_refuses_every_offer` holds it
through the binary, over the recorded record under `tests/recorded/launch/`.

**Ruling:** the planner ruled the 0.11.1 re-decision and the dropped validators clause
(correlation `c-2754696f9652b3420e0ad6754137b217`; `main` carried the same re-decision as
its own entry, ruled under correlation `c-baf0ff4e8212bf6e643144331e77da02`, folded in
here when the two lines merged); the refusal's meaning is the manager's ruling on this
node.

## 154. `boundary validate-envelope` prints the document back on a pass — OPEN

**Proposal to the planner who owns `docs/contract.md`, whose repository publication
boundary paragraph says that a bus runs `onepipeline boundary validate-envelope --run RUN`
as a hook "through a wrapper that hands it the message and keeps the message on a pass,
and the verb and its exit statuses are unchanged".** `onepipeline` 0.106.4 moved to
`onemessagebus` 0.11 on a line of its own (node `engine-unpublished-reads`) and, on that
node's manager rulings, made the verb print the document it was handed back on stdout,
unchanged, when it passes: under the hook protocol a silent exit `0` is a **drop**, so a
configuration naming the verb directly under `hooks:` keeps what it passes. That release
is published, so this build keeps it rather than take a released keep back into a drop.
Its exit codes (`0` pass, `1` refuse with a neutral reason on stderr, `2` undecided), its
stderr and `--fingerprint` are unchanged, and a wrapper that keeps the message on a pass —
the `bus-hook` fake's `judge` verb, which `tests/e2e/publication_boundary.rs`'s bussed
journeys run it through — still works, since it reads the exit status and not the
verb's stdout. The proposal is that the contract's sentence say both: the verb echoes what
it passes, so a bus may name it under `hooks:` directly or through such a wrapper.

The same line read a run launched with `validators` as refusing an offer only to a queue
one of them was `on`. Entry 153's ruling supersedes that: such a run refuses **every**
offer to its channel, in the words entry 153 quotes, and `tests/e2e/older_launch_record.rs`
holds it.

## 155. The engine's built-in clock reset on `next` is removed, and the shipped `check-in` declares `reset_on` — ACCEPTED

**Ruled accepted by the planner who owns `docs/contract.md`, which stays unedited.** The
ruling leaves the approved text verbatim, so it records the passages this entry
supersedes rather than amending them, and each of them is superseded by this entry
wherever it still describes the built-in reset:

- `docs/contract.md:536`, the channel contract's closing sentences from *Surface
  consumption restarts the check-in clock of every member the run's recorded observer
  graph declares `resettable`* through *That is the whole check-in reset contract.*,
  including its `oneagentgraph reset-timer RUN MEMBER` invocation; and
- `docs/contract.md:296`, the driver contract's description of the shipped
  `graphs/dag-scope.yaml` as an observer member beside a *resettable-cron* `check-in`
  member.

Entry 150 deprecated that reset. `oneagentgraph` 0.13.0 removes
`config::Schedule::resettable`, `run::Signal::Reset` and the `reset-timer` verb, and this
build links it, so the reset is gone rather than deprecated:

- **`next` restarts no clock and signals nothing to the observer graph.** It journals
  `planner-surfaced` as before, and a graph whose clock a reading should restart declares
  `reset_on` matching that record over the journal it follows — the only reset mechanism
  there is. A run with no observer graph is unaffected.
- **`start` and adoption print no deprecation line**, since there is nothing left to
  deprecate.
- **`graphs/dag-scope.yaml` moves from schema 1 to 11**, the first in which a schedule may
  declare `reset_on`, and its `check-in` schedule declares
  `reset_on: {include: [{source: pipeline, kind: planner-surfaced}]}` and `start_after: 0`,
  so it restarts on the same reading it used to and still takes its first turn at launch.
  A `resettable` key is refused by the linked library's schema, so a host graph that still
  declares it is refused at launch in that library's own words.
- The library's public surface re-exports `oneagentgraph` types (`note`,
  `config::ConfigRef`, `event::*`) across this pre-1.0 minor, so the release is a breaking
  one.

`tests/e2e/observer_follow.rs` holds the journal reset through the real binary over all
three launch paths, with no `reset-timer` run and no reset signal left in the graph run, and
no deprecation line at `start` or either form of adoption; `tests/e2e/shipped.rs` and
`tests/contract.rs` hold the shipped graph's filter.

**Ruling:** the planner ruled this entry accepted, and directed that `docs/contract.md`
is left unedited and that this entry name every approved passage it supersedes, which
the list above does.

## 156. The heads read heads a writers'-form line its complete reader refuses — RESOLVED

**Ruled by the manager on this workstream's `engine-first-screen-read` node** (correlation
`c-53ff0b9a9873ff444ac9bb118ce9de40`, option (A)). The task that specified
`RunView::heads` and `journal::fetch` says "a line the complete read holds as no record has
no head". The heads read cannot keep that for one kind of line without parsing the payloads
it exists not to parse: a line in the writers' field order, of one of the five kinds
`RunView::heads`'s rustdoc names (`member-heartbeat`, `turn-activity`, `turn-message`,
`turn-started`, `turn-completed`), whose opening reads cleanly but whose middle (payload or
artifacts) a complete reader refuses. Knowing that it refuses means handing that line's
payload to the JSON parser, which on the measured corpus is about 87 MB. This is the same
cost the planner already ruled on for `read_selected`'s discarded lines (the
`boundary_inputs_validated` suppression over `skimmed_line`).

What such a line does under the ruling:

- **Heads:** it gets a head read off its opening, so `heads` holds one more head than the
  complete read has records.
- **Places:** it takes a place in the merged store, so its own place and every place after
  it are one more than the complete read gives, and `store_len` is one more.
- **Folded state:** it is folded by its head with an empty payload. Every node status,
  reason, awaits, result and the summary are what `RunView::open` reports, and the node's
  event tally counts it, so that tally is one more than `open`'s.
- **Fetch:** `fetch` answers `Error::RecordMoved` for its handle and never returns a
  record for it. Every other handle fetches the complete read's record.

Every line the writers produce is unaffected, and a line of any other kind is parsed whole,
so the complete reader's refusal applies to it. `docs/contract.md`'s paragraph on the heads
read states this departure, as the rustdoc on `RunView::heads` does.
`tests/run_reads.rs`'s
`a_headed_line_malformed_in_its_middle_is_headed_by_its_opening_and_never_fetched` holds
all four effects, and
`a_folded_line_malformed_in_its_middle_leaves_the_heads_read_the_complete_ones` holds the
other kinds.

**Ruling:** keep the line headed by its opening, and state the departure with its cost
reason in `RunView::heads`'s rustdoc and in `docs/contract.md`, which now say "headed by
its opening".

## 157. Ruling provenance, attribution and `decline-ruling` — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided
beyond the contract node `op-ruling-provenance` was given.** The contract's paragraph on
rulings states the type, the envelope field, the flags, the attribution, the verb and the
typed record; these are the decisions that contract left to the node, and the rulings its
manager made while it was built.

- **A framed reply keeps the version it declares.** `channel::layout::ReplyEnvelope` used to
  read a declared version this build reads *as* the version it writes, so a recorded version
  3 reply re-written through the typed layout came out at 4 and the recorded channel
  histories (`tests/channel_layout.rs`) no longer re-applied byte for byte. The type now keeps
  the declared version, and the read at `REPLY_ENVELOPE_VERSION` is made where a **bare**
  envelope is routed — which is what the layout's bus document already declared: a framed
  record is checked and kept whole. `channel::Reply`, the engine's own envelope, still reads
  a version it reads at 4.
- **`provenance` is written only for `user`.** On the envelope, the command queue's record,
  `edit-committed`, `command-accepted`, `planner-replied`, the `note-delivered` and
  `task-amended` operations, recorded notes, `HumanItemResolution`, `HumanItemEventBy` and
  every `HumanItemAction`, the key is omitted while it is `manager` and read as `manager`
  where it is absent, so a record of the manager's is byte for byte the record a build before
  the field wrote. A `HumanItemHistoryEntry` states it always. Both the command queue's record
  (`channel::QueuedCommands` and `channel::layout::QueuedCommands`) and the bus document's
  routes carry it, since a commands-only envelope reaches the reconciler through that record
  alone.
- **The ruling reference is `c<envelope>.<index>` or `a<reply>`**, opaque to every reader and
  resolved by the engine off the run's own channel: a note's or an amendment's command in the
  command queue, answered applied, queued or delivered; or a reply bound to the question it
  answered. Where nothing drives a run, `reply` delivers a live note before it records its
  envelope, so it names the reference by the id the command queue gives its next envelope; it
  holds the run's ownership lock, so that is exact unless a second `reply` reaches the queue
  in the same instant, in which case the reference names no ruling and is refused as unknown.
- **An attribution is stored with the node.** A carried note's entry and an amendment are kept
  under their attribution as their first line, which a later dispatch renders and a withdrawal
  and the criteria reader look past. A record that names no envelope and no user — every one
  written before this change — is stored as it was, so its dispatch reads it as it did.
  `plan::AMENDMENT_PRECEDENCE` keeps its words for the manager's amendment, and
  `plan::USER_AMENDMENT_PRECEDENCE` is added for the user's, beside the attribution line that
  names the party in both.
- **A question about no node is about the asker's.** Every agent dispatch now carries
  `ONEPIPELINE_NODE_ID`, as a command step and the dispatch-env hook already did, and
  `onepipeline ask` defaults `--about` to it, so an answered question names the node a decline
  is addressed to. Such a question holds only the asking node's dependents, which wait on that
  node anyway.
- **The record goes with its kind on every write, after the hooks too.** The channel's one
  surface write, `ChannelState::push_checked`, refuses — with nothing appended — a
  `declined-ruling` surface carrying no readable record, made blocking, or about another node
  than its record names, and a surface of any other kind carrying the record. It asks this of
  the surface offered and again of what the channel's hooks leave of it, so a hook that strips,
  renames or blocks a decline is refused at `decline-ruling`, and `surface --kind
  declined-ruling`, which carries no record, is refused too. A surface the engine raises that a
  hook breaks this way is journalled as `planner-surface-dropped` with the reason as `refused`,
  as any surface a hook refuses is. A hook rewriting a decline's message alone is kept.
- **`RulingKind` is `note`, `amendment` or `answer`.** An answered question's text is the
  reply's `message`, or its `reason` where it carries no message.
- **`human_items::Actor` gains `provenance`**, because `HumanItems::apply_batch` takes an
  `Actor` rather than an action; `Actor::from_environment` is the manager's. The read index
  moves to its own version 2, holding each item's history, so an older index is rebuilt.
  `HumanItemDetail.history` is omitted where it is empty, which only a sample bundle written
  before the field existed is.
- **Manager rulings made while this was built**, each bound into the node's criteria: an item's
  history is held over the engine's real sequence — raised, completed `--as user`, noted
  `--as user`, reopened with no `--as`, completed `--as user`, five entries — because only a
  completed or dismissed item takes a note or a reopen; `onepipeline next` always prints JSON,
  so where a criterion named `next --json` the plain `next` answers it and no flag is added;
  and in the `human-items-read-seconds` workload the 10 live gates keep the one raise their run
  recorded, since resolving one releases its run's steps.

The planner-channel document moves to a new major, since a channel directory this build
writes holds records — a version 4 envelope, a declined-ruling surface — the previous one
refuses; the events bundle moves to a new minor for the optional `provenance` on three
pipeline payloads.

```json
{
  "bundle_versions": {"events": "2.2.0", "planner_channel": "3.0.0"}
}
```

## 158. Release adoptions onevcs says can never complete are refused at load — RESOLVED

**Ruled by the planner who owns `docs/contract.md`, in the task of node
`op-link-libraries`**, which directs the behaviour and that it be documented beside the
loader's other refusals. The approved text is left verbatim and the amendment paragraph
*Release adoptions onevcs says can never complete are refused at load*, after `plan
check`'s, states it.

What it adds to the approved text:

- `plan check`'s refusals carry a third `source`, `"onevcs"`, beside `"engine"` and a
  registered check's path, and the loader may now report several refusals — one per
  rule — where before it reported one. `--json`'s shape is unchanged.
- `start`, and the live `add`, `retry`, `requeue` and `reparent` that change a node's
  adoption, are refused on the same verdict; `adopt` raises the surface kind
  `adoption-never-completes` instead and refuses nothing.
- The rules are those of the linked `onevcs` (0.66.0: `published-no-target` and
  `consumes-undeclared-target`). The engine states none of them, so a later `onevcs` that
  adds or drops one moves what is refused without a change here.

The manager of `op-link-libraries` ruled that an unregistered producer is shown answered
with a notice through `plan check` alone, because `start` already refuses a plan naming an
unregistered repository through the session-holder interlock, unchanged; a launch on an
`unanswered` verdict is shown with a registered producer whose `release-targets.toml` does
not read.

A verdict onevcs answers with `releasing: false` is set aside: a producer that declares
no release targets is no release wait to the engine's release watch, which has never held
a node on it, so the plan loads exactly as before.

`tests/e2e/adoption_check.rs` holds every clause through the real binary against onevcs's
own `release check-adoption` for the same pair.

**Ruling:** the planner's task for `op-link-libraries` directs the refusal and its
documentation beside the loader's refusals. Its manager ruled the unregistered-producer
substitution above, and ruled that a `releasing: false` verdict is set aside, as the engine
reads no rule of its own beyond that field. `docs/contract.md` is left unedited above the
amendment paragraph.

## 159. Reader records, plan-node choices and step outputs — RESOLVED

**Ruled by the manager of node `engine-reader-records`**, whose task directs the four
additions the amendment paragraphs *Reader records* and *Step outputs and the items that
quote them*, and the human-items paragraph's amendment, state. The approved text is left
verbatim above each amendment, except the closed list of this library's own kinds, which
the task directed be brought up to `PipelineKind`'s and which
`the_contract_enumerates_exactly_this_librarys_own_event_kinds` now holds to it in order.

What this build decided beyond the task's text, and the rulings that decided it:

- **`surface` is the channel's unsigned integer id**, not the string the task first named
  (ruling `a1`): it is what `Surface.id`, `onepipeline surface`'s output and `next` already
  carry, and what `review.rs` already wrote on `planner-surface-queued`, so a string would
  have changed the type of a field journals already hold. On `quiet-worker`, `check-failed`
  and `checks-unfollowed` it is omitted where the surface never reached the channel, since a
  hook dropped or rerouted it and the channel gave it no id. Those records are now written
  after their surface is offered rather than before, so `quiet-worker` follows its surface
  as `check-failed` and `checks-unfollowed` already did.
- **A plan choice is a `HumanItemChoice`**, so its `description` is required nonblank
  markdown as on a raised item (ruling `a0`), one source of the rules carried verbatim onto
  the raised item. The plan's choices are decoded unchecked and checked by the loader, so a
  refusal names the node rather than a decoder position.
- **`HumanItemMetadata` gains the public field `choices`** (ruling `a0`). On the wire it is
  additive — default empty and omitted when empty — but a Rust consumer building the struct
  with a literal adds `choices: Vec::new()`, which cargo-semver-checks reports as
  `constructible_struct_adds_field`; pre-1.0 that is the minor bump a `feat` takes anyway.
- **An output the step never published raises no item.** The node keeps waiting and one
  non-blocking `human-item-unraised` surface about it says which placeholder quoted what;
  a driver does not raise the same reason twice, and a later driver reads the journal for it
  before raising it again. The planner attests or drops the node.
- **The outputs file is fresh per run of the command and removed once read**, so an earlier
  attempt's file is never read as a later one's, and it is read only on exit 0 and bounded at
  65536 bytes, since every value is copied into the journal.
- **`ask` journals only a question raised on a run's channel**: a flow's question has no run
  journal, and a journal that refuses the record is said on stderr while the asker still
  waits for its answer.

The events bundle moves to a new minor for the optional fields on seven pipeline payloads.

**Ruling:** the task of node `engine-reader-records` directs the four additions, their
documentation and the closed list brought up to date; its manager ruled `a0` (plan choices
are `HumanItemChoice`, and `HumanItemMetadata` gains `choices` with the struct-literal break
stated) and `a1` (`surface` is the channel's integer id, omitted on a record beside a surface
that never reached the channel). `docs/contract.md` is left unedited above each amendment
paragraph, the closed list aside.

```json
{
  "bundle_versions": {"events": "2.3.0"}
}
```

## 160. Guards — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided
beyond the user's approval of plan `node-guard-not-needed-2026-11-17`'s design document
(board issue `nickderobertis/ai-orchestrator#2594`).** The amendment under *Guards* restates
that design; these are the decisions it left to the build:

- **A guarded node's id names its guard's log**, `<run>/guards/<id>.log`, so it is refused,
  on field `id`, unless it is ASCII letters, digits, `.`, `_` and `-` alone and neither `.`
  nor `..` — the rule a command node's id is already held to for `<run>/commands/<id>.log`.
- **A guard written on a step is refused by the step's own schema**, which carries no `guard`
  field: the refusal is serde's *unknown field `guard`*, named under the node the step
  belongs to. `Step` gains no public field that only exists to be refused.
- **A cancellation stops a running guard and settles its node `cancelled`, never
  `guard-failed`.** Its `guard-evaluated` carries `verdict: failed` and `ending: cancelled` —
  the guard did not answer *needed*, and the amendment's three verdicts have no fourth. A
  cancellation that lands as the guard exits 0 is journalled `verdict: needed`, `ending:
  exited`, and the node still settles `cancelled`: nothing is started for a node a manager
  stopped.
- **A verdict journalled and never settled is settled from the record, with the detail it
  would have carried.** The amendment says `adopt` never runs again a guard whose
  `guard-evaluated` is journalled; where the driver stopped between that record and the
  settlement it leads to, the adopting driver settles the node from the verdict — `not-needed`
  or `guard-failed` — rather than asking the guard again, and with exactly the detail the
  amendment gives that settlement: the stderr tail of a node not needed and none where it
  said nothing, the cause and stderr tail of a failure. The journal carries no detail, so
  before a verdict that settles its node is journalled, the guard's thread durably writes a
  private `<run>/guards/<node>.answer.json` naming the attempt — by the stream and `seq` of
  that attempt's own `guard-started` record — beside the verdict record and that detail. The
  adopter reads it only where it names the node's latest `guard-started` and carries the
  journalled verdict, so another attempt's answer is never taken. No journal kind, payload or
  published document changes.
- **A verdict whose answer cannot be kept is not journalled.** Where that file cannot be
  written, the guard's thread hands the loop the error instead of the verdict: the driver
  journals neither `guard-evaluated` nor a settlement, stops with the error on its log —
  naming the node and the `adopt` that recovers it — and leaves the node started and
  unevaluated, so `adopt` runs its guard again once the run's directory takes the answer, as
  it does for any guard whose driver stopped before its verdict. Only an answer removed or
  rewritten under a stopped run is lost; the adopter then says so on stderr and settles with
  the failure's cause alone, or no detail for a node not needed.
- **A guard is not told `ONEPIPELINE_STEP_OUTPUTS`.** The amendment gives a guard the
  environment a command node gets and names its variables; a command step is also told where
  it may publish outputs, but a guard's only answer is its exit status and nothing reads a
  file it writes, so it is given the variables the amendment names and not that one.
- **`guard-started`'s `timeout_seconds` is always written**, as the deadline the guard is
  actually held to — the node's `guard_timeout_seconds`, or 300 where it states none.
- **A guarded human node derives `ready`, not `waiting`, until its guard says *needed*.** Its
  guard is what it is ready for, and `waiting` is what every reader of a run takes as *a
  person is being asked*: the decision point `decision-pending` records, the item a human-item
  store raises, `status`'s `PAUSED` and the frontier `attest` validates against. So none of
  those happen for a guarded human node before its verdict, and none happen at all for one its
  guard finds not needed. An unguarded human node derives `waiting` exactly as before.
- **The verdict that lets a node proceed is kept in the fold's checkpoint** as
  `guards_passed`, omitted while empty, so a checkpoint of an unguarded run is byte for byte
  what it was. A host refusing a node's workspace re-queues it within the same attempt (its
  journalled `node-requeued`), which does not run its guard again; only a `requeue` edit does.
- **A `retry` replacement is guarded by what it states.** Like its `command`, `task` and
  `persona`, a replacement's `guard` is the replacement's own document's, and is not inherited
  from the node it supersedes: a replacement stating a guard evaluates it as a new attempt.
- **`results` puts a `not-needed` node's detail on the node's own line**, after `: `, rather
  than on the `detail:` line under it that every other settlement's detail takes, so the line
  reads `done (not-needed): <detail>` as the amendment states. **`status`**, which lists no
  `done` node of its own accord, gives each `not-needed` node a line in the shape of its other
  node lines, `  <node>: done (not-needed): <detail>`; a run with no guard prints exactly what
  it printed before.

Two journal kinds are added, so the events bundle moves to a new minor: a stream an earlier
build wrote still validates, and one this build writes carries kinds a validator pinned at
the previous bundle has no document for.

```json
{
  "bundle_versions": {"events": "2.4.0"}
}
```

## 161. Redoing changed work, moving on after a decision, a check's project, and discarding a project's branches — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided beyond
the four contracts its amendments state** — *A launch redoes changed work, and a redone node's
done dependents with it*, *A run keeps moving after a decision*, the check document's `project`
under *A plan is checkable without launching it*, and `unpublished --project --discard` — and
the change one of them makes to an approved paragraph.

- **`--redo` now redoes a named node's done dependents.** The approved paragraph *Continuing a
  project from its store, and `--redo`* says `--redo` "changes nothing for a node it does not
  name: a dependent of a named node that settled `done` is still continued". From this build
  every node a launch redoes — named by `--redo`, or chosen because its task changed — also
  redoes each transitive dependent whose settlement is `done`, under the eligibility the
  amendment states (manager ruling `a2`). That sentence of the approved paragraph no longer
  describes this build; the paragraph is left as approved and this entry is the record. A
  dependent with no settlement still waits on the redone node, as before.
- **The digest is the linked `onetaskgraph`'s own.** `task_digest` is
  `onetaskgraph_core::attestation::content_digest` — the public function an attestation's
  `content_digest` is computed by in the `onetaskgraph` 0.14.16 this build links — over the
  stored task's title, body, repositories and metadata, leaving out every task key `plan
  writeback-keys` lists. Its type is `onetaskgraph_core::Sha256Digest`, the sibling's own, and
  nothing here re-declares the shape. The digest's edges are the plan's own dependency edges,
  each far end named by its qualified id — the lineage root of a task copied from nowhere, which
  is how an attestation names it too; a far end the plan read as a copy is named by its own id
  rather than the root of its chain of copies. Both digests a comparison reads are this build's,
  so the two always agree on that reading. A task whose stored title is blank is digested
  with its node's id as its title, because that is the title the write-back projects in its
  place: without it, a task nobody titled would read as changed after its first run's own
  write-back and be redone by the next launch. Until `onetaskgraph` publishes the content-digest
  function the change request `otg-plan-records` adds, this is the narrowest public surface the
  linked release has, and the digest moves onto that function once a release carrying it is
  linked here (manager ruling `c0.1`).
- **The digest a settlement records is the one the launch read.** The launch record keeps every
  node's digest, `task_digests`, as the launch's store read computed it, and each settlement the
  run journals carries its node's. A node a live edit added — a `retry`'s replacement among them —
  has none, and its settlement records none, which a later launch reads as unchanged.
- **Changed work is detected when a project is started, not when a run is adopted** (manager
  ruling `a0`). `adopt` replays the run's journal and the decision its launch recorded, reads
  no store and no launch config, and has no `--keep-changed`.
- **A branch is gone** where the linked `onevcs` classifies it as held by no copy — nothing
  this host keeps holds it, and only a recorded retirement or nothing at all answers for it. A
  classification that fails for any other reason leaves the node settled too, said on stderr
  as a branch that could not be asked about: a redo onto a branch nobody could confirm is not
  one the launch can promise.
- **The launch config's `keep_changed` arrives at schema version 15**, a boolean refused by its
  name in a document declaring an earlier version; `tests/golden/launch-config-v15.json` pins it.
- **A retained driver waits on a decision; an attached one hands off** (manager ruling `a4`).
  Whether a driver lets go on a decision is decided by how it runs, and recorded nowhere:
  the driver `--detach` retains — for `start` or `adopt` — waits, polling the run's channel's
  fingerprint as the reconcile loop's own wait does, and an attached `start` or `adopt`, whose
  process returns to its caller, lets go and hands the run to such a driver, started as
  `adopt --detach` starts one and journalling `driver-adopted`. An explicit `readjust` trigger
  driving in-process lets go as before. A run whose driver waits reads `PAUSED`, with the advice
  a paused run is given, while `driven` stays `true`.
- **This is a breaking change for a script that adopts a run after deciding it.** Before it,
  `start` → `awaiting-planner` → `attest` (or `reply`) → `adopt` was how a decided run moved on;
  from this build the decision moves it, and the `adopt` that follows is refused as `still being
  driven` while the continuing driver works, or adopts a run that has since settled. A run
  waiting on its decision with no driver — one whose waiting driver was stopped, or died — is
  adopted exactly as before. The run-end hook a pause used to journal as withheld is journalled
  only by a driver that lets go there: an attached one.
- **The driver's three planning-run exits had one cause.** The loop applied the command queue's
  last claims as it was letting go — after `converge` had returned — and then let go whatever
  those edits had readied, journalling `unattended`. It now goes back to driving whenever an
  edit applied there leaves a node ready, running or awaiting a release.
- **`watch --until settled` on an ended run** maps the last `driver-exited` settlement to the
  existing endings: `complete` → `settled` (0), `awaiting-planner` → `surface-waiting` with
  `blocking: true` (4), `unattended` and `error` → `nothing-driving` (3). It applies only where
  `settled` is named and the run was undriven when the watch armed.
- **`unpublished --project <ID> --discard [--dry-run]`** reads `--host`'s listing, and takes each
  row whose session's `run` label names a run of this runs root whose effective group — the
  launch's group, its project's origin or its project, under any label overlay — is the
  project. A row naming a run this runs root holds no record of is another root's, and is
  not listed. Each branch is put through `onevcs::retire` at `RetireMode::Discard`, the library
  form of `onevcs reclaim --discard`, with `dry_run` for the dry run. Its line is
  `discarded <branch> [<identity>] (run <run>)`, `would discard …`, or `kept …` / `would keep …`
  followed by onevcs's refusal — its retirement verdict — and the `onevcs reclaim <branch> --repo
  <identity> --discard` that discards it. It exits `0` when every listed branch is discarded or
  none is listed, `7` — `unpublished`'s own *counted* status — when any is kept, and `1` where
  the listing could not be read and nothing listed was kept. It never changes a listing's
  acknowledgements.
- **The check document's `project`** is the qualified id as `plan check` or `start` parsed it.

`node-settled` gains an optional field, so the events bundle moves to a new minor: a stream an
earlier build wrote still validates, and one this build writes may carry a field a validator
pinned at the previous bundle does not name.

```json
{
  "bundle_versions": {"events": "2.5.0"}
}
```

## 162. Refused edits as attributed events — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided
beyond the ruling of the manager of node `engine-refusal-summary`.** The amendment under
*Refused edits are attributed events* restates that ruling; these are the decisions it left
to the build:

- **The `full_reason` artifact is a JSON string**, written through the journal's existing
  artifact path under kind `edit-rejected-full-reason`, so a reader fetches and decodes it
  as it does every artifact this crate keeps, and the decoded string is the text.
- **An engine-decided refusal's `full_reason` is its error's whole text**, `refused: `
  prefix included — exactly what `reason` says, kept without the journal's one-line read of
  it. A hook that could not judge keeps the same: the refusal that says why, since such a
  hook may have written nothing.
- **A line is trimmed before it becomes a summary**, and a hook's stdout and stderr lines
  are read after the bytes are decoded lossily as UTF-8, as its stderr already was.
- **An envelope that does not decode is refused per command with a `summary` and
  `full_reason` from the decoder's message, and names no `node`**: its commands did not
  decode, so none names a node this build can read. The one surface raised for the whole
  envelope carries no `rejection`, since it stands for every command of it rather than one
  record.

Four optional fields are added to `edit-rejected`'s document and one to
`planner-surface-queued`'s, so the events bundle moves to a new minor: a stream an earlier
build wrote still validates.

```json
{
  "bundle_versions": {"events": "2.6.0"}
}
```

## 163. Expiry of human items — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided
beyond the task of node `engine-expiry`**, whose contract the *Expiry* amendment
under *Human items* states; ruled on by its manager where named below. The approved text
is left verbatim above that amendment except one closed list: the hook shape
`hooks: [{...}]` in *Configuration* gains `expiry?: [HumanItemExpiryCondition]`, because
the task directs hooks take `expiry` and
`the_documented_human_items_configuration_is_the_public_shape` holds that list to
`HumanItemHook`'s own keys. These are the decisions the task left to the build, proposed
to the planner who owns the contract:

- **No record changes version.** `HumanItem`, `HumanItemInput` and the sample bundle stay
  at 1 and `HumanItemEventPayload` at 2. The store's rules refuse a field or variant a
  reader does not know (`deny_unknown_fields`, closed enums), so an older engine already
  refuses a record carrying `expiry`, `condition`, `checks`, `expired` or
  `human-item-expired`, as it refuses `choices`; a bump would make it refuse every record
  this build writes, an item with no expiry included, for nothing a reader gains.
- **The private read index moves to its version 3**, which keeps each run node's
  settlement word and each run's ending, so run and node conditions are read off the index
  with no subprocess. An index an earlier build wrote is rebuilt from the journal once.
- **The run-state words.** `ended` holds for `settled`, `ended failed`, `ended unfinished`
  and `ended stopped`, judged as the views and a run's end judge an ending (a stop
  recorded, or every node settled and the graph not waiting); `settled` holds once every
  node is `done`. A node "has a settlement of any outcome" once it is `done`, `failed` or
  `skipped`. The engine's own reasons read `its expiry time <at> was reached`, `run <run>
  settled`, `run <run> ended failed|unfinished|stopped`, `node <node> of run <run> settled
  <outcome>` and `the check <program> answered that the item no longer matters`.
- **Which condition an expiry names.** A sweep reads an item's time, run and node
  conditions first, in declared order, and runs its checks only when none of those holds;
  of several checks that hold in one sweep, the first in declared order is the one named.
- **Where `after_seconds` is resolved.** At the store's raise for `raise --input` and a
  phase hook, so raising a phase again re-arms its moment. For a human node, against the
  existing item's `created_at` when its item is raised again by a later driver, so adopting
  a run moves no deadline; a raise with the same resolved conditions answers the item as it
  is. A design review's replacement carries the obsolete task's conditions.
- **The check record** is `checks.json` beside the journal, claimed and written under the
  store's index lock (`index.lock`), the lock every reader takes. A claim lapses at its
  check's timeout plus a 5-second grace. Its entries are keyed by item and condition index
  and fingerprinted by the condition, so a raise that replaces an item's conditions never
  reads the old check's runs as the new one's. `last_run_at` is when the run was claimed.
- **What a check's output past 64 KiB reads as.** `its output was not one JSON object with a
  boolean "expired": it printed more than the 65536 bytes the engine reads`; the engine keeps
  draining the pipe so the check is never held writing until its timeout. A check that
  exits other than 0 says `the check exited with status N`; one stopped by a signal, `the
  check was stopped by signal N`.
- **A driver's pass** sweeps host-wide, reading only the runs an open item's condition
  names, and is not throttled away when its own run's statuses changed since the last pass.
  Its loop wakes at the earliest pending time, a check falling due, or a live claim lapsing,
  never sooner than its quarter-second look. A human step its own sweep expired is queued at
  once; one of another run is released through that run's commands, as a resolver's is.
  A driver retained to wait on a decision sweeps as its wait begins and wakes at that same
  earliest moment, so an expiry releases a human step the run waits on with nobody adopting it.
- **What an absolute `cwd` is.** One rule on every platform the engine ships for, the schema's
  `^(/|\\|[A-Za-z]:[\\/])`: a leading `/` or `\`, or a drive letter, a colon and either
  separator. A host's own `Path::is_absolute` is not used, because a Windows engine reads
  `/srv/build` as relative to its drive and would refuse an item a POSIX host raised.
- **A watch sweeps once, before it looks for what is pending**; a store the sweep cannot read
  is said on stderr and the watch goes on, so delivery reports what it finds there itself.
  A read whose sweep cannot write an expiry a holding condition owes refuses — `query`, `show`
  and `expire_due` answer the journal's refusal as a Conflict, so `list`, `report` and `show`
  exit nonzero — rather than answer the item open; a driver's pass and a watch say it on
  stderr and go on, and the next sweep writes it.
- **Notes stay for completed and dismissed items**; an expired item takes none.
- **The projection proof** (manager ruling `a0`). The task named the local store plugin; the
  linked `onetaskgraph-local-md` 0.14.17 cannot bind a projection, since its created task
  carries no canonical URL and `Engine::project_human` refuses a binding without one. The
  expired task is proved closed `NOT_PLANNED` and `Canceled` through the same real
  `Engine::project_human` path with the `github-projects` plugin against the repository's
  GitHub loopback; a follow-up against onetaskgraph records the plugin's gap.
- **A blank printed reason** reads as absent (manager ruling `a13`, carried by the task).

`human-attested` carries the item's `HumanItemResolution`, which gains the optional
`condition`, so the events bundle moves to a new minor: a stream an earlier build wrote
still validates, and the document an attestation's resolution is held to now names it.

**Ruling:** the task of node `engine-expiry` directs the contract; its manager ruled `a0`
(the projection proof above) and `a13` (a blank printed reason is absent). The rest awaits
the planner who owns the contract.

```json
{
  "bundle_versions": {"events": "2.7.0"}
}
```

## 164. A node that lands nothing may depend on a preserve node (amends 112) — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment the task
of node `engine-direct-on-preserve` directs** to the plan-schema paragraph entry 112
states, which `docs/contract.md`, `README.md`, `Node::publish`'s docs and entry 112's
own copy carry word for word (`preserve_stacking_prose_is_the_contract_at_every_documented_surface`).
One sentence is added after the `depends_on_preserved` refusal: a node that lands nothing —
a direct node, a `kind: human` or `kind: command` node, or an `expects_no_diff` node, the
same list `publish: "preserve"` is refused on — may depend on a preserve node as an
ordering edge. `depends_on_preserved`'s reason holds only for a node that lands work; such
a node is dispatched after the preserve node settles, starts from no kept branch, and
gives the preserve node no stacking ancestry, since a preserved settlement records no
landing and stacking reads only preserve-to-preserve base chains. A landing node with
that edge is still refused at load and every live edit.

This is a compatible relaxation: schema version remains 3 and no serialized shape
changes. Released engines through v0.118.0 refuse the edge with `depends_on_preserved`.
`a_node_that_lands_nothing_is_ordered_after_kept_work_it_depends_on` and
`a_live_edit_may_order_a_node_that_lands_nothing_after_kept_work` in
`tests/e2e/publish_preserve.rs` hold it through the binary.

**Ruling:** the task of node `engine-direct-on-preserve` directs the amendment; it awaits
the planner who owns the contract.

## 165. A node's changed dependencies, its provenance, and authored values kept through the write-back — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided beyond
the two amendments it records** — *A node reads which of its dependencies changed since it last
settled `done`* and *A launch leaves every value the plan authored as authored* — for the engine
change request that lets a host adopt the engine's redo in place of its own per-task fingerprints.

- **A result is named by the run that wrote it.** A dependency's result is the `run` its standing
  settlement names, not a digest of the settlement: the store's copy of a settlement is not the
  journal's (`remote` is added by the writer that pushed the branch, and `continued` is
  removed), so a digest would read a continued, unchanged dependency as changed. The name is the
  run's `public_id`, so a store not declared private never carries a run id it would not
  publish, and a reading of a continued node names the run by what the store holds. A node that
  settles twice in one run names that run both times; a dependent compares results only across
  runs, at a launch, so it never needs to tell them apart.
- **`changed_dependencies` is read against the launch's record.** It names what changed since the
  node's last `done` settlement *before this run*, so it reads the same while the node's dispatch
  runs and after it has settled `done` — which is when a reader of the ended run asks why it was
  redone. A dependency with no standing settlement in the run yet, being redone, reads as changed.
- **The record outlives a redo on the task, not the settlement.** A redone node's stored
  settlement is cleared by the write-back while it is redone, as before: keeping it would let a
  run stopped mid-redo be continued by the next launch as though the redo had finished. The
  record of what its last `done` consumed is kept beside it, under the projection-only
  `onepipeline.inputs`, so the next launch dispatches the node again — it holds no settlement, so
  the launch record's `redone` does not list it — and the node still reads exactly which
  dependencies changed. `tests/e2e/redo.rs`'s
  `a_redone_node_reads_which_of_its_dependencies_changed_since_it_last_settled_done` holds that
  case, a stopped run between the redo of a spike and its dependent's settlement, through the
  binary.
- **A dependent whose stored settlement is still `done` over a dependency an earlier run settled
  again is redone**, as `dependent` of that dependency. No verb of this build leaves that state —
  a redone node's dependents are redone with it, and their settlements are cleared while they
  are — so it is the rule for a store an earlier build, a host's own tool or a lost write left
  so, and `continuation::tests::a_done_node_whose_dependency_settled_again_since_is_redone_as_its_dependent`
  holds it. Reusing `dependent` rather than adding a reason keeps the launch record's `redone`
  shape, and the `Redone`/`RedoReason` types, as they shipped.
- **An export edge's private end is never named.** A public consumer's `inputs` leaves out the
  private dependency an export edge brings it, so its settlement and its `onepipeline.inputs`
  name nothing of the private side (`publication_boundary`'s
  `every_public_surface_of_a_mixed_run_names_nothing_of_its_private_side` holds it). So the
  launch compares only the dependencies a record names; the reading still names an unnamed one
  as changed, the conservative answer for a reader who cannot be told more.
- **`run-reading` moves to schema version 4.** `provenance` and `changed_dependencies` are both
  omitted where empty, so a reader that ignores unknown fields reads the document as before; a
  reader holding it to its exact field set and version updates with it, as the contract says.
- **Authored values are found by difference, not by a list of keys.** The launch serialises each
  node before and after its graph references are resolved and records every string the
  resolution rewrote, so the keys kept as authored are exactly the ones the loader resolves —
  today a node's `agent_graph` and each of its steps' `agent_graph` (`driver::resolve_node_graphs`)
  — and a key it comes to resolve is covered with no change here. A lineage head a retry added
  carries its root's resolved values, so the root's record answers for it.
  `tests/e2e/redo.rs`'s `the_writeback_leaves_every_resolved_path_as_the_plan_authored_it` holds
  both keys through the binary.

`node-settled` gains the optional `run` and `inputs`, so the events bundle moves to a new minor:
a stream an earlier build wrote still validates, and the document a settlement is held to now
names both.

**Ruling:** the task of the node carrying this change directs both amendments; it awaits the
planner who owns the contract.

```json
{
  "bundle_versions": {"events": "2.8.0"}
}
```

## 166. A run waiting only on a person was owed a watch until it was closed — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the task of the node
`engine-human-wait-unowed`: `onepipeline unwatched`, and so `onepipeline stop-guard`, stop
counting a run as owed a watch while everything left in it waits on a person, and a live flow
while its open runs all do. The published `Unwatched` grows one field, `waiting:
Vec<UnwatchedRun>`, beside `reported` and `unresolved`.** This amends the rule entry 98 states
(*Owed until closed*) and the flow rule `docs/stop-guard.md` states, and changes neither verb's
flags, exit statuses or standard output.

**Why.** A planning flow now ends on a `kind: human` design approval, and a manager session
holding it kept re-arming 35-minute watches on a wait only that person can end — a wake every
watch, each one tokens, to find the run still waiting on the review. The person's open item and
the time since the run's last activity already say something waits for review; the stop guard
is what forces the watches, so the rule belongs in the verb it consults rather than in each
host.

**The rule.** A run the session owes and nothing watches is **waiting on a person**, and is not
reported, when all of these hold:

- its summary document is current for its journal (a document behind it may be behind the very
  dispatch that ended the wait);
- every status it carries is `done`, `waiting` or `blocked`, and it carries a `waiting` node —
  so nothing is dispatched, nothing can launch, nothing is held for a release, and with no
  parked, cancelled, failed or skipped node beside it every `blocked` node waits behind a
  person, which the document cannot otherwise say;
- nothing waits on its channel: no planner surface is unread, and no blocking one is
  unanswered, read or not — a blocking surface waits on the manager, not the person;
- each `waiting` node's human item is **open** in the host's item store.

A live flow nothing qualifying watches is waiting on a person when it has an open run, every
open run launched in it is waiting on a person, no landing of it is live, and nothing waits on
its own channel. A member whose settlement cannot be decided keeps the flow owed.

The standing is a function of the run's **present state** as its summary records it, and no
schema version moves for it (manager ruling a69). Each is owed again, by entry 98's rule and the
flow rule, the moment any of that stops holding — and every event that ends the wait does so
through the state it changes: the item answered, completed, dismissed or expired is no longer
open; a node attested, or added, that leaves a node able to launch, or a dispatch starting, is a
status other than `done`, `waiting` or `blocked`; a surface the manager has not read is unread.
So an event that changes nothing the manager could act on ends nothing: a node added behind the
person waits on the person too, and attesting another person's node that leaves only the first
person's node and what waits behind it leaves the run waiting on that person. A retry cannot
reach such a run: `retry` takes a running, failed or cancelled node and such a run holds none —
`reply` refuses one for the person's node and for a finished node alike, `not running, failed,
or cancelled`, and the run still waits — while a graph that settles failed retires the items
holding its work, and a retry elsewhere removes the node it replaces.

**What a caller sees.** Each such run or flow is one line in `unwatched`'s own columns —
`<RUN>` or `flow <ID>`, `WAITING`, why (the open item and the node it stands for, and for a flow
the run each waits in), and `no watch is owed until its item is answered, completed, dismissed
or expired, or anything else in it moves` — written on **standard error** after the unresolved
lines, so standard output keeps meaning "owed and unwatched" and is empty when nothing is, and
neither the status nor a stop-guard verdict moves. `stop-guard` writes the same lines on its
standard error, as it writes everything else `unwatched` would have. The SDK reads them as
`Unwatched::waiting`, sorted as `reported` is.

**Cost.** Entry 68's rule holds: no run's merged store is read. A run that would otherwise be
reported, and whose document already qualifies, has its channel and the host's human-item store
read; no other run pays anything more.

`tests/e2e/unwatched.rs`'s `a_run_waiting_only_on_a_person_is_owed_no_watch_until_its_wait_ends`
and `a_live_flow_whose_open_runs_all_wait_on_a_person_is_owed_no_watch_until_one_moves`, and
`tests/e2e/stop_guard.rs`'s `a_run_waiting_only_on_a_person_frees_the_stop_until_its_wait_ends`
and `a_flow_waiting_only_on_a_person_frees_the_stop_until_each_way_its_wait_ends` — one flow
per way its wait ends — hold it through the binary.

**Ruling:** the task of node `engine-human-wait-unowed` directs the change, and manager ruling
a69 fixes the standing to the run's present state; the public field awaits the planner who owns
the contract.

## 167. The marked bus copy re-decided against onemessagebus 0.11.2 — RESOLVED

**Ruled by the manager, and `docs/contract.md` edited to match.** This build links
`onemessagebus` 0.11.2, the release the `engine-startup` node adopts. The contract's marked copy
of the bus's envelope shape and filter grammar is re-decided against 0.11.2 with its wording
kept: its two statements of the release it was decided against name 0.11.2 where they named
0.11.1, and nothing else in either paragraph changes. Entry 153's statement that 0.11.1 has no
validators stands as written.

**Evidence.** The published 0.11.1 and 0.11.2 crate sources differ only in `src/schema.rs`,
beside their manifests and VCS stamps: 0.11.2 compiles a registered document's validator the
first time a payload is checked against it, rather than at registration, for every document of
the shape `schemars` generates. The envelope, the filter grammar, its parser and the wire are
0.11.1's unchanged.

**Ruling:** the manager ruled the 0.11.2 re-decision and these contract edits (ruling reference
`a21`, correlation `c-c3559f6f187ede169f8ef61dccbd2323`).

## 168. A node that stopped for review reads `in-review` on its plan's board — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the task of the node that links
the plan store's `in-review` status category (onetaskgraph 0.16.0): the settlement write-back
shows a node that stopped for review in its board's review column, a launch config chooses
what a draft waiting on its author shows as, and the published status vocabulary gains
`in-review`.** The contract names the words a settlement is projected under; this adds one.

**What counts as stopped for review.** A node that settles `done` with its landing `unlanded`
and one of these outcomes:

- `change-open` — the change request was lifted and left for someone to merge;
- `change-review-draft` or `change-review-draft-unchecked` — kept as a draft for its user's
  review;
- `change-draft` — a node the plan declared `draft: true`, left as a draft for a person.

The first is always shown in the review column. The other three are a draft waiting on its
**author**, and a team reads a review column two ways — someone other than the author may review
now, or the work is finished and its author reviews next — so each shows what the launch says.

**What the board shows for each outcome.**

| the node settled | a board with a review column | a board without one |
| --- | --- | --- |
| `change-open`, unlanded | `in-review` | `done` |
| `change-draft`, `change-review-draft`, `change-review-draft-unchecked`, unlanded, under `author_draft: in-review` (the default) | `in-review` | `done` |
| the same, under `author_draft: in-progress` | `in-progress` | `in-progress` |
| `complete-but-draft`, `complete-but-held` | `in-progress` | `in-progress` |
| `merged`, `queued`, `no-changes`, `preserved`, or any outcome once landed | `done` | `done` |

The word written is `in review`, of category `in-review`, beside the words the projection already
writes; `onepipeline.projected_status` carries it, and a launch reads it back as it reads every
other word. A board has a
review column where the linked store's `Engine::maps_status(<the home's source>, ItemKind::Task,
StatusCategory::InReview)` answers `true`: a folder of Markdown's shipped vocabulary has one, a
GitHub Projects board ships none and has one only where its `status_mapping` names `in-review`,
and a Linear source likewise. The write-back asks once per store it opens, before the
settlement's one write, so a board without the column takes `done` in that same write: one store
operation either way, never a refused write and a second. Nothing polls the host for a merge:
once the run records the node's landing as `landed` — a `node-landed` record, or a `settle`
naming a landing — the next write-back writes `done`. The node's own state stays `done`
throughout, so its dependents proceed and the run's hooks fire as before.

**The setting.** The launch config gains `writeback` at **schema version 16**, refused by name in
a document declaring an earlier one:

```yaml
schema_version: 16
writeback:
  review_stop:
    author_draft: in-review      # or in-progress
  sources:
    <source>:
      review_stop:
        author_draft: in-progress
```

`writeback.sources.<source>.review_stop.author_draft` wins over `writeback.review_stop.author_draft`
for a plan homed in that source, in either direction; a config naming neither reads as
`in-review`; any other value refuses the config as it loads, naming the key. It is a block
beside the flat `writeback_item_budget` rather than a renaming of it, so every config already
written reads unchanged. The library carries it as `LaunchConfig::writeback`, a
`onepipeline::filter::WritebackConfig { review_stop, sources }` of `ReviewStop { author_draft }`
and `WritebackSource { review_stop }`, with `AuthorDraft::{InReview, InProgress}` and
`WritebackConfig::author_draft_for(source)`. The block is retained in the launch record as
`writeback`, omitted when empty, and replayed by `adopt`, which reads no launch config.

**Everywhere else a task's status is read.** The launch partition withdraws only a `cancelled`
task, so an `in-review` task is a node; a relaunch continues it from its
`onepipeline.settlement` rather than dispatching it again; and a refresh of the plan from its
board — the store's `project copy --update-fields status` back to its authoring source, with
every key `plan writeback-keys` names set to null — carries `in-review` as it carries every
other status, and the refreshed plan launches with the task kept as a node.

**What breaks for a dependent.** The linked store's public `StatusCategory` gains `InReview`, so
an exhaustive match over it in a consumer of this crate stops compiling until it names the new
variant. The published events bundle embeds that vocabulary, so it moves to a new **minor**: a
stream an earlier build wrote still validates, and a status of `in-review` is one the bundle now
names. `LaunchConfig` and `LaunchRecord` each gain a public field, so a consumer building either
by struct literal names it.

`tests/e2e/review_stop.rs` drives the review drafts, the settle that lands one, each setting, a
board without the column, a Linear home's review state and a replan refresh through the binary;
the `change-open`, `merged`, unchecked-draft, `complete-but-draft` and relaunch journeys of
`draft_lifecycle`, `readjust`, `adoption` and `continuation` read their boards too. No journey can
reach `queued`: the linked `onevcs` answers no real publication with it — a `change-auto`
publication waits in `await_the_merge` until it lands or fails, and `change-direct`'s
`merge_or_find_merged` turns an accepted-but-unmerged answer into a failure — so
`src/writeback.rs`'s decision-table test holds that it reads `done`.

**Ruling:** the task of the node carrying this change directs it, and the user chose the
setting and its default (`in-review`); the contract text awaits the planner who owns it.

```json
{
  "bundle_versions": {"events": "2.9.0"}
}
```

## 169. Acceptance criteria that name their verifier — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided beyond
the amendment it records** — *Acceptance criteria that name their verifier*, on the manager's
rulings `a0` and `a1` of the plan's first planning run, `a0` of its revision and `a2` of its
second revision.

- **The store moves to onetaskgraph 0.17.4**, the release that adds the list item type `any`
  refined by the variable's `schema`. It is breaking for `ItemType::Any`, and for what this crate
  re-exports from the family (`onepipeline::human_items::Priority`, `taskgraph`'s `config`).
- **The base's template digest moves, its bodies do not.** Every answer written before renders
  byte-identical, so no stored body digest moves; the base's own source changed, so C7's
  `require_rendered` reads a task rendered before this release as `template changed since
  rendering` until it is rendered again.
- **An empty string is no longer a criterion.** The entry schema requires every value non-empty,
  so `acceptance_criteria: [""]`, which the earlier base rendered as a blank item C6b then
  refused, is now refused by onetaskgraph before anything renders.
- **C6a holds an override to exactly the base's entry schema**, not only to `items: any`: an
  override may redeclare a variable's `schema`, and one that widened or narrowed it would admit
  answers the reading was never written for, so it is refused as `acceptance_criteria not a list
  of criteria`. onetaskgraph takes a redeclared variable's `schema` from the nearer file, so an
  override that redeclares `acceptance_criteria` — with a `default`, say — restates the base's
  schema verbatim or is refused, the refusal naming that fix — restate the declaration, or drop
  it — by the manager's ruling `a0` of this node's run; one that does not redeclare it inherits
  the whole declaration.
- **`### Judge-verified` is rendered where the group renders an item**, an extending override's
  `more_criteria` items included: the base renders `more_criteria` into a variable first and
  asks whether it is empty, so a list holding only `merge-path` entries beside derived budget
  criteria still heads those criteria. Where the list holds only `merge-path` entries and no
  override adds any, the section opens directly with `### Merge-path-verified`.
- **What an item is, to the reading.** An item is a list line (`-`, `*`, `+`, `N.` or `N)`) no
  deeper than the item before it; every deeper non-blank line, a nested list line included,
  continues it, with the item's indent and two spaces removed, so a criterion rendered across
  lines reads back as it was answered. A merge-path-verified item's last line is its `Check:`
  line, and an item whose last line is not one well-formed `Check:` line — or that has nothing
  but it — is `merge-path-verified criterion names no check`. A whole-line bold label other than
  the two group labels, inside an amendment, ends its merge-path-verified group, as any other
  sub-heading ends the task's.
- **An amendment is held as it renders.** Its structural rules read the clauses the dispatch is
  handed under `### Amendment`, so a merge-path-verified paragraph that rendering turns into a
  clause with no `Check:` line is refused, and what the judge reads is what was checked. Plan
  load holds a node's stored amendment to them as well as `plan check`, refusing it under the
  field `amendment`, since a plan whose stored amendment breaks them would otherwise dispatch.
- **`plan check` reports the merge-path rule as engine refusals**, one per criterion, under the
  field that states it (`task`, `steps` or `amendment`), after the release-adoption refusals. A
  node whose host could not answer is an `unrunnable` entry whose `check` is `onevcs` and whose
  `stderr` reads `node '<id>': not answered: …`, which exits 2 as an unanswerable check does,
  while every registered check still runs.
- **A live edit is held where it compiles**, wherever the run's graph-validation context is
  present — the reply's checking pass and the pass that applies it alike — so an edit stating a
  merge-path-verified criterion asks the host each time it is compiled. The first finding
  refuses the edit; an unanswered one says to send it again once the host answers. A `note`'s
  refusal is spelled `note: node '<id>': criteria groups are stated in a task or an amendment,
  not in a note`.
- **`pre-push` is the hook's whatever the publication.** A checkout whose coverage onevcs reports
  as a pre-push hook runs `pre-push`; an identity publishing through a change request runs its
  base's required checks as well, read even where the hook covers the checkout. An identity
  onevcs does not host contributes no required checks.
- **The scope given to onevcs** names each wanted repository by its identity key without its
  host (`owner/name`); every other repository the audit lists is refused a host and so asked
  nothing, its unreadable answer ignored.
- **The judge's instructions are placed over the whole composed section.** One merge-path-verified
  group anywhere in it — the task's or the amendment's — instructs every group, an unheaded
  judge-verified group taking its instruction as a paragraph of its own ahead of its first
  item; a section holding none is left byte-identical.
- **`plan task` composes through the dispatch's own composition**: a direct node's task, or a
  lifecycle node's first agent step, or the step `--step` names; the boundary section of a mixed
  plan is included, since it is a fact of the plan at rest. `--step` on a direct node, an unknown
  step and a human step are refused.

**Ruling:** the task of the node carrying this change directs it; the contract text awaits the
planner who owns it.

## 170. A label value holds any run id — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment the task of
node `op-label-cap` directs** to the *Run labels and grouping* paragraph, whose `VALUE` was
one line of 1 to 64 Unicode characters. Run ids minted from a plan's title are routinely
longer — 99 characters for a run on this host the day it was written, 127 the longest — so a
run launched for such a run could not carry `parent=<its id>`, and the browser view, which
nests a child under its parent by that label, left it unnested.

- **The bound is 255 characters**, the longest run id the engine can mint. `mint_run_id`
  applies no length of its own, so the bound is the one the runs root already applies: a run
  id is one directory name, which `NAME_MAX` on Linux and macOS and a path component on
  Windows hold to 255. It is one constant beside `is_valid_run_id` (`ledger::MAX_RUN_ID_CHARS`,
  crate-private), so the refusal's message names it.
- **Everything else is unchanged**: a value is still at least one character and one line, and
  the refusal keeps its words with the new number. Every value accepted before is accepted
  now, and a `labels.json` or `launch.json` written under the 64-character rule reads
  unchanged.
- **`labels.json` moves to `schema_version` 2, written only where it must be.** Released
  engines through v0.123.0 read version 1 alone and refuse a value of 65 to 255 characters,
  so a record carrying one is a new version of that record. An overlay is written at the
  lowest version that holds it: 1 while every value fits 64 characters, so those engines keep
  reading every overlay they could, and 2 only where a value is longer, which they refuse by
  its version. This build reads 2 and 1, refuses a version-1 overlay holding a longer value
  (`labels schema_version 1 holds label values of 1 to 64 characters; …`), and refuses any
  other version naming the two it reads.
- **`summary.json` moves to summary schema version 12 on the same terms**, as the repair
  dispatch of node `op-label-cap` directs: a summary holding a label value past 64
  characters is written at 12, which a build reading 11 alone refuses by number and folds
  rather than failing on one of its values, and every other summary is still written at 11
  (`summary::summary_version_for`). 12 is 11's shape, so this build reads both; the public
  `views::SUMMARY_SCHEMA_VERSION` stays 11, the version the contract names, and 12 is
  crate-private. A served summary states the version its effective labels need, so an
  overlay that lengthens a value serves 12 over a stored 11.
- **`launch.json` gains a version on the same terms.** It declared none; a record whose
  values all fit 64 characters still declares none and reads as version 1, byte for byte as
  earlier releases wrote it, and one holding a longer value declares `schema_version: 2`
  (`ledger::launch_version_for`). This build reads both and refuses any other version at the
  read. Earlier engines do not refuse unknown launch fields, so they meet a version-2 record
  as they always would have, refusing its long value. Goldens: `tests/golden/launch-v2.json`
  and `tests/golden/run-summary-v12.json`. The planner may prefer always writing the new
  versions; this entry does not propose it.
- `a_child_run_labels_a_parent_whose_id_is_as_long_as_any_minted`,
  `a_label_value_past_the_longest_run_id_or_on_two_lines_is_refused_naming_the_bound` and
  `a_labels_overlay_written_under_the_64_character_rule_reads_unchanged`,
  `a_labels_overlay_is_written_at_the_version_its_values_need_and_round_trips`,
  `a_labels_overlay_at_schema_version_2_reads_unchanged`,
  `a_run_summary_is_written_at_the_version_its_labels_need_and_read_at_either`,
  `a_launch_record_declares_the_version_its_labels_need_and_an_unsupported_one_is_refused`,
  `summary_goldens_at_11_and_12_are_read_by_runs_and_an_unsupported_version_is_folded` and
  `run_labels_refuse_invalid_inputs_by_name` in `tests/e2e/dispatch.rs` hold it through the
  binary, reading a `labels.json` the released 0.121.0 binary wrote
  (`tests/recorded/run-root/run-labels/overlay-0.121`) and one this build wrote at version 2
  (`overlay-v2`), and refusing a version 3 and an over-long version 1.

**Ruling:** the task of node `op-label-cap` directs the amendment; it awaits the planner who
owns the contract.

## 171. A plan's edits carried onto the work it already holds — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided beyond
the two amendments it records** — *A changed draft is reworked in place, and a launch carries a
plan's edits onto the work it already holds* and *A withdrawn node's draft is closed, and a
withdrawn task put back is new work* — on the manager's rulings `a0`, `a1` and `a13` of this
node's run and the user's rulings that a landed node's edit is a follow-on change and that a
closed draft's branch is deleted.

- **The dependencies move.** `onevcs` 0.70.0 (`SessionRequest.worktree_of`,
  `Session.worktree_reuse`, `close_change`) with `onevcs-testing` 0.22.0 beside it, and
  `oneagentgraph` 0.14.0 (`run::Request.continues`, the `conversation-continued` envelope); the
  `onejudge` and `oneharness-core` requirements already name the releases those link (0.24.1 and
  0.36), so they do not move. A consumer building `SessionRequest`, `Session` or
  `oneagentgraph::run::Request` by struct literal names the new fields.
- **What a launch decides about a carried-on node is kept in its record.** The launch record
  gains `carried`, by node id, omitted when empty: for each node redone because its task changed
  that is a draft reworked in place or a follow-on change, the `## Task change` section up to the
  net diff, the change request a draft republishes onto, and the earlier session and graph run it
  continues — or why it continues none. Composed once, at the launch, from the store and this
  host's runs root, and replayed by `adopt`, which reads neither. `redone` keeps the shape the
  amendment names; `carried` is beside it rather than in its entries.
- **The net diff is read in the dispatch's own session.** A draft reworked in place opens its
  session in the lifecycle before its first step, as a restack's first attempt does, so the
  section can give the branch's net diff as that session holds it; its steps run in that
  worktree. A merge its open stopped on is handed to its first step as the executor hands one.
- **An in-place republication's outcome.** It adopts its change request as a rework's
  replacement does, so its checks' verdict is deferred to the next read and it settles
  `change-review-draft-unchecked`; a later edit reworks a draft so settled in place too.
- **`continues` reaches the graph run without changing the executor seam.** `DispatchRequest`
  is the contract's, so the lifecycle names the conversation a node's worker dispatches continue
  on a process-wide record the in-process executor reads, keyed by run and node, cleared when the
  attempt ends; a drafting or reply graph continues none. A retained graph launch spells it
  `--continues <run> [--compact-above-tokens <n>]`, as `oneagentgraph run` does, on this build's
  hidden `drive` verb too.
- **The earlier graph run is read off the relayed envelopes.** The settling run's journal already
  records, beside each dispatch, the `run_id` the graph's own envelopes carry for the node's
  worker, so no new record is written for it; a journal whose event filter kept the graph's
  envelopes out names none, and the redone draft starts fresh, saying so.
- **A retry is a `retry` replacement, and it takes the rework its lineage began at.** A redone
  draft's worker that fails settles the node `failed`, as any worker failure does; what retries
  it is a `retry` naming a replacement. That replacement — pinned to the branch the failed
  attempt preserved — is carried on exactly as the node it replaced: the same `## Task change`
  on its task, the same change request adopted, the same earlier session named as `worktree_of`
  and the same earlier graph run continued, compacted again above the threshold. Only a draft
  reworked in place is so inherited; a follow-on's replacement is new work as before.
- **The follow-on's and the restored task's branches are named apart.** Each proposes its
  branch template's name with `-follow-on` or `-restored` after it, so the fresh branch is never
  the landed or deleted one by name — which a closed change request on the host still names.
- **A clean restack carries its `inputs` onto the board.** A restack that left its draft where it
  was writes nothing else to the board, as before; its record of each dependency's result now
  moves with it, so the next launch does not redo a draft restacked onto a reworked parent as
  that parent's dependent.
- **A draft is restacked through a draft restacked.** A draft stacked on a restacked draft is
  restacked too, attributed in `restacked` to the draft reworked in place its stack reaches.
- **The withdrawal record is the launch's write.** A withdrawn task is no node, so no lineage of
  the run projects it: the launch writes `onepipeline.withdrawal` on the task itself, through the
  store's one-key metadata write (store operation `task-metadata-set`), right after the close. A
  close that succeeded and a record the store then refused is said on stderr, and the next
  launch's close of an already closed change request records it.
- **A landed withdrawn node's entry names every landing reference recorded** (ruling `a13`): a
  change that landed through its change request settles naming no URL in this build, so its entry
  carries `landing_commit` from the task's `onepipeline.landing_commit`, beside `change_url`
  wherever one is recorded; a withdrawn node recording neither has no entry.
- **The refusal names every dependent at once.** The read collects each remaining task's edge
  onto a withdrawn one across the whole project before refusing, rather than stopping at the
  first.
- **The doubles.** The repository's `gh` double takes a close — the reason posted as a
  conversation comment, and `PATCH state=closed` — and refuses one on `gh.close.fail`; its
  `oneharness` double answers `session context` and `compact` in the core's own types, names its
  turn control and session in its report as the real CLI does, and refuses one agent turn on
  `harness.rejects-once`.
- **The event vocabulary moves to a new minor.** `conversation-fresh` is a new kind of this
  library's own, so the published bundle moves to `2.10.0`: a stream an earlier build wrote still
  validates.

The launch config gains `resume_compact_above_tokens` at **schema version 17**:

```yaml
schema_version: 17
resume_compact_above_tokens: 120000
```

**Ruling:** the task of the node carrying this change directs it; the contract text awaits the
planner who owns it.

```json
{
  "bundle_versions": {"events": "2.10.0"}
}
```

## 172. The plan-edit hook judges a stored record beside its plan, and `plan review` — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording what this build decided beyond
the amendment** *The plan-edit hook judges a stored record beside its plan, and reviews a plan
before launch*, which the task of node `op-plan-review` directs.

- **The review op is declared beside the live ops, not among them** (manager ruling `a0`).
  `plan_edit_hook_ops` stays the four ops a live edit offers, which
  `tests/e2e/plan_edit_hook.rs` holds equal to what live edits really offer; `review` is
  declared by `plan_edit_hook_review_ops` and the example `plan_edit_hook_review_document`.
  `tests/contract.rs` holds both lists to `onepipeline::filter::PLAN_EDIT_HOOK_OPS` and
  `PLAN_EDIT_HOOK_REVIEW_OPS`, and every example document's keys, at every level, to
  `plan_edit_hook_document_fields()`, which serializes the types a hook is handed.
- **Withdrawn is the cancelled category, whoever cancelled it.** The load keeps a task the
  engine closed itself — cancelled by a run, not a person — as a node; `context.tasks` leaves
  it out with every other task in the cancelled category, and every edge touching it, so the
  context names only work that is open or done.
- **A live edit reads the store once per reply**, at the first node offered, from the store the
  launch record's directory configures, and judges every node of the reply beside that one
  read. `record` is the task the read holds for the node, so an `add` or a `retry`'s
  replacement — which no task carries yet — reads `null`.
- **The open tasks are the load's, each checked by the engine's own check.** Rather than a
  second listing of the project beside the plan's read — which a task filed between the two
  would split, offering a record the context never showed — the verb takes the tasks the load
  holds whose status category is neither done nor cancelled, in the order the store listed
  them, and asks the linked engine's `check_attestation` of each: the same set and order
  `onetaskgraph project attestation check --tasks --not-status done --not-status cancelled`
  answers, judged by the same check.
- **One exclude set for both records.** A pass is attested leaving out every key `plan
  writeback-keys` names in either list, task and project alike, which is the set a host passes
  `onetaskgraph task attest --exclude` today; an attestation's own validity is checked against
  the exclusions it recorded, so a record a host attested with that set reads valid here.
- **An attestation that could not be recorded** after a pass stops the review: nothing more is
  offered, the records reported so far are printed, the store's refusal goes to stderr, and the
  verb exits 2. That record carries no outcome line, since none of the four names it.
- **Exit 2 before any record** — a kind or label the linked engine refuses, a plan the loader
  refuses or cannot read, no hook — prints nothing on stdout, `--json` included; the reason is
  on stderr as every other refusal of this binary is.
- **A record needing review after an unjudged one is not offered and not listed**, save the
  project, which reads `not offered <id>: a record of the plan was not judged` (or `… a task of
  the plan was refused` after a refusal). `reviewed <N> records` counts the records offered to
  the hook.
- `tests/e2e/plan_review.rs` drives the verb over a `local-md` plan through the compiled
  binary and checks each attestation through the linked `onetaskgraph` engine;
  `a_hook_reads_the_record_and_the_plan_as_loaded_for_a_review_and_a_live_amend` in
  `tests/e2e/plan_edit_hook.rs` reads both documents back.

**Ruling:** the task of node `op-plan-review` directs the amendment, and manager ruling `a0`
the split of the ops; it awaits the planner who owns the contract.

## 173. Each task of a plan-edit hook document's `context` names its repository — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording an additive field on the
amendment** *The plan-edit hook judges a stored record beside its plan, and reviews a plan
before launch* (entry 172), which the task of node `op-context-task-repo` directs.

- **`context.tasks[].repo`** is the task's node `repo` exactly as the plan composes it at rest —
  the value `node.repo` holds in the document whose record is that task: a hosted
  repository's normalized identity `host/owner/name`, or the local checkout
  `onepipeline.repo` names — and `null` for a task naming no repository, a direct or
  `kind: human` node. It is on every document that carries `context`, `op: review` and every
  live op alike, so a hook learns every repository the plan changes from the one document it
  reads, with no store read of its own.
- **Additive:** `schema_version` stays `1`, and every other field keeps its shape and meaning;
  a hook ignoring `repo` behaves as before. The example documents of the `generic_primitives`
  block carry it, and `tests/contract.rs` holds them to `plan_edit_hook_document_fields()`.
- `a_hooks_context_names_each_tasks_repository_as_its_own_document_does` in
  `tests/e2e/plan_edit_hook.rs` reads it back from a `review` and a live `amend` over a plan
  naming a hosted repository, a local checkout and none.

**Ruling:** the task of node `op-context-task-repo` directs it; it awaits the planner who owns
the contract.

## 174. A retained launch hands its task over in a file — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** *A retained
launch hands its task over in a file*, which the task of the node delivering onepipeline#774
states as its contract.

- **`onepipeline drive`** takes `--task TEXT` or `--task-file PATH`, exactly one of them,
  refused by the parser otherwise; the file is read as UTF-8, and an unreadable or non-UTF-8
  one is refused naming its path. Both forms hand the members the same text.
- **`onepipeline::cli::DriveArgs`**, a public struct, changes shape: `task` becomes
  `Option<String>` and `task_file: Option<PathBuf>` is added. The change is announced as
  breaking (`fix(drive)!`).
- **Every retained launch** writes its task to a file in a directory of its own and passes
  `--task-file`, to this build's `drive` and to the `ONEPIPELINE_ONEAGENTGRAPH_BIN`
  override's `run` alike; the directory is removed when the launch ends.
- The journeys beside the retained-driver tests in `tests/e2e/dispatch.rs` drive a 200 KiB
  task through both binaries, and `drive`'s two forms and its refusals.

**Ruling:** the task of the node delivering onepipeline#774 directs it; it awaits the planner
who owns the contract.

## 175. A `retry`'s plan-edit hook document names the node it replaces — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording an additive field on the
amendment** *The plan-edit hook judges a stored record beside its plan, and reviews a plan
before launch* (entry 172), which the task of node `op-retry-hook-names-replaced` directs.

- **`replaces`** is written on a `retry`'s document alone: the id of the node the retry
  replaces. That document's `context` leaves the replaced node's task out, with every edge to
  or from it and every `depends_on` entry naming it, as a withdrawn task's are; every other
  task is listed as before. Without it a hook judging the replacement beside the plan read the
  failed node's task as another open task identical to the retry, and refused it as a
  duplicate.
- **Additive:** `schema_version` stays `1`. An `add`'s, `requeue`'s, `amend`'s and `review`'s
  document carries no `replaces` and is byte for byte what it was. The `generic_primitives`
  block gains `plan_edit_hook_retry_document` and `plan_edit_hook_retry_fields`;
  `plan_edit_hook_document_fields()` now declares `replaces`, and `tests/contract.rs` holds the
  `amend` and `review` examples to the declared fields less it and the `retry` example to all
  of them.
- `a_retry_names_the_node_it_replaces_and_its_context_leaves_that_task_out` in
  `tests/e2e/plan_edit_hook.rs` reads it back from a live `retry` judged in one reply beside an
  `amend`, and holds an `add`, a `requeue` and that `amend` to the document they always were.

**Ruling:** the task of node `op-retry-hook-names-replaced` directs it; it awaits the planner
who owns the contract.

## 176. A launch-recorded hook has a journalled migration — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** *A
launch-recorded hook has a journalled migration*, which the task of the node delivering
onepipeline#1656 states as its contract.

- **`onepipeline hook migrate <RUN> --hook <NAME> --to <COMMAND> --reason <TEXT>`** is a new
  verb group of the binary, so **`onepipeline::cli::Command`**, a public exhaustive enum,
  gains `Hook(HookCommand)`, and `cli::HookCommand`, `cli::HookMigrateArgs` and
  `cli::LaunchHook` are added. The change is announced as breaking (`feat(hook)!`).
- **`<NAME>`** is one of `node_validator`, `envelope_reviewer`, `success_hook`,
  `failure_hook`, `dispatch_env_hook` and `plan_edit_hook`, spelled as `launch.json` spells
  each. `envelope_reviewer_bar` is a fingerprint command rather than a hook, and is not one.
  A migrated `plan_edit_hook` keeps the launch's `timeout_seconds` and runs the replacement
  with no arguments, as every other hook is spawned.
- **The SDK** gains `verbs::migrate_hook(&RunPaths, LaunchHook, &str, &str, Duration) ->
  Result<HookMigration>`, rendered by `render_migrated_hook(&HookMigration) ->
  Result<String>`; `HookMigration` is `Recorded(MigratedHook) | Requested { request }`.
- **The channel** gains the op `migrate-hook` (`channel::Command::MigrateHook`, a public
  exhaustive enum, and `channel::layout::Op::MigrateHook`, with `Op::ALL` now 21 long): the
  verb's request on a driven run's command queue, which the driver applies as the run's single
  writer. Any other route that carries it — a `reply`, an envelope beside other commands — is
  refused by `edits::compile` naming the verb. The published planner-channel document moves to
  `3.1.0`: a channel directory `3.0.0` wrote still reads.
- **The event vocabulary** gains `hook-migrated`, whose payload is `agent.pipeline.hook-migrated@2`
  in the registry: `hook`, `from`, `to`, `reason`, `at`, `author`, `provenance` (always
  written) and, where a driver appended it, `envelope`. The published bundle moves to `2.11.0`:
  a stream an earlier build wrote still validates.
- **The checkpoint** moves to schema version **17**, because the fold keeps each hook's latest
  migration.
- **`status`** prints one line per migrated hook — `hook <name>: <command> — migrated <at>:
  <reason>` — and nothing for a run whose hooks are all its launch's own.
- `tests/e2e/hook_migration.rs` drives every hook's migration, the refusals, a driven and an
  undriven run, a migration racing an edit, and a fresh driver's replay.

**Ruling:** the task of the node delivering onepipeline#1656 directs it; it awaits the planner
who owns the contract.

```json
{
  "bundle_versions": {"events": "2.11.0", "planner_channel": "3.1.0"}
}
```

## 177. A retained launch's task file has no name on disk once its child exists — OPEN

**Proposal to the planner who owns `docs/contract.md`, amending the amendment** *A retained
launch hands its task over in a file* (entry 174), which says the file is written "in a
directory of the launch's own" and "is removed with that directory when the launch ends, never
before". A launcher killed outright runs no removal, so that wording left the task — and,
since 0.126.0, a shared `onepipeline-task` directory — in the host's temporary directory for
every launch whose driver was signalled or killed. The task of the node that fixes that leak
directs this, and the manager's ruling `c44.0` holds that the criterion is the launch never
being without its complete task, not the file staying on disk, provided nothing reads the
file again.

- **Unix:** the file `<temp dir>/onepipeline-task-<pid>-<n>.md` is written and **unlinked
  before the child is started**, and `--task-file` names `/dev/fd/N`, a descriptor the child
  alone inherits. The text lives as long as the child holds that descriptor; nothing of it is in
  the temporary directory once the child exists, whatever ends the launcher.
- **Windows:** the same file is opened delete-on-close and shared for deletion, and the child
  is created holding a handle of its own to it: a duplicate of the launcher's handle is the
  child's **standard input**, which the standard library makes inheritable only inside that
  one spawn, under the lock all of its spawns take — so the child holds it from the instant it
  exists, and no other process the launcher starts can come to hold it. The child opens it by
  name for as long as it runs, whatever becomes of the launcher, and the system removes it
  once the child, and whatever inherited its standard input, has ended. Read as input it is
  empty: its position is where the write left it, at the end. (The standard library's own
  handle-list attribute, which would name the handle without making it standard input, is
  unstable on this toolchain.)
- No directory is made, shared or per launch. The child reads the task whole, once, at its
  start, and nothing reads it again. A `--task-file` an operator hands `drive` is read and left
  where it is.
- `tests/e2e/dispatch.rs` holds it in a temporary directory of the world's own, waiting for
  each launch to end before its last reading: node dispatches and a detached run's observer
  after a run that settles, and with the driver killed — before the launch has read its task,
  before and after it announces itself, under the override and under this build's `drive`.
  The observer, the retained launch meant to outlive its driver, is released only once its
  killed driver is confirmed gone, and goes on with its whole task.
  A launch's task is gone once it has ended while an unrelated child of the same driver — a
  `kind: command` node — is still alive.
  A driver killed at the private failpoint `ONEPIPELINE_TEST_TASK_HANDED_GATE`, met the
  instant its child exists, leaves a child that still reads its whole task.

**Ruling:** the task of the node fixing the task-file leak directs it, under the manager's
ruling `c44.0`; it awaits the planner who owns the contract.

## 178. A write-back store call that keeps outlasting its deadline stops on its fourth overrun — OPEN

**Proposal to the planner who owns `docs/contract.md`, narrowing entry 72's** "Everything
else is retried exactly as before", which counts "a call cancelled at its deadline" among the
failures the retry schedule asks again. Read that way, a copy that can never finish inside its
deadline (entry 71) was cancelled and asked again under the same deadline on the schedule's
one-minute ceiling for as long as the run lasted: one run on this host made 306 identical
copies in twelve hours, each repeating the store's whole fixed cost — about 54 MB of Linear
traffic and 40 s of CPU — and its driver's log said so once (onepipeline#1992). The task of the
node delivering onepipeline#1992 directs this, under the manager's ruling `a0`, which fixes the
constants below.

- **The deadline doubles.** Each consecutive overrun of one store call — `project-copy`,
  `task-update`, `project-metadata-set`, `task-show`, `project-show` or `store-open`, by the name
  its refusal carries — doubles that call's next deadline: the deadline entry 71 gives it, times
  2, 4, then 8, which is the cap. A one-item copy gets 72, 144, 288, then 576 seconds; a debug
  build's time scale scales each alike. The refusal of a stretched attempt names the seconds it
  was allowed as that multiple of entry 71's account.
- **The fourth overrun in a row stops the timer.** Its attempt's line in
  `writeback-projections.jsonl` is classed `refused` with kind `deadline-overrun`; the overruns
  before it keep the line they carry today, with no class, as entry 72's retried failures do,
  and `ProjectionRecord` stays at
  schema version 4, since `kind` is already an open string. Nothing asks again on a timer: as
  for any refusal, the projection is attempted again when the run's graph or that projection
  changes, at the capped deadline and never above it, and an overrun there is refused again at
  once.
- **A call that answers inside its deadline** — landed, or failed for any other reason — ends
  that call's streak and its stretch. A failure that is no overrun keeps entry 72's schedule
  exactly: a refusal, a rate limit's asked-for wait, and every other transient failure.
- **The planner hears of the stop once**, through the existing `Unprojected` surface at its
  existing kind. Its text names the call, the consecutive overruns, the seconds they were
  allowed in all and since when, the deadline the next attempt gets, and
  `--writeback-item-budget` on `start` or `adopt` as how to give the copy more room. A refusal
  of an attempt made after the stop raises nothing further until the call answers inside its
  deadline.
- **The driver's standard error states every failing streak**, beside entry 72's first-failure
  line, which stays: each overrun of a streak writes one line naming the call, the count so
  far, when the streak began and the next attempt's deadline, the stopping one saying it is not
  retried until the run's graph changes; every other failing streak writes a line at its 1st,
  2nd, 4th, 8th, … failure, naming the count and when it began; and the attempt that lands
  after any failing streak names how many attempts failed before it.
- `tests/e2e/writeback_overrun.rs` drives each named call to overrun on every attempt through
  `crates/testfakes`' `scripted-source`, reading every deadline off the projection record:
  four attempts at 1, 2, 4 and 8 times the call's deadline, the `deadline-overrun` refusal, one
  surface, no further attempt while the graph stands, and exactly one at the eightfold deadline
  once it changes; a copy needing under twice and one needing under eight times its deadline
  landing in the same driver; a streak an in-deadline failure broke starting again at the base
  deadline; a stopped copy that lands once the graph changes, whose next overrun starts again
  at the base deadline and is raised afresh; and the driver's lines for a four-overrun streak
  and for nine transient failures that then land. `src/writeback.rs`'s
  `divergence_178_states_the_overrun_rule_the_code_applies` reads this entry's figures,
  threshold, kind, record version and calls back against the code that applies them.

**Ruling:** the task of the node delivering onepipeline#1992 directs it, under the manager's
ruling `a0`; it awaits the planner who owns the contract.

## 179. A plan node names the repository skills its worker must use — OPEN

**Proposal to the planner who owns `docs/contract.md`, adding one node field, one per-node
control and two checks.** The task of node `engine-node-skills` directs it, relaying the user's
request that a plan's author attach skills to a node so that its worker is made to use them and
its judge is told so. `docs/contract.md` carries it as the **Node skills** amendment closing the
per-node controls paragraph — on that paragraph's own line, so no later line of the contract
moves — adds `skills` to the list of schema-3 node fields, and names it in `NodeControls` on the
executor seam.

- **The field.** `Node.skills: Vec<String>`, read from task metadata `onepipeline.skills`, empty by
  default and omitted when empty, so a plan naming none loads, dispatches and writes back as it
  did. A step has none. `graph::check_node` refuses it on a `kind: human` and a `kind: command`
  node, refuses a name `oneharness_core::skills::validate_name` refuses, and refuses a name stated
  twice; a schema-1 or schema-2 plan naming it is refused by the field's name. An
  `expects_no_diff` node may carry it: such a node is held to the load check and dispatches
  nothing, so its list is delivered to nobody. The write-back classifies it as it classifies
  `persona`: a field a plan authors, written under no reserved write-back key.
- **The control.** `NodeControls` gains `skills: Vec<String>`, so it is no longer `Copy`.
  `NodeControls::of_node` carries the node's list; `NodeControls::of_step` is unchanged and carries
  none, and the engine composes each step's dispatch with its node's list. It renders as the one
  override `members.worker.required_skills=<JSON array>`, after `max_turns` and before the node's
  own `sets`. A node naming skills is held to its effective graph where a node naming `sets` is —
  `start`, `plan check` and every edit — so a graph whose worker cannot take the override is
  refused there.
- **The shipped graph declares schema 13.** `oneagentgraph` admits `required_skills` on a two-party
  member from graph schema 13, and `graphs/node-scope.yaml` declared schema 1, under which every
  node naming a skill would have been refused. It now declares 13. Nothing else in that file
  changed, and it states no field whose meaning a later schema moved. **A host that names its own
  node-scope graph has to declare schema 13 there before a plan of its names a skill**; until it
  does, such a plan is refused at load in `oneagentgraph`'s own words, naming that version.
- **The load check** is `skills::check`, called beside `destination::check` where a plan is read
  and from `edits::compile` for the node an `add` or a `retry` states, a `reparent` rewires — which
  may take away the dependency its check was deferred to — or a `requeue` amends in its `skills`
  or `repo`. `destination::check` itself runs only where a plan is read, so the edit path calls
  this check on its own. "The same repository" is two nodes naming one `repo`
  spelling, or two direct nodes: two spellings of one repository are read as two, which checks a
  stacked node at load as well as at dispatch and can refuse a plan whose dependency was going to
  add the skill. A dependency is followed to any depth.
- **The dispatch check** is `skills::located_in`, called by `LocalExecutor` once the dispatch's
  worktree exists. Its refusal reaches `engine::attempt` as a typed error, which settles the node
  `invalid-node` without another attempt; a session that dispatch opened is closed. The dispatch
  that concludes a stack base's merge is a dispatch of the node's worker and is held to it too.
- **The pins.** `oneagentgraph` 0.18.0, `onejudge` 0.27.0 and `oneharness-core` 0.37.0 are linked,
  and `crates/testfakes` builds the released `oneharness` 0.34.0. Delivery into each worker turn,
  what the judge is told, and the completion criterion are those crates' and are not restated
  here.
- `tests/e2e/node_skills.rs` drives each of these through the binary: the load refusal and its
  acceptance under `.agents/skills` and `.claude/skills`; the refusals of the field on a human and
  a command node and of an invalid, a repeated and a pre-schema-3 name; the two stderr reports; a
  node graph whose worker cannot take `required_skills` refusing the plan at `plan check` and
  `start`, and refusing an `add`, a `retry` and a `requeue` that bring skills; the round trip
  through a local Markdown source; an `add`, a `retry` and a `requeue` naming a missing skill
  refused and then taken; a `reparent` and a `requeue` of `repo` that move where a node's skills
  are looked for; and the dispatch that concludes a conflicting stack base's merge carrying the
  list. Three journeys run through the linked `oneagentgraph` and `onejudge` and the released
  `oneharness` CLI on both the worker's and the judge's side, with only the paid harness doubled:
  a direct node and a two-step lifecycle node, reading both skills off every worker request that
  double recorded and off every prompt the judge side was sent, and a stacked node settling
  `invalid-node` with no turn taken and its session closed. `tests/contract.rs` applies the
  control to the shipped graph through `oneagentgraph`'s own applier and validator. The restack's
  own copy of the controls has no journey: it hands them to the function the stack-base journey
  drives.

**Ruling:** the task of node `engine-node-skills` directs it; it awaits the planner who owns the
contract.

## 180. A plan's human step approves through a configured adapter — OPEN

**Proposal to the planner who owns `docs/contract.md`, adding one metadata field, one item
field and one rule of `attest`.** The task that directs it fixes the shapes — a plan's
`approval: {adapter, board_copy, key, choice?}` and an item's `approval_action: {adapter,
choice?}` — and that the adapter protocol does not change. `docs/contract.md` carries it as
the **Plan-owned approvals** amendment before **Runs**, after every line another document
cites by number. What this build decided beyond that text:

- **Two public types.** `HumanItemMetadataApproval` is the plan's field and
  `HumanItemApprovalAction` the item's. `HumanItemMetadata`, `HumanItem` and `HumanItemInput`
  each gain a public field, which breaks a struct literal and no JSON.
- **An adapter the host does not configure is refused when the item is raised, not when the
  plan is loaded.** Adapters are host configuration, and `plan check` may run where the
  launching host's configuration is not. The loader refuses what the plan alone decides — a
  blank name — and the raise, which holds the launch's configuration, refuses an unknown one
  through the `human-item-unraised` surface. That surface's message no longer offers `attest`
  as the way past an approval-bearing step, since `attest` is refused for it.
- **The bound choice approves with or without text beside it.** The task names the choice as
  what approves and free text as a request for revision; an answer carrying both picked the
  choice.
- **A question with an `approval` and no `approval_action`** is refused as `a question carries
  an approval only with the approval_action naming its choice`, where it was `approval is only
  valid on tasks`.
- **Reopen**, on manager ruling `a0`: the item of an approval-bearing step reopens only while
  its step is unattested, read from the run's own record through the store's index of each
  run's nodes. A request for revision reopens with no script; a recorded approval through its
  `undo`. `HumanItemView.reopen` validates against either answer about the step, as it does
  against either answer about an `undo`. A reopen and an `attest` of the same step are
  serialized on the item journal's lock, which the reopen judges the step, runs its `undo` and
  records itself under: every writer that journals an attestation of an approval-bearing step
  — a driver applying a queued one, the process that applies one where nothing drives, and a
  driver finishing an envelope another wrote down — reads the approval again under that lock
  and holds it until the attestation is journalled, refusing as the first judgement does. The
  lock is taken after the run's and never the other way round, since no item action holds the
  item lock while it reaches a run, and it is let go before anything writes to the item store.
- **The replacement's key and the item that stands for a step.** The replacement is raised
  under the obsolete item's dedup key followed by `:` and the reported key, as a phase's
  replacement already is. An approval-bearing item stands for the step its work block names
  when its key is the step's own or extends it that way, and the step is judged by the one
  such item no other extends — the latest raised, should two stand. A node whose id is
  another node's id followed by `:` and a reported key would collide with that node's own
  item; the raise is then refused and the obsolete item stays open.
- **`attest` is judged where every edit is.** The frontier an edit is compiled against carries
  the approval-bearing nodes whose standing item records the approval, filled in by the three
  callers that hold the launch record; any other caller leaves it empty, which refuses.
  `settle`, an operator's correction of a node from stated evidence, is not held to it.
- **The sample store carries the fields as data.** `human-items --sample` raises and lists an
  item with an `approval_action` and runs no adapter for one, as it runs none for any item
  outside its fixture authority.
- **One lint is suppressed at its site.** `HumanItemInput` grew past
  `clippy::large_enum_variant`'s threshold inside `HumanItemAction::Raise`; the contract
  publishes that variant by value, so the enum says so rather than boxing it.
- `tests/e2e/human_item_approval.rs` drives a command-to-human plan through the binary and
  through `HumanItems::apply`: the adapter asked before the answer and the attestation, by a
  manager for a user and by a person directly; a refusing and a garbled adapter; the
  revision request, its reopen and a batch; the replacement across an adopted driver; the
  direct `attest` and `reply` refused until the adapter recorded, and refused where the run
  reads no human items or cannot read them; the `undo` that succeeds and
  the one that refuses; a reopen that overtakes an `attest` already judged, with nothing
  driving and under a live driver; an approval interrupted after the authority recorded it; and the
  loader's and the raise's refusals. `tests/contract.rs` drives the amendment's fenced block
  through the public types and the published schema.

- **Reopen amended to reach an attested step**, on a later manager ruling `a0`, which
  replaces the "only while its step is unattested" rule above. A recorded approval reopens
  through its adapter's `undo` whether or not its step is attested, and the attestation
  stands. What this build decided beyond that ruling: whether a recorded approval reopens is
  judged by the item and its adapter alone, so a receipt and a view say the same before and
  after the answer's attestation is released; an approval given again on an attested step
  sends the run nothing, rather than an `attest` the run would refuse as already attested,
  and a person dismissing such a reopened item sends no `drop`, which the run would otherwise
  commit against the attested step; a
  driver leaves an open approval item standing for a step the run attested — a reopened one,
  or the replacement a changed key raised for it — open rather than resolving it as settled
  outside its item, telling the two apart by the run's own attestations; and a run's end
  likewise leaves such an item open. The item shapes and their schema version are unchanged.
  `tests/e2e/human_item_approval.rs` drives an attested approval's reopen and re-approval
  through the CLI and `HumanItems::apply`, a refused `undo`, a reopened approval dismissed, a
  changed key on re-approval, the
  same after the run settled, and every state's `reopen.available` against the reopen's own
  outcome, with the run live and stopped.

**Ruling:** manager ruling `a0` fixes the reopen and replacement rules, and a later manager
ruling `a0` amends the reopen rule as above; the rest awaits the planner who owns the
contract.

## 181. A plan-store request a backend did not answer is a journal record — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** *A plan-store
request a backend did not answer is on the run's journal*, which the task of node
`op-link-idle-safe-plan-store` states as its contract.

- **The event vocabulary** gains `store-request-unanswered`, last in the closed list. Its
  payload is `agent.pipeline.store-request-unanswered@2` in the registry, and is
  `onetaskgraph_plugin_api::RequestReport` itself, serialized as the store serializes it, so
  the document is generated from the linked type and no field is restated here. The published
  bundle moves to `2.12.0`: a stream an earlier build wrote still validates, and a reader that
  predates the kind skips it.
- **The linked store is onetaskgraph 0.18.3**, the first release whose GitHub Projects source
  reports each request to an installed gate. `Store::engine`, the one place an engine is
  built, installs a gate that admits every request at once.
- **The document admits `answered`** among `outcome`'s words, because it is the store's own
  type; no record is written with it.
- **A report is held in the process until the loop takes it**, at most ten thousand, the
  oldest dropped first. A driver killed between a failed request and its next pass loses that
  report, as it loses everything a crash does.
- **A source that does not report writes no record.** At this release a Linear source, a
  folder of Markdown and a stdio plugin report nothing, so their unanswered requests are told
  as before.
- `tests/e2e/store_requests.rs` and `tests/e2e/closures.rs` drive each outcome through the
  loopback GitHub board. The loop's own store calls reach the same sink through the same
  construction point and have no journey of their own.

**Ruling:** the task of node `op-link-idle-safe-plan-store` directs it; it awaits the planner
who owns the contract.

```json
{
  "bundle_versions": {"events": "2.12.0"}
}
```

## 182. A sealed node runs in a confidentiality domain — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** *A sealed node
runs in a confidentiality domain, and leaves it only through its domain's export checks*, which
the task of node `engine-confidentiality-domains` states as its contract.

- **The read API moves.** `views::ReadingNode` gains `domain`, omitted when `None`, so `status
  <RUN> --json` moves to `schema_version` 5; `projection::NodeActivity` gains `domain` and
  `sealed`, both omitted when `None`.
- **The event vocabulary's documents move, and no kind is added.** `node-dispatched` carries
  `domain` and `live_area: {key, id}` for a sealed dispatch, both omitted otherwise. The
  published bundle moves to `2.13.0`: a stream an earlier build wrote still validates, and a
  reader that predates the fields skips them.
- **The linked releases move together.** oneagentgraph 0.19.1, onejudge 0.29.0, oneharness-core
  0.40.0 and onevcs 0.73.0, the lock resolving each once.
- **A live area's id is a digest** — ruling a220: oneharness-core's `open_live` takes one sealed
  path component, 16 lowercase hex characters, so the engine opens `sealed::live_id` of
  `<run>/<node>/<attempt>` and records both.
- **A domain is read from its sealed member's own worker configuration**, the place oneagentgraph
  opens it from, rather than from the engine's ambient oneharness configuration, so the two never
  open different declarations of one name.

**Ruling:** the task of node `engine-confidentiality-domains` directs it; it awaits the planner
who owns the contract.

- **A held branch waits, and is released by its item.** `export-held` settles `waiting`; the
  completion of its text-free item journals `node-requeued` with a new reason word,
  `export-released`, which moves that document within the events bundle above.
- **The planner-channel layout moves.** A surface a sealed process raised carries `domain`,
  omitted on every other, so `schemas/planner-channel.json` moves to `3.2.0`.

```json
{
  "bundle_versions": {"events": "2.13.0", "planner_channel": "3.2.0"}
}
```

## 183. A sealed process's reply leaves through its `reply` export, and its follow-up draft through the relay — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** *the `reply`
kind's content* and *a sealed process's follow-up draft*, which the task of node
`engine-domain-reply-export` states as its contract, replacing entry 182's interim
`reply-export-unavailable` refusal.

- **The public surface moves.** `sealed::ReplyExport` is added — `{envelope}`, `{action}` or
  `{actions}`, the value a reply or human-item write appends, exported whole — with
  `sealed::send::reply_refusal`, `sealed::RELAY_FOLLOW_UP_DRAFT_ENV`, `sealed::RELAYED_ENV`,
  `sealed::FOLLOW_UP_DRAFT_UNCONFIGURED` and `sealed::RelayVerb::FollowUpDraft`;
  `sealed::send::REPLY_EXPORT_UNAVAILABLE` is removed, its refusal no longer made.
- **An `answer-batch` is exported as its entries' `answer` actions**, `{ "actions": [...] }` as
  the task states, rather than as one `answer-batch` action: the CLI applies a batch through
  `apply_batch`, entry by entry, so each entry is exported as the action it is applied as.
- **A sealed `human-items raise --input` is a `reply` write too**, exported as its whole
  `raise` action; a sealed `raise --phase` is refused, its context being no value the export
  could carry. The task lists the six answering verbs and names no raise; the interim refusal
  covered both.
- **A relayed human-item `--input` reaches the relay as `-`**, which `raise` and `answer-batch`
  read as their standard input: entry 182's spooling half dropped that required argument with
  its file, so no relayed `answer-batch` or `raise` could parse.
- **A dispatched sealed process replies only to its own run**, as entry 182 holds every other
  sealed send; a process whose environment names no `ONEPIPELINE_RUN_ID` — a cleared manager —
  replies to any run, which the task's steering requires.
- **`onepipeline relay`, serving no dispatch, runs a `follow-up-draft` under its own
  environment** in its own working directory: it has no dispatch record to take a run, node
  and domain from, and its environment is the host's, never the sandbox's.

**Ruling:** rulings `c0.0` of runs
`Confidentiality-domains-that-hide-node-history-from-other-agents-planning-19` (the reply
contract) and `-23` (the `follow-up-draft` request) direct it; it awaits the planner who owns
the contract.

## 184. A public repository's branch is named without a private source's task identity — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** the task of
node `op-public-branch-names` states as its contract, beside the **Branch names** section.

- **The namespace narrows for one case.** Where the boundary reads a node's repository as
  `public` and the node's task is in a source the plan store declares `visibility: private` —
  the source its record names, else the launch's home project's — `task.key`, `task.id`,
  `task.title` and `task.delivers` are left out of the namespace; `task.delivers` is also left
  out wherever a delivered task's source is declared private. Branch names are published
  before review, so a private task's key as a public branch's first segment discloses private
  work.
- **The default falls back as for a keyless task**, to `<plan name>/<node id>`, the plan name
  being the run's public id where the plan's own name is withheld.
- **A template naming a withheld variable is refused** through the existing render refusal —
  `failed`, `infrastructure-failure`, no session opened and no branch cut — its detail naming
  the variable and never its value. No outcome word or event kind is added.
- **This is breaking** (`fix(branch)!`): a custom template naming one of those four variables
  is now refused for a public target when the task's source is private. Templates using only
  `plan.*`, `node.id` and `run`, private targets, and public-source tasks are unaffected; the
  template syntax and the launch-config schema are unchanged.

**Ruling:** none yet; it awaits the planner who owns the contract.

## 185. Work that lands nothing runs beside a live holder, and a driver waits on a cross-run upstream that can still arrive — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** the task of
node `engine-preserve-concurrency` states as its contract. That task directs `docs/contract.md`'s
launch-interlock and cross-DAG paragraphs to carry both rules as their one authoritative
statement, so those two paragraphs were edited in place; this entry records what else moved.

- **A preserve node's session carries a fourth label.** `onepipeline::executor::SESSION_PUBLISH_LABEL`
  (`publish`) is stamped `preserve` on every session opened for a `publish: "preserve"` node, beside
  `run`, `node` and `launcher`; a landing node's session carries none, so the
  `onevcs_session_labels` block's three keys and its examples stand as written.
- **`--acknowledge-concurrent` acknowledges only holders in the interlock's scope.** A preserve
  holder, and one on an identity where the plan lands nothing, is named neither on its stderr line
  nor in `concurrent-acknowledged`; the record's shape is unchanged.
- **`driver-exited` gains `gave_up_on`**, `[{dependency, cause, consumers}]` with `cause` one of
  `upstream-ended` and `no-such-run`, omitted when empty — the record the driver writes as it lets
  go names the cross-run dependency it gave up on and why (manager ruling `a0`). The published
  events bundle moves to `2.14.0`: a stream an earlier build wrote still validates, and a reader
  that predates the field skips it.
- **An attached launch's settlement line carries the same `gave_up_on`**, omitted when empty, so
  `{"run_id": ..., "settlement": ...}` is unchanged for every run that gives up on nothing. An
  attached `adopt`'s line is unchanged.

**Ruling:** the task of node `engine-preserve-concurrency` directs it; it awaits the planner who
owns the contract.

```json
{
  "driver_exited_fields": ["gave_up_on"],
  "bundle_versions": {"events": "2.14.0"}
}
```

## 186. A dispatch records the skill files its worker received — OPEN

**Proposal to the planner who owns `docs/contract.md`, recording the amendment** *a dispatch
records the skill files its worker received*, which the task of node `op-skill-links` states as
its contract, relaying the user's request that a task's skills link out to the `SKILL.md` its
worker actually got.

- **One kind is added.** `skills-linked`, last in `PIPELINE_KINDS`, journalled once per
  dispatch requiring a skill, after the dispatch check and before the worker starts. Its payload
  is the public `onepipeline::skills::SkillsLinked` `{attempt, skills: [{name, link}]}`, `link`
  being `onevcs::FileLink` as onevcs serializes it. `onepipeline::skills` becomes a public module
  for those two types; everything else in it stays private.
- **Its document states onevcs's shape word for word.** `onevcs::FileLink` publishes no schema,
  so `payload::SkillsLinked` mirrors it for the registry, and a unit test holds the public type's
  every answer — a link and each of the four reasons — to that document. The published bundle
  moves to `2.15.0`: a stream an earlier build wrote still validates, and a reader that predates
  the kind skips it.
- **Nothing about a link reaches a dispatch's outcome.** A link onevcs cannot make is its
  `Unlinked` answer, and a journal that refuses the record is said on stderr while the worker
  starts. The kind is no write-back key, so it reaches no plan store.
- **The linked onevcs moves to 0.73.4**, the release carrying `vcs-landed-reads` and
  `vcs-file-links`, with onevcs-testing 0.23.5, the lock resolving each once. `onevcs` types are
  part of this crate's public API, now `LinkedSkill::link` among them.
- `tests/e2e/node_skills.rs` drives the record through the binary: a node requiring two skills
  in a repository whose identity is a GitHub origin, linked at the commit its worktree was cut
  at; a re-dispatch recording its own attempt; a repository with no GitHub host recording
  `no-web-host` and still dispatching; and a `SKILL.md` changed between two dispatches, answered
  with a new permalink once on the host and `not-on-host` before. `tests/contract.rs` holds the
  type to the block above and to the bundle, and the kind out of the write-back keys.

**Ruling:** the task of node `op-skill-links` directs it; it awaits the planner who owns the
contract.

```json
{
  "bundle_versions": {"events": "2.15.0"}
}
```
