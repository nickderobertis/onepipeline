//! End-to-end journeys against the compiled binary.
//!
//! Every test here spawns the real `onepipeline` executable as a subprocess and
//! asserts on its exit code, stdout, and stderr — the way a user reaches it.
//! `oneagentgraph` is a real executable too, scripted per test; `onevcs` is not
//! substituted at all, because this crate calls that library rather than spawning
//! it, so every lifecycle journey drives real git against a real origin on disk.
//!
//! The journeys are ported from `ai-orchestrator`'s own e2e suite, adapted to
//! the command vocabulary `docs/contract.md` fixes.

// llmlint: ignore-file[e2e_not_mocked] one double substitutes one *sibling* —
// `oneagentgraph` — at its subprocess boundary, never anything inside the crate under
// test, and `dispatch.rs` drives the real binary with only the paid model turn standing
// in. What it buys the journeys in between is a dispatch outcome stated directly, where
// the real agent would need a paid turn. The repository side is real everywhere: the
// lifecycle journeys register a git origin, open sessions, and publish through the linked
// `onevcs` — past whatever the repository's own merge path makes of the push. The one thing past it that is substituted is GitHub, at that
// library's own `ONEVCS_GH` override. The same rationale, at more length, is in
// `harness.rs`.

mod harness;
// Support the `narrow_write` binary compiles too: the loopback GitHub and a mixed-visibility world.
mod github_world_support;
mod mixed_world_support;

mod adoption;
mod adoption_check;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] two journeys, a few
// minutes together, and what they exercise is the environment every dispatch the
// engine starts is composed with — `executor`, `driver`, `lifecycle` and `agents`
// together, through the real `oneagentgraph` and the real linked `oneharness-core` —
// so the narrowest edge they can honestly sit behind is the crate itself, which is
// this target's. Same grounds as `mod dispatch` below; the block form because a
// line-scoped directive reaches only the line right below it, and this reason is
// longer than one line.
mod agents;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod amend;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] `ask` is a verb of this
// binary over `src/ask.rs`, `src/channel.rs` and `src/driver.rs`, each of which any change
// under `src/` can move, so the narrowest edge it can honestly sit behind is the crate's.
// Its waits are the behaviour under test — a reply arriving after a shorter window would
// have elapsed — and are a few seconds in all.
mod ask;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod boundary;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/branch_template.rs` and of `tests/e2e/branch_privacy.rs` and is not
// restated here; these declarations are the other site the rule reads, and what they add is
// only that each module belongs to this binary for the same reason `mod listing` and
// `mod shutdown` below do.
mod branch_privacy;
mod branch_template;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod bus_config;
mod cancellation;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] nine journeys, about
// 25s together, whose waits are the measurement under test — a scripted turn and a
// `pre-push` hook of known lengths, against which the view's segments are checked. What
// they exercise is the fold over a whole run's store — `changes`, `projection`, `engine`,
// `lifecycle` and the linked `onevcs` together — so the narrowest edge they can honestly
// sit behind is the crate itself, which is this target's; same grounds as `mod checkpoint`.
mod change_telemetry;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod channel;
mod compatibility;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] one journey that adopts all
// three generic primitives through a host's own store, template root and launch config — the
// launch checks in `plancheck` and `driver`, the plan-edit hook in `planedit` and `edits`, the
// command node in `engine` and `commandstep`, the store and its write-back in `taskgraph` and
// `writeback` — so no project edged narrower than the crate could honestly run it. A few seconds.
mod configured_host;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] four journeys, about
// 40s together, and what they exercise is the fold every view and the reconcile loop read
// through — `checkpoint`, `views` and `engine` — so a project edged narrower than the crate
// could not honestly run them, and any change under `src/` can put the cost back. Same
// grounds as `mod landing` and `mod watch` below.
mod checkpoint;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] thirty-nine journeys, each a
// whole run or landing over the linked store's GitHub, Linear and `local-md` sources, and what
// they exercise is the write-back's closure thread and the close-out every run that settles ends
// in — `closures`, `home`, `writeback`, `engine`, `hooks` and the landing verbs in `land` — so
// a project edged narrower than the crate could not honestly run them, and any change to how a
// run ends can put the cost back. Entries 132 and 134.
mod closures;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a command node is loaded by
// `taskgraph` and `graph`, run by `engine` and `commandstep`, folded by `projection`, written back
// by `writeback`, read by `views` and recovered by `driver`'s adoption, and the flow journey runs
// `flow` and `watch` beside them — so the crate is the narrowest edge these journeys can honestly
// sit behind, and any change under `src/` can move what they prove. Same grounds as `mod
// continuation` below.
mod command_step;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod concurrency;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a continuation is read by
// `taskgraph`, journalled by `driver`, gated by `engine` and `lifecycle`, projected by
// `writeback` and rendered by `views` at once, so the crate is the narrowest edge these
// journeys can honestly sit behind; same grounds as `mod criteria_rule` below.
mod continuation;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod criteria;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the criteria groups are
// read in `plan`, checked in `graph`, `edits` and `plancheck`, asked of the linked `onevcs` and
// composed into a dispatch by `composition`, so the crate is the narrowest edge these journeys
// can honestly sit behind; same grounds as `mod criteria_rule` below.
mod criteria_groups;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] C6b is checked in `plan`,
// `graph`, `edits` and `driver` at once, so the crate is the narrowest edge these journeys can
// honestly sit behind; same grounds as `mod delivers` below.
mod criteria_rule;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod crossdag;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] these journeys drive the compiled
// binary over the real store and exercise `writeback`, `engine`, `graph`, `taskgraph` and
// `driver` together — the claim before a first dispatch, the release at closeout and at a stop,
// and the delivered-ticket report — so the narrowest edge they can honestly sit behind is the
// crate itself, which is this target's. A project edged narrower would drop them out of `nx
// affected` for the very changes they exist to catch. The unrelated dependency the target carries
// is the shared target's, and `store.rs`, `writeback_projections.rs` and `writeback_budget.rs`
// already run under it for the same reason; same grounds as `mod checkpoint` above.
mod delivers;
mod destination;
mod dispatch;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] about 55 seconds, and what
// the journeys exercise is the executor's every dispatch — `executor`, `dispatchenv`,
// `driver`, `filter` and `ledger` together, one through the real `oneagentgraph` and one
// through the linked `onevcs` — so the narrowest edge they can honestly sit behind is the
// crate itself, which is this target's; a project edged narrower would drop them out of
// `nx affected` for the very changes they exist to catch. Same grounds as `mod dispatch`
// above and `mod run_end_hooks` below.
mod dispatch_env_hook;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is `lifecycle`, `vcs`, `land` and `telemetry` together against the linked
// `onevcs`'s draft lifecycle over a real origin, so the narrowest edge they can honestly
// sit behind is the crate itself, which is this target's — the same grounds as `mod
// lifecycle` below, whose journeys these extend.
mod check_visibility;
mod draft_lifecycle;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod driver;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is how a driver lets go of a run — `engine`, `driver`, `channel`, `projection`,
// `views` and `hooks` together, through the compiled binary — so the narrowest edge they can
// honestly sit behind is the crate itself, which is this target's; a project edged narrower
// would drop them out of `nx affected` for the very changes they exist to catch. The unrelated
// dependency the target carries is the shared target's, and `mod driver` and `mod
// run_end_hooks`, whose ground these extend, already run under it.
mod driver_exit;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod envelope_reviewer;
mod filter;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a flow is `flow`,
// `flowwatch`, `unwatched`, `watchers`, `watch`, `stopguard`, `ask` and `driver` at once —
// a real `flow run` launching real runs through the real binary — so the narrowest edge
// these journeys can honestly sit behind is the crate's. One of them measures the wake
// reserve on the wall clock, which is the behaviour under test and about ten seconds.
mod flow;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a guard is loaded by
// `taskgraph` and `graph`, run by `engine`, `guard` and `commandstep`, folded by `projection`,
// written back by `writeback`, read by `views` and `crossdag` and recovered by `driver`'s
// adoption — so the crate is the narrowest edge these journeys can honestly sit behind, and
// any change under `src/` can move what they prove. Same grounds as `mod command_step` above.
mod guard;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod holds;
mod hook_migration;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the human-item journeys
// drive the reconcile loop, the driver, the channel and the human-item store together — code
// any change under `src/` can move — so the narrowest edge they can honestly sit behind is the
// crate's, which is this target's. Their waits are the behaviour under test (a hold that does
// not release, a probe's interval) and are seconds each. The expiry journeys are the same
// loop's sweep, and their waits are a condition's own moment or a check's interval.
mod human_item_approval;
mod human_items;
mod human_items_expiry;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] this journey launches plans read out of a GitHub board and projects their human items through the linked `github-projects` and `linear` plugins, exercising `taskgraph`, `human_items` and `driver` together, so the crate is the narrowest edge it can honestly sit behind; same grounds as `mod private_github_home` below.
mod human_board_projection;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] ten journeys, about five
// minutes together on a loaded host (290 s at load1 about 17), nearly all of it three cold reads of a generated
// 100-run root's ~260 MB of journals by this suite's debug build, two of them the budget
// measurement's, run whole by its own journey; a fourth is that measurement's again, over a
// slowed stand-in for the budget's failing path (158 s alone at load1 about 10 on 8 cores). What they exercise is
// `hostview`, `checkpoint`, `summary`, `views` and `sys` together through the compiled
// binary, so the narrowest edge they can honestly sit behind is the crate itself, which is
// this target's; a project edged narrower would drop them out of `nx affected` for the very
// changes they exist to catch.
mod host_view;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod host_refs;
mod journal;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a driver whose cost is its
// run's live state: each journey drives the compiled binary's reconcile loop, its relay, its
// claimer, its checkpoint and liveness files and the `reply`, `status` and `watch` views over
// one real run store, holding a pass open or a member beating for twenty heartbeats while it
// does. What any of them exercises is `engine`, `checkpoint`, `projection`, `journal`,
// `ledger`, `heartbeat`, `views` and `driver` together, so the narrowest edge they can
// honestly sit behind is the crate itself, which is this target's; a project edged narrower
// would drop them out of `nx affected` for the very changes to the loop they exist to catch.
mod journal_scaling;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] the reason is at the head of
// `tests/e2e/landing.rs`, and is carried here too because this declaration is the other
// site the rule reads: the module is measured at about 45 seconds on an idle host, and
// about 110 under a loaded one, against a binary that already holds three deliberately
// minute-long journeys — and what it exercises is `views`, `vcs` and `rendercost`, so a
// project edged narrower than the crate would drop it out of `nx affected` for the very
// changes it exists to catch.
mod landing;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] two journeys of a few seconds,
// each one short run: what they exercise is `driver`, `engine`, `edits`, `planreview` and
// `planoutputs` together over the linked store, so the narrowest edge they can honestly sit
// behind is the crate's.
mod launched_reviews;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] two journeys, about ten
// seconds together — one detached run and a handful of `onemessagebus` invocations, the
// shape and cost of `channel` and `boundary` in this same target — and what they hold is
// the document this crate publishes against the binary it builds, so the narrowest edge
// they can honestly sit behind is the crate itself, which is this target's.
mod layout_document;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is `lifecycle`, `vcs`, `pool` and `engine` together against the linked `onevcs`
// over a real origin — the session, the publication, the pool's hold and its refusal — so
// the narrowest edge they can honestly sit behind is the crate itself, which is this
// target's; a project edged narrower would drop them out of `nx affected` for the very
// changes they exist to catch. Same grounds as `mod dispatch_env_hook` above. A block
// rather than a line, because the reason runs past the one line a line-scoped directive
// covers and the declaration it is for is below it.
mod lifecycle;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/listing.rs` and is not restated here; this declaration is the other
// site the rule reads, and what it adds is only that the module belongs to this binary for
// the same reason `mod landing` and `mod checkpoint` above do.
mod listing;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod live_edit;
mod loopcost;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] about 35 seconds, and what
// the journeys exercise is the reconcile loop's idle branch, the launch's flag-and-key
// resolution, the launch record and the views together — `engine`, `maintenance`,
// `driver`, `filter`, `ledger` and `views`, over the linked `onevcs` — so the narrowest
// edge they can honestly sit behind is the crate itself, which is this target's; a
// project edged narrower would drop them out of `nx affected` for the very changes they
// exist to catch. Same grounds as `mod dispatch_env_hook` above.
mod maintenance;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] what these journeys exercise is
// `land`, `flow`, `flowwatch`, `unwatched`, `unpublished` and `stopguard` together against the
// linked `onevcs` over a real origin, so the narrowest edge they can honestly sit behind is the
// crate itself, which is this target's. Same grounds as `mod flow` and `mod lifecycle` above.
mod manager_landings;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of the leaving-driver journey in `tests/e2e/malformed_envelopes.rs` and is not
// restated here; this declaration is the other site the rule reads, and what it adds is
// only that the module belongs to this binary for the same reason `mod listing` does: its
// journeys are of the crate's own command queue and handover gate, which any change under
// `src/` can move.
mod malformed_envelopes;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] these journeys read a plan out of two sources, run it and write each settlement back where its task lives, exercising `taskgraph`, `writeback`, `edits` and `driver` together, so the crate is the narrowest edge they can honestly sit behind; same grounds as `mod delivers` above.
mod multi_source;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys read a plan
// out of a Linear project, or out of one Linear issue and its sub-issues, and write each
// settlement back to it through the linked Linear plugin, exercising `taskgraph`, `writeback`,
// `edits` and `driver` together, so the crate is the narrowest edge they can honestly sit
// behind; same grounds as `mod multi_source` above.
mod budget_result;
mod linear_issue_plan;
mod linear_launch;
mod linear_loopback;
mod linear_writeback;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] what this guards is `World`'s own environment, which only a target compiling this harness can reach, and it costs under a second.
mod gh_session_bus;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] measured: the journeys take about ten seconds together under the suite's parallelism. What they guard is the plan schema, the load and edit checks, the controls, the executor and the lifecycle's dispatches at once, and which `oneagentgraph`, `onejudge` and `oneharness-core` the crate links — a `Cargo.lock` move only this crate's own project sees — so a project edged narrower than the crate would drop them out of `nx affected` for the changes they exist to catch.
mod node_skills;
mod node_validator;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] these journeys drive the real observer launch paths through this harness, and a change to the launch must not ship without them; they share the tier's build.
mod observer_follow;
mod older_launch_record;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] this journey reads a plan out of a GitHub board and has the write-back create a live addition through the linked `github-projects` plugin, exercising `taskgraph`, `writeback`, `edits` and `driver` together, so the crate is the narrowest edge it can honestly sit behind; same grounds as `mod private_github_home` below.
mod github_create_retry;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] this journey reads a plan out of a private GitHub board and writes a live addition back through the linked `github-projects` plugin, exercising `taskgraph`, `writeback`, `edits` and `driver` together, so the crate is the narrowest edge it can honestly sit behind; same grounds as `mod linear_writeback` above.
mod private_github_home;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is `land`, `lifecycle`'s drafter and `destination`'s resolution together, against
// the linked `onevcs` over a real origin — so the narrowest edge they can honestly sit
// behind is the crate itself, which is this target's. Same grounds as `mod lifecycle` above.
mod out_of_band;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod plan;
mod plan_check;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the hook is resolved by
// `filter` and `driver`, replayed by `ledger` and adoption, composed from `plan`'s rendering,
// offered by `planedit` inside the submission `driver` and `edits` run, and journalled by
// `engine` — so the crate is the narrowest edge these journeys can honestly sit behind. Their one
// wait is the timeout under test, two seconds.
mod plan_edit_hook;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a plan's outputs are registered
// by `templates`, found and digested by `planoutputs` over `taskgraph`'s reads and `writeback`'s
// keys, and offered by `planreview` through `planedit`'s hook — so the crate is the narrowest edge
// these journeys can honestly sit behind, as `plan_edit_hook`'s above. Each is a few seconds with
// no wait; the hosted ones serve the in-process Linear loopback.
mod plan_outputs;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod plan_review;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a plan launched on a
// second host exercises the launch preflight in `plancheck` through `driver`'s `start`,
// `checkouts` and `vcs` over the linked `onevcs`, `user_words`, `planreview` and the
// human-item store together, so the crate is the narrowest edge these journeys can honestly
// sit behind, as `plan_review`'s above. Each is a few short local runs with no wait.
mod portable_launch;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// prove is the record every test in this binary writes — the harness's constructor and
// teardown and `onepipeline_testfakes::profile` behind them — so they run this binary's own
// tests in child processes, and no project but this one compiles what they test. About ten
// seconds.
mod profiling;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/publish_preserve.rs` and is not restated here; this declaration is
// the other site the rule reads, and it belongs to this binary for the reason `mod
// lifecycle` and `mod draft_lifecycle` above do.
mod publish_preserve;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/publication_boundary.rs` and is not restated here; it belongs to this
// binary for the reason `mod publish_preserve` above does.
mod publication_boundary;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/public_id.rs` and is not restated here; it belongs to this binary for
// the reason `mod publication_boundary` above does.
mod public_id;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod real_vcs;
mod recorded_channel;
mod recorded_support;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is `supersession`, `maintenance`'s idle sweep, `engine`'s landing paths and the
// `supersessions` verb in `driver` together, against the linked `onevcs` over real git and a
// bare origin — so the narrowest edge they can honestly sit behind is the crate itself,
// which is this target's; a project edged narrower would drop them out of `nx affected` for
// the very changes they exist to catch. Same grounds as `mod maintenance` above.
mod retirement;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is `edits`' rework, `engine`'s restack scheduling, `lifecycle`'s republication
// and `views` together, against the linked `onevcs` over real git and a bare origin — so the
// narrowest edge they can honestly sit behind is the crate itself, which is this target's.
// Same grounds as `mod retirement` above.
mod readjust;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] what these journeys exercise is
// how a review stop reaches its plan's board — `writeback`, `filter`, `ledger`, `driver` and
// `taskgraph` together, against the linked `onevcs` and the linked plan store — so the
// narrowest edge they can honestly sit behind is the crate itself, which is this target's. Same
// grounds as `mod draft_lifecycle` above, whose publications these read off the board.
mod review;
mod review_reply;
mod review_round;
mod review_stop;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] a sealed node is resolved in
// `graph` and `edits`, dispatched by `executor`, closed out by `lifecycle` against the linked
// `onevcs` and `oneharness-core`, journalled by `engine` and read by `views`, so the crate is the
// narrowest edge these journeys can honestly sit behind.
mod rework;
// Unix alone, as every journey in it is: a sealed live area, its relay spool and its
// sandbox are Unix's, and its helpers mark worker scripts executable by mode.
#[cfg(unix)]
mod sealed;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/redo.rs` and is not restated here; it belongs to this binary for the
// reason `mod publish_preserve` above does.
mod redo;
mod redo_conversation;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is whose words a ruling is through the whole engine at once — `channel`, the
// layout, `edits`, `engine`'s reconcile and live delivery, `note`, `plan`'s rendering,
// `ask`, `verbs`' decline, `projection` across a checkpoint and an adoption, and the
// supervised conversation the real `oneagentgraph` runs — so any Rust source can move what
// they prove, and the narrowest edge they can honestly sit behind is the crate's own, as
// for `mod retirement` above. The slowest takes about three seconds.
mod rulings;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod run_end_hooks;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these journeys
// exercise is one reading across `views`, `hooks`, `summary`, `unwatched` and the `status`
// verb in `driver` together, through the compiled binary and the run-end hook fixture
// `run_end_hooks` places — so the narrowest edge they can honestly sit behind is the crate
// itself, which is this target's, and the note-journey dependency is this binary's own,
// shared by every module in it. Same grounds as `mod retirement` above.
mod run_ending;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod scratch;
mod session;
mod session_reuse;
mod shipped;
mod span_profile;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the head of
// `tests/e2e/shutdown.rs`, and is carried here too because this declaration is the other
// site the rule reads: twenty-seven journeys, 90 to 195 seconds summed and 25 to 50 on the wall,
// each waiting out a real grace against real dispatches and a real origin, over `driver`'s
// teardown, `engine`'s interrupt, `views` and the linked `onevcs` together — so the
// narrowest edge they can honestly sit behind is the crate itself, which is this target's.
// The block form because a line-scoped directive reaches only the line right below it.
mod shutdown;
mod stacked_drafts;
mod status_read;
// And `stop-guard`, under the same block: it is a verb of
// this binary over `src/stopguard.rs` and `src/unwatched.rs`, and it answers off the run
// store every launch writes, so any change under `src/` can move what it decides: the crate
// is the narrowest edge it can honestly sit behind, as for `mod unwatched` beside it.
mod stop_guard;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod store;
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] each journey is a whole run, or a `plan review`, over the loopback GitHub board through the linked `github-projects` source, and what they exercise is the gate `taskgraph` installs, the sink the write-back worker reports into and the `engine` loop that journals it, so the crate is the narrowest edge they can honestly sit behind; same grounds as `mod linear_writeback` above.
mod store_requests;
mod summary;
mod surface;
mod surface_records;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] C4, C6a and C7 are
// checked in `templates`, `taskgraph`, `plancheck`, `driver` and `filter` at once, and the
// seam journeys drive the released `onetaskgraph` against the same store the engine links,
// so the crate is the narrowest edge they can honestly sit behind; same grounds as
// `mod criteria_rule` above.
mod templates;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod time_scale;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys drive a
// real supervised dispatch over the real sibling and read it back through `monitor`, `watch`,
// `status`, `transcript` and `scratch` — `views`, `watch`, `projection`, `journal`, `note`
// and `scratch` under `src/` at once, plus the repository's own `graphs/` and `personas/`
// the dispatch runs — so the crate is the narrowest edge they can honestly sit behind, as
// for `mod shutdown` above. An edge of their own would be a new project in the graph, and so
// a new required context in `ci.yml` and branch protection, which is not this change's to add.
mod transcript_refs;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod turns;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys read
// `docs/stop-guard.md` and `docs/contract-divergences.md` (the synopsis and shape drift
// checks) and drive `src/unpublished.rs`, `src/stopguard.rs` and `src/unwatched.rs`, so the
// documentation and source `e2eSource` names are exactly what should select them; the
// full-size workloads are the part that is expensive, and they are on their own edge in
// `tests/stop_verdict/`.
mod unpublished;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys reach
// every caller of the workspace-listing operations across `src/`, so the crate's edge is
// the narrowest they fit behind.
mod unreadable_sessions;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the reason is at the
// head of `tests/e2e/unwatched.rs` and is not restated here; this declaration is the other
// site the rule reads, and what it adds is only that the module belongs to this binary for
// the same reason `mod listing` above does — what it exercises is `watchers`, `unwatched`,
// `summary` and `views`, which any change under `src/` can move.
mod unwatched;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the labels these journeys
// read are set across `src/usage.rs`, `driver`, `executor`, `engine`, `flow` and `commandstep`,
// on every launch the engine makes, so the crate is the narrowest edge they can sit behind.
mod usage_labels;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] six journeys over the
// user's recorded words, each launching at most two short runs: what they exercise is
// `user_words` through `views`, `human_items`, `plancheck`, `driver` and `verbs` — the
// verbs of this binary — so the narrowest edge they can honestly sit behind is the crate's.
mod user_words;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod views;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the wake budget is
// decided by `watchers`, `unwatched`, `stopguard`, `summary`, `projection` and `driver`'s
// reply path at once, over the run store every launch writes, so any change under `src/`
// can move what it decides: the crate is the narrowest edge it can honestly sit behind, as
// for `mod unwatched` and `mod stop_guard` above.
mod wake_budget;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] twelve journeys,
// 15.1s together, driving the binary they test — cheaper than single journeys already in
// this file that nextest marks SLOW past 120s. The `onepipeline-note-journeys` edge the
// rule points at belongs to this project already and is unaffected by where this module
// sits; that project is edged on conversational cost, which this module has none of.
mod watch;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
mod withdrawn;
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the rule's relevance is a slow test or an external service, and this module is
// neither: ten offline journeys against local git and doubled agents, about twelve
// seconds together, driving this binary through its own dispatch path.
mod worktree_provisioning;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] four of its journeys
// wait past the write-back's sixty-second floor by construction, for the reason at the
// head of `tests/e2e/writeback_budget.rs`; this declaration is the other site the rule
// reads, and the module belongs to this binary for the reason the minute-long schedule
// journeys in `mod store` above do.
mod writeback_budget;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] one whole run of the
// comparable plan, measured at the store: it exercises writeback, engine and taskgraph
// together, so a narrower project edge would omit it from nx affected when the projection
// changes — the reason `mod writeback_projections` below records.
mod writeback_cost;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] These journeys exercise
// writeback, engine, and taskgraph together; a narrower project edge would omit them
// from nx affected when the projection changes.
mod writeback_projections;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys hold a
// write-back store call past its deadline on a journey's clock, for the reason at the head of
// `tests/e2e/writeback_overrun.rs`; they exercise `writeback`, `engine` and `taskgraph` together,
// so a narrower edge would omit them from nx affected when the projection changes — the reason
// `mod writeback_budget` above records.
mod writeback_overrun;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
