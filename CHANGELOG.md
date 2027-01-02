# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.146.0](https://github.com/nickderobertis/onepipeline/compare/v0.145.1...v0.146.0) - 2027-01-02

### Performance

- *(views)* answer every command that reads runs in under a second on a host with a long history ([#2195](https://github.com/nickderobertis/onepipeline/pull/2195))

## [0.145.1](https://github.com/nickderobertis/onepipeline/compare/v0.145.0...v0.145.1) - 2027-01-02

### Performance

- *(deps)* link the onevcs that reads history once, and commit the command profiler and synthetic host ([#2191](https://github.com/nickderobertis/onepipeline/pull/2191))

## [0.145.0](https://github.com/nickderobertis/onepipeline/compare/v0.144.2...v0.145.0) - 2027-01-01

### Fixed

- *(deps)* [**breaking**] link the libraries that record how a dispatched Codex turn starts ([#2190](https://github.com/nickderobertis/onepipeline/pull/2190))

## [0.144.2](https://github.com/nickderobertis/onepipeline/compare/v0.144.1...v0.144.2) - 2027-01-01

### Added

- *(transcript)* read and describe the file changes a worker made ([#2187](https://github.com/nickderobertis/onepipeline/pull/2187))

## [0.144.1](https://github.com/nickderobertis/onepipeline/compare/v0.144.0...v0.144.1) - 2027-01-01

### Added

- *(human-items)* deliver an answer to any live run of the project, or the next one that starts ([#2180](https://github.com/nickderobertis/onepipeline/pull/2180))

## [0.144.0](https://github.com/nickderobertis/onepipeline/compare/v0.143.0...v0.144.0) - 2027-01-01

### Fixed

- *(deps)* [**breaking**] link the plan store that reads spike reports as documents ([#2182](https://github.com/nickderobertis/onepipeline/pull/2182))

## [0.143.0](https://github.com/nickderobertis/onepipeline/compare/v0.142.0...v0.143.0) - 2027-01-01

### Added

- *(unpublished)* [**breaking**] discard only a project's branches that carry a named label ([#2179](https://github.com/nickderobertis/onepipeline/pull/2179))

## [0.142.0](https://github.com/nickderobertis/onepipeline/compare/v0.141.6...v0.142.0) - 2026-12-30

### Added

- *(launch)* [**breaking**] record which run and node started a run ([#2165](https://github.com/nickderobertis/onepipeline/pull/2165))

## [0.141.6](https://github.com/nickderobertis/onepipeline/compare/v0.141.5...v0.141.6) - 2026-12-28

### Added

- *(sealed)* run a configured command before every sealed branch export is prepared ([#2158](https://github.com/nickderobertis/onepipeline/pull/2158))

## [0.141.5](https://github.com/nickderobertis/onepipeline/compare/v0.141.4...v0.141.5) - 2026-12-28

### Fixed

- *(templates)* accept a task body the engine wrote from a live edit ([#2155](https://github.com/nickderobertis/onepipeline/pull/2155))
- *(deps)* link the onevcs that preserves a released retry of a held sealed branch ([#2153](https://github.com/nickderobertis/onepipeline/pull/2153))

## [0.141.4](https://github.com/nickderobertis/onepipeline/compare/v0.141.3...v0.141.4) - 2026-12-28

### Fixed

- *(continuation)* carry an open draft on under the repository's own merge policy ([#2152](https://github.com/nickderobertis/onepipeline/pull/2152))

## [0.141.3](https://github.com/nickderobertis/onepipeline/compare/v0.141.2...v0.141.3) - 2026-12-27

### Added

- *(sealed)* name the check that held every kind of sealed export ([#2148](https://github.com/nickderobertis/onepipeline/pull/2148))

## [0.141.2](https://github.com/nickderobertis/onepipeline/compare/v0.141.1...v0.141.2) - 2026-12-26

### Added

- *(sealed)* name the check and the kind of value that held a sealed export ([#2146](https://github.com/nickderobertis/onepipeline/pull/2146))

## [0.141.1](https://github.com/nickderobertis/onepipeline/compare/v0.141.0...v0.141.1) - 2026-12-25

### Fixed

- *(deps)* link the oneharness-core that reads and writes sealed files stored once ([#2144](https://github.com/nickderobertis/onepipeline/pull/2144))

## [0.141.0](https://github.com/nickderobertis/onepipeline/compare/v0.140.0...v0.141.0) - 2026-12-24

### Fixed

- *(deps)* [**breaking**] link the onevcs and onetaskgraph that keep one change per head and bind reviews to image content ([#2138](https://github.com/nickderobertis/onepipeline/pull/2138))

## [0.140.0](https://github.com/nickderobertis/onepipeline/compare/v0.139.6...v0.140.0) - 2026-12-24

### Added

- *(edits)* [**breaking**] keep a reworked task's approved body, and let reparent name new dependencies' release targets ([#2131](https://github.com/nickderobertis/onepipeline/pull/2131))

### Fixed

- *(deps)* [**breaking**] link the oneagentgraph and onejudge that show every dispatch judge its images labelled ([#2135](https://github.com/nickderobertis/onepipeline/pull/2135))

## [0.139.6](https://github.com/nickderobertis/onepipeline/compare/v0.139.5...v0.139.6) - 2026-12-23

### Fixed

- *(withdrawal)* keep a withdrawn change and its branch while a live node still continues that branch ([#2132](https://github.com/nickderobertis/onepipeline/pull/2132))

## [0.139.5](https://github.com/nickderobertis/onepipeline/compare/v0.139.4...v0.139.5) - 2026-12-23

### Fixed

- *(deps)* link the oneharness-core that gives supervised sealed Codex turns their domain's network ([#2123](https://github.com/nickderobertis/onepipeline/pull/2123))

## [0.139.4](https://github.com/nickderobertis/onepipeline/compare/v0.139.3...v0.139.4) - 2026-12-23

### Fixed

- *(domain)* answer every request a sealed process spools to the relay ([#2120](https://github.com/nickderobertis/onepipeline/pull/2120))

## [0.139.3](https://github.com/nickderobertis/onepipeline/compare/v0.139.2...v0.139.3) - 2026-12-22

### Fixed

- *(deps)* link the sandbox release that opens a domain network and sets billing per harness ([#2118](https://github.com/nickderobertis/onepipeline/pull/2118))

## [0.139.2](https://github.com/nickderobertis/onepipeline/compare/v0.139.1...v0.139.2) - 2026-12-21

### Added

- *(usage)* label every GitHub call the engine and its dispatches make with their run, flow, node and manager session ([#2116](https://github.com/nickderobertis/onepipeline/pull/2116))

## [0.139.1](https://github.com/nickderobertis/onepipeline/compare/v0.139.0...v0.139.1) - 2026-12-21

### Fixed

- *(deps)* link the onevcs that drops superseded recovery cache answers ([#2114](https://github.com/nickderobertis/onepipeline/pull/2114))

## [0.139.0](https://github.com/nickderobertis/onepipeline/compare/v0.138.0...v0.139.0) - 2026-12-17

### Added

- [**breaking**] continue partially run plans after abrupt host loss ([#2108](https://github.com/nickderobertis/onepipeline/pull/2108))

## [0.138.0](https://github.com/nickderobertis/onepipeline/compare/v0.137.0...v0.138.0) - 2026-12-16

### Added

- *(plan)* launch reviewed board plans across hosts ([#2100](https://github.com/nickderobertis/onepipeline/pull/2100))

## [0.137.0](https://github.com/nickderobertis/onepipeline/compare/v0.136.3...v0.137.0) - 2026-12-15

### Added

- [**breaking**] allow explicit draft closure when dropping plan work ([#2096](https://github.com/nickderobertis/onepipeline/pull/2096))

## [0.136.3](https://github.com/nickderobertis/onepipeline/compare/v0.136.2...v0.136.3) - 2026-12-15

### Performance

- *(plan)* check a plan's outputs through onetaskgraph's batched attestation check ([#2097](https://github.com/nickderobertis/onepipeline/pull/2097))

## [0.136.2](https://github.com/nickderobertis/onepipeline/compare/v0.136.1...v0.136.2) - 2026-12-14

### Performance

- *(plan)* read a plan's registered outputs and their attestations in a fixed number of store reads ([#2090](https://github.com/nickderobertis/onepipeline/pull/2090))

## [0.136.1](https://github.com/nickderobertis/onepipeline/compare/v0.136.0...v0.136.1) - 2026-12-14

### Fixed

- *(plan)* keep a reviewed plan output's attestation valid through a tracker's Markdown rewrite ([#2087](https://github.com/nickderobertis/onepipeline/pull/2087))

## [0.136.0](https://github.com/nickderobertis/onepipeline/compare/v0.135.3...v0.136.0) - 2026-12-14

### Fixed

- *(deps)* [**breaking**] carry resumed limit fallback through the engine ([#2083](https://github.com/nickderobertis/onepipeline/pull/2083))

## [0.135.3](https://github.com/nickderobertis/onepipeline/compare/v0.135.2...v0.135.3) - 2026-12-13

### Fixed

- *(deps)* link the onevcs that reads private submodule workspaces in the public boundary check ([#2080](https://github.com/nickderobertis/onepipeline/pull/2080))

## [0.135.2](https://github.com/nickderobertis/onepipeline/compare/v0.135.1...v0.135.2) - 2026-12-13

### Fixed

- *(domain)* link the libraries that resume sealed sessions, and give a relayed follow-up draft its sealed config ([#2078](https://github.com/nickderobertis/onepipeline/pull/2078))

## [0.135.1](https://github.com/nickderobertis/onepipeline/compare/v0.135.0...v0.135.1) - 2026-12-13

### Fixed

- *(deps)* link oneharness-core 0.40.1, the newest its requirement permits ([#2068](https://github.com/nickderobertis/onepipeline/pull/2068))
- *(deps)* link the onetaskgraph whose plan reviews survive a tracker's Markdown rewrites ([#2066](https://github.com/nickderobertis/onepipeline/pull/2066))

## [0.135.0](https://github.com/nickderobertis/onepipeline/compare/v0.134.1...v0.135.0) - 2026-12-13

### Added

- *(plan)* register a plan's outputs beside its tasks and offer them to the plan review ([#2064](https://github.com/nickderobertis/onepipeline/pull/2064))

## [0.134.1](https://github.com/nickderobertis/onepipeline/compare/v0.134.0...v0.134.1) - 2026-12-12

### Performance

- *(human-items)* link the store that copies a several-repository action item in 4 requests ([#2061](https://github.com/nickderobertis/onepipeline/pull/2061))

## [0.134.0](https://github.com/nickderobertis/onepipeline/compare/v0.133.2...v0.134.0) - 2026-12-12

### Added

- *(skills)* [**breaking**] record a permalink to each SKILL.md a dispatch's worker received ([#2049](https://github.com/nickderobertis/onepipeline/pull/2049))

## [0.133.2](https://github.com/nickderobertis/onepipeline/compare/v0.133.1...v0.133.2) - 2026-12-12

### Fixed

- *(human-items)* copy only a write's own task to the board, and ask visibility through the cached policy ([#2044](https://github.com/nickderobertis/onepipeline/pull/2044))

## [0.133.1](https://github.com/nickderobertis/onepipeline/compare/v0.133.0...v0.133.1) - 2026-12-12

### Fixed

- *(deps)* link the onevcs whose publication watch reads each check execution once ([#2050](https://github.com/nickderobertis/onepipeline/pull/2050))

## [0.133.0](https://github.com/nickderobertis/onepipeline/compare/v0.132.2...v0.133.0) - 2026-12-12

### Added

- *(notes)* offer a live note past pending turn-end notes and show every pending note's wait in status ([#2046](https://github.com/nickderobertis/onepipeline/pull/2046))

## [0.132.2](https://github.com/nickderobertis/onepipeline/compare/v0.132.1...v0.132.2) - 2026-12-12

### Added

- *(concurrency)* run preserve-only work beside live holders and wait on a cross-run dependency ([#2047](https://github.com/nickderobertis/onepipeline/pull/2047))

## [0.132.1](https://github.com/nickderobertis/onepipeline/compare/v0.132.0...v0.132.1) - 2026-12-11

### Fixed

- *(writeback)* store a retried dependency's consumes under its stable task id ([#2041](https://github.com/nickderobertis/onepipeline/pull/2041))

## [0.132.0](https://github.com/nickderobertis/onepipeline/compare/v0.131.0...v0.132.0) - 2026-12-11

### Fixed

- *(branch)* [**breaking**] keep a private task's identities out of a public repository's branch name ([#2040](https://github.com/nickderobertis/onepipeline/pull/2040))

## [0.131.0](https://github.com/nickderobertis/onepipeline/compare/v0.130.0...v0.131.0) - 2026-12-10

### Added

- *(domain)* screen every stored string of a cleared manager's replies through the domain's reply export ([#2030](https://github.com/nickderobertis/onepipeline/pull/2030))

## [0.130.0](https://github.com/nickderobertis/onepipeline/compare/v0.129.3...v0.130.0) - 2026-12-10

### Added

- *(domain)* [**breaking**] dispatch sealed nodes and let only exported content leave their domain ([#2023](https://github.com/nickderobertis/onepipeline/pull/2023))

## [0.129.3](https://github.com/nickderobertis/onepipeline/compare/v0.129.2...v0.129.3) - 2026-12-10

### Fixed

- *(deps)* link onetaskgraph 0.18.5, so a user layer's Linear source may set new_projects ([#2024](https://github.com/nickderobertis/onepipeline/pull/2024))

## [0.129.2](https://github.com/nickderobertis/onepipeline/compare/v0.129.1...v0.129.2) - 2026-12-09

### Added

- reopen an approved item after its step is attested by undoing its approval ([#2019](https://github.com/nickderobertis/onepipeline/pull/2019))

## [0.129.1](https://github.com/nickderobertis/onepipeline/compare/v0.129.0...v0.129.1) - 2026-12-09

### Added

- *(store)* journal each plan-store request a board did not answer, on the idle-safe onetaskgraph ([#2011](https://github.com/nickderobertis/onepipeline/pull/2011))

## [0.129.0](https://github.com/nickderobertis/onepipeline/compare/v0.128.0...v0.129.0) - 2026-12-08

### Added

- [**breaking**] connect plan human items to configured approval adapters ([#2009](https://github.com/nickderobertis/onepipeline/pull/2009))

## [0.128.0](https://github.com/nickderobertis/onepipeline/compare/v0.127.5...v0.128.0) - 2026-12-08

### Added

- *(plan)* [**breaking**] let a plan node name the repository skills its worker must use, refusing a missing one before dispatch ([#2004](https://github.com/nickderobertis/onepipeline/pull/2004))

## [0.127.5](https://github.com/nickderobertis/onepipeline/compare/v0.127.4...v0.127.5) - 2026-12-07

### Fixed

- *(deps)* link the onetaskgraph whose public copy reads only the private records it names ([#1996](https://github.com/nickderobertis/onepipeline/pull/1996))

## [0.127.4](https://github.com/nickderobertis/onepipeline/compare/v0.127.3...v0.127.4) - 2026-12-06

### Fixed

- *(writeback)* double a write's deadline on each overrun, stop after the fourth, and log every streak's length ([#1995](https://github.com/nickderobertis/onepipeline/pull/1995))
- *(watch)* end a cursored watch only on a surface newly visible after its cursor ([#1978](https://github.com/nickderobertis/onepipeline/pull/1978))

## [0.127.3](https://github.com/nickderobertis/onepipeline/compare/v0.127.2...v0.127.3) - 2026-12-04

### Fixed

- *(driver)* keep a redo held for workspace capacity driven until both continuations complete ([#1974](https://github.com/nickderobertis/onepipeline/pull/1974))

## [0.127.2](https://github.com/nickderobertis/onepipeline/compare/v0.127.1...v0.127.2) - 2026-12-04

### Fixed

- *(deps)* link the onevcs that reads a repository's auto-merge setting through gh's GraphQL API ([#1975](https://github.com/nickderobertis/onepipeline/pull/1975))

## [0.127.1](https://github.com/nickderobertis/onepipeline/compare/v0.127.0...v0.127.1) - 2026-12-04

### Fixed

- *(agentgraph)* leave no retained-launch task file in the temporary directory ([#1972](https://github.com/nickderobertis/onepipeline/pull/1972))

## [0.127.0](https://github.com/nickderobertis/onepipeline/compare/v0.126.3...v0.127.0) - 2026-12-04

### Added

- *(hooks)* [**breaking**] move a run's launch-recorded hook to its replacement through a journalled migration ([#1964](https://github.com/nickderobertis/onepipeline/pull/1964))

### Fixed

- *(start)* check renderings only of the tasks a continuing launch can dispatch ([#1969](https://github.com/nickderobertis/onepipeline/pull/1969))

## [0.126.3](https://github.com/nickderobertis/onepipeline/compare/v0.126.2...v0.126.3) - 2026-12-04

### Fixed

- *(cancel)* finish a cooperatively cancelled dispatch's conversation once its worker stops ([#1965](https://github.com/nickderobertis/onepipeline/pull/1965))

## [0.126.2](https://github.com/nickderobertis/onepipeline/compare/v0.126.1...v0.126.2) - 2026-12-04

### Fixed

- *(plan-edit-hook)* name the node a retry replaces and leave it out of the plan context ([#1961](https://github.com/nickderobertis/onepipeline/pull/1961))

## [0.126.0](https://github.com/nickderobertis/onepipeline/compare/v0.125.0...v0.126.0) - 2026-12-03

### Fixed

- *(drive)* [**breaking**] carry a retained dispatch's task in a file instead of one argument ([#1949](https://github.com/nickderobertis/onepipeline/pull/1949))

## [0.125.0](https://github.com/nickderobertis/onepipeline/compare/v0.124.2...v0.125.0) - 2026-12-03

### Added

- *(deps)* [**breaking**] link the onejudge and oneagentgraph that compact a paused member's conversation on either side ([#1938](https://github.com/nickderobertis/onepipeline/pull/1938))

## [0.124.2](https://github.com/nickderobertis/onepipeline/compare/v0.124.1...v0.124.2) - 2026-12-03

### Added

- *(plan)* name each task's repository in the plan-edit hook document's context ([#1936](https://github.com/nickderobertis/onepipeline/pull/1936))

## [0.124.1](https://github.com/nickderobertis/onepipeline/compare/v0.124.0...v0.124.1) - 2026-12-02

### Fixed

- *(edits)* retitle a running node's change before it is recorded or lands ([#1932](https://github.com/nickderobertis/onepipeline/pull/1932))
- *(verbs)* read a run by the public id its launch recorded ([#1931](https://github.com/nickderobertis/onepipeline/pull/1931))

## [0.124.0](https://github.com/nickderobertis/onepipeline/compare/v0.123.1...v0.124.0) - 2026-12-01

### Added

- *(start)* [**breaking**] carry a finished plan's edits, removals and additions onto its drafts on relaunch ([#1921](https://github.com/nickderobertis/onepipeline/pull/1921))

## [0.123.1](https://github.com/nickderobertis/onepipeline/compare/v0.123.0...v0.123.1) - 2026-12-01

### Added

- *(labels)* let a label value hold any run id the engine mints ([#1922](https://github.com/nickderobertis/onepipeline/pull/1922))

## [0.123.0](https://github.com/nickderobertis/onepipeline/compare/v0.122.0...v0.123.0) - 2026-11-30

### Added

- *(provenance)* [**breaking**] show a run's launching session, record item answers into it, and hold user-attributed words to it ([#1917](https://github.com/nickderobertis/onepipeline/pull/1917))

## [0.122.0](https://github.com/nickderobertis/onepipeline/compare/v0.121.2...v0.122.0) - 2026-11-30

### Added

- *(plan)* [**breaking**] acceptance criteria that name their verifier, merge-path-verified ones held to the merge path's checks ([#1915](https://github.com/nickderobertis/onepipeline/pull/1915))

## [0.121.2](https://github.com/nickderobertis/onepipeline/compare/v0.121.1...v0.121.2) - 2026-11-27

### Fixed

- *(ci)* fit each Release build job inside its 30-minute limit so a tagged release always publishes ([#1900](https://github.com/nickderobertis/onepipeline/pull/1900))

## [0.121.1](https://github.com/nickderobertis/onepipeline/compare/v0.121.0...v0.121.1) - 2026-11-27

### Performance

- *(vcs)* adopt the onevcs release that keeps git answers on ReFS Dev Drives ([#1896](https://github.com/nickderobertis/onepipeline/pull/1896))

## [0.121.0](https://github.com/nickderobertis/onepipeline/compare/v0.120.5...v0.121.0) - 2026-11-27

### Added

- *(writeback)* [**breaking**] link the store that adds in-review and show a review stop as in-review on the plan board ([#1873](https://github.com/nickderobertis/onepipeline/pull/1873))

### Fixed

- *(tests)* remove the causes of the tests that fail intermittently on CI runners ([#1893](https://github.com/nickderobertis/onepipeline/pull/1893))

## [0.120.5](https://github.com/nickderobertis/onepipeline/compare/v0.120.4...v0.120.5) - 2026-11-26

### Performance

- *(vcs)* start fewer git processes per engine pass, on the onevcs release that reads with fewer ([#1879](https://github.com/nickderobertis/onepipeline/pull/1879))

## [0.120.4](https://github.com/nickderobertis/onepipeline/compare/v0.120.3...v0.120.4) - 2026-11-26

### Performance

- *(startup)* build the event registry only when a verb first needs it, on the bus that compiles lazily ([#1872](https://github.com/nickderobertis/onepipeline/pull/1872))

## [0.120.3](https://github.com/nickderobertis/onepipeline/compare/v0.120.2...v0.120.3) - 2026-11-25

### Fixed

- *(dispatch-env)* stop a failing dispatch env hook's refusal costing tens of seconds on macOS ([#1860](https://github.com/nickderobertis/onepipeline/pull/1860))

## [0.120.2](https://github.com/nickderobertis/onepipeline/compare/v0.120.1...v0.120.2) - 2026-11-25

### Added

- *(spans)* record spans on the in-process driver's threads ([#1863](https://github.com/nickderobertis/onepipeline/pull/1863))

## [0.120.1](https://github.com/nickderobertis/onepipeline/compare/v0.120.0...v0.120.1) - 2026-11-25

### Fixed

- *(tests)* make the host-hold and projection-backoff journeys deterministic ([#1848](https://github.com/nickderobertis/onepipeline/pull/1848))

## [0.120.0](https://github.com/nickderobertis/onepipeline/compare/v0.119.2...v0.120.0) - 2026-11-24

### Added

- *(unwatched)* stop owing a watch on a run that waits only on a person ([#1841](https://github.com/nickderobertis/onepipeline/pull/1841))

## [0.119.2](https://github.com/nickderobertis/onepipeline/compare/v0.119.1...v0.119.2) - 2026-11-24

### Fixed

- *(deps)* link the onevcs that waits out a host rate limit and answers holder reads in one pass ([#1834](https://github.com/nickderobertis/onepipeline/pull/1834))

## [0.119.0](https://github.com/nickderobertis/onepipeline/compare/v0.118.2...v0.119.0) - 2026-11-23

### Added

- *(redo)* tell a redone node which dependencies changed, and keep authored values on plan write-back ([#1827](https://github.com/nickderobertis/onepipeline/pull/1827))

## [0.118.1](https://github.com/nickderobertis/onepipeline/compare/v0.118.0...v0.118.1) - 2026-11-23

### Fixed

- *(plan)* let a node that lands nothing depend on a preserve node ([#1803](https://github.com/nickderobertis/onepipeline/pull/1803))

## [0.118.0](https://github.com/nickderobertis/onepipeline/compare/v0.117.4...v0.118.0) - 2026-11-22

### Added

- *(deps)* [**breaking**] link the plan store that closes duplicates, reads quota and lists only open board items ([#1796](https://github.com/nickderobertis/onepipeline/pull/1796))

## [0.117.4](https://github.com/nickderobertis/onepipeline/compare/v0.117.3...v0.117.4) - 2026-11-22

### Fixed

- *(deps)* link the onetaskgraph whose project copy reads a board without a request per task ([#1791](https://github.com/nickderobertis/onepipeline/pull/1791))

## [0.117.3](https://github.com/nickderobertis/onepipeline/compare/v0.117.2...v0.117.3) - 2026-11-21

### Fixed

- *(hooks)* fire the run-end hook for the ending a settle reaches after the driver exited ([#1765](https://github.com/nickderobertis/onepipeline/pull/1765))

## [0.117.2](https://github.com/nickderobertis/onepipeline/compare/v0.117.1...v0.117.2) - 2026-11-21

### Fixed

- *(deps)* link the store whose Linear batch reads accept issue keys ([#1761](https://github.com/nickderobertis/onepipeline/pull/1761))

## [0.117.1](https://github.com/nickderobertis/onepipeline/compare/v0.117.0...v0.117.1) - 2026-11-21

### Added

- *(profile)* attribute event-registry startup to vocabulary, schemas and validators ([#1760](https://github.com/nickderobertis/onepipeline/pull/1760))

## [0.117.0](https://github.com/nickderobertis/onepipeline/compare/v0.116.2...v0.117.0) - 2026-11-21

### Added

- *(human-items)* [**breaking**] retire an item as expired once a condition it declares holds ([#1745](https://github.com/nickderobertis/onepipeline/pull/1745))

## [0.116.2](https://github.com/nickderobertis/onepipeline/compare/v0.116.1...v0.116.2) - 2026-11-20

### Performance

- *(vcs)* read each repository's landings once per pass ([#1754](https://github.com/nickderobertis/onepipeline/pull/1754))

## [0.116.1](https://github.com/nickderobertis/onepipeline/compare/v0.116.0...v0.116.1) - 2026-11-20

### Added

- *(edits)* record a one-line summary and the node on every refused edit, and link its surface to it ([#1747](https://github.com/nickderobertis/onepipeline/pull/1747))

## [0.116.0](https://github.com/nickderobertis/onepipeline/compare/v0.115.1...v0.116.0) - 2026-11-20

### Added

- *(deps)* [**breaking**] link the plan store with filtered checks and copy overrides, and the version control with declared installs ([#1749](https://github.com/nickderobertis/onepipeline/pull/1749))
- *(start)* [**breaking**] redo changed work and its dependents by default, keep driving after a decision, dry-run a project discard ([#1721](https://github.com/nickderobertis/onepipeline/pull/1721))

## [0.115.1](https://github.com/nickderobertis/onepipeline/compare/v0.115.0...v0.115.1) - 2026-11-20

### Fixed

- *(deps)* link the store that keeps Linear metadata in a collapsed block ([#1743](https://github.com/nickderobertis/onepipeline/pull/1743))

## [0.115.0](https://github.com/nickderobertis/onepipeline/compare/v0.114.1...v0.115.0) - 2026-11-19

### Added

- *(deps)* [**breaking**] link the onetaskgraph release whose project graph names each task's location ([#1717](https://github.com/nickderobertis/onepipeline/pull/1717))

## [0.114.1](https://github.com/nickderobertis/onepipeline/compare/v0.114.0...v0.114.1) - 2026-11-19

### Added

- *(profile)* time each onepipeline invocation by span on request, and attribute it in the test profile ([#1700](https://github.com/nickderobertis/onepipeline/pull/1700))

### Fixed

- *(test)* keep the flow-watch wake-budget journey deterministic on a slow runner ([#1706](https://github.com/nickderobertis/onepipeline/pull/1706))

## [0.114.0](https://github.com/nickderobertis/onepipeline/compare/v0.113.6...v0.114.0) - 2026-11-18

### Added

- let a node's guard settle it as not needed before anything is dispatched ([#1692](https://github.com/nickderobertis/onepipeline/pull/1692))

### Fixed

- *(deps)* link the oneagentgraph, onejudge and oneharness-core that read the Codex git-check setting ([#1697](https://github.com/nickderobertis/onepipeline/pull/1697))

## [0.113.6](https://github.com/nickderobertis/onepipeline/compare/v0.113.5...v0.113.6) - 2026-11-18

### Added

- record what readers need, and let human items offer choices and quote step outputs ([#1689](https://github.com/nickderobertis/onepipeline/pull/1689))

## [0.113.5](https://github.com/nickderobertis/onepipeline/compare/v0.113.4...v0.113.5) - 2026-11-18

### Added

- *(start)* re-dispatch a settled node on the branch it kept with --redo, and print the write-back's own keys ([#1690](https://github.com/nickderobertis/onepipeline/pull/1690))

### Performance

- *(deps)* resolve the privateterms release that builds a matcher with less work ([#1682](https://github.com/nickderobertis/onepipeline/pull/1682))
- *(deps)* link the onevcs that answers its one-name git reads in process ([#1668](https://github.com/nickderobertis/onepipeline/pull/1668))

## [0.113.4](https://github.com/nickderobertis/onepipeline/compare/v0.113.3...v0.113.4) - 2026-11-17

### Fixed

- *(deps)* link the oneagentgraph whose engineer persona proves one-off work once ([#1667](https://github.com/nickderobertis/onepipeline/pull/1667))

## [0.113.3](https://github.com/nickderobertis/onepipeline/compare/v0.113.2...v0.113.3) - 2026-11-16

### Fixed

- *(deps)* link the onevcs whose warm host-wide read answers in under a second ([#1629](https://github.com/nickderobertis/onepipeline/pull/1629))

## [0.113.2](https://github.com/nickderobertis/onepipeline/compare/v0.113.1...v0.113.2) - 2026-11-15

### Fixed

- *(land,sys)* close an interrupted landing's cleanup race and read macOS process start times without spawning ps ([#1596](https://github.com/nickderobertis/onepipeline/pull/1596))

## [0.113.1](https://github.com/nickderobertis/onepipeline/compare/v0.113.0...v0.113.1) - 2026-11-14

### Fixed

- *(deps)* link the plan store whose attestations survive a copy ([#1582](https://github.com/nickderobertis/onepipeline/pull/1582))

## [0.113.0](https://github.com/nickderobertis/onepipeline/compare/v0.112.0...v0.113.0) - 2026-11-14

### Added

- *(deps)* [**breaking**] link the onetaskgraph release that projects lists and maps onto board fields ([#1583](https://github.com/nickderobertis/onepipeline/pull/1583))

## [0.112.0](https://github.com/nickderobertis/onepipeline/compare/v0.111.0...v0.112.0) - 2026-11-14

### Added

- *(channel)* [**breaking**] let decline-ruling take its reason as an argument ([#1578](https://github.com/nickderobertis/onepipeline/pull/1578))

## [0.111.0](https://github.com/nickderobertis/onepipeline/compare/v0.110.2...v0.111.0) - 2026-11-13

### Added

- *(deps)* [**breaking**] link the onevcs that reads a repository's declared publication policy ([#1571](https://github.com/nickderobertis/onepipeline/pull/1571))

## [0.110.2](https://github.com/nickderobertis/onepipeline/compare/v0.110.1...v0.110.2) - 2026-11-13

### Added

- link the released store, judge, graph and onevcs crates and refuse adoptions onevcs says cannot complete ([#1543](https://github.com/nickderobertis/onepipeline/pull/1543))

## [0.110.1](https://github.com/nickderobertis/onepipeline/compare/v0.110.0...v0.110.1) - 2026-11-13

### Performance

- read a run's record heads at the cost of its skim ([#1544](https://github.com/nickderobertis/onepipeline/pull/1544))

## [0.110.0](https://github.com/nickderobertis/onepipeline/compare/v0.109.1...v0.110.0) - 2026-11-12

### Added

- *(channel)* [**breaking**] record whether a ruling is the user's or the manager's and let a dispatch decline a manager's ([#1529](https://github.com/nickderobertis/onepipeline/pull/1529))

## [0.109.1](https://github.com/nickderobertis/onepipeline/compare/v0.109.0...v0.109.1) - 2026-11-12

### Added

- read a run's record heads and fetch whole records by handle ([#1526](https://github.com/nickderobertis/onepipeline/pull/1526))

### Fixed

- *(deps)* link the onevcs whose warm host-wide read re-derives no unchanged branch ([#1531](https://github.com/nickderobertis/onepipeline/pull/1531))

## [0.109.0](https://github.com/nickderobertis/onepipeline/compare/v0.108.0...v0.109.0) - 2026-11-11

### Added

- *(deps)* [**breaking**] link the onetaskgraph release that translates expandable blocks ([#1525](https://github.com/nickderobertis/onepipeline/pull/1525))

### Fixed

- *(budgets)* judge the host view's own cost, not one read a busy runner slowed ([#1524](https://github.com/nickderobertis/onepipeline/pull/1524))

## [0.108.0](https://github.com/nickderobertis/onepipeline/compare/v0.107.0...v0.108.0) - 2026-11-11

### Added

- *(observer)* [**breaking**] remove the built-in clock reset ([#1521](https://github.com/nickderobertis/onepipeline/pull/1521))

## [0.107.0](https://github.com/nickderobertis/onepipeline/compare/v0.106.4...v0.107.0) - 2026-11-11

### Added

- *(channel)* [**breaking**] link the bus without validators, and refuse offers to runs launched with them ([#1519](https://github.com/nickderobertis/onepipeline/pull/1519))

## [0.106.4](https://github.com/nickderobertis/onepipeline/compare/v0.106.3...v0.106.4) - 2026-11-11

### Fixed

- *(deps)* answer every unpublished read in a second, and acknowledge any branch ([#1511](https://github.com/nickderobertis/onepipeline/pull/1511))

## [0.106.3](https://github.com/nickderobertis/onepipeline/compare/v0.106.2...v0.106.3) - 2026-11-10

### Fixed

- *(deps)* link oneagentgraph 0.11.4 so a reset scheduled note waits a whole interval ([#1514](https://github.com/nickderobertis/onepipeline/pull/1514))

## [0.106.2](https://github.com/nickderobertis/onepipeline/compare/v0.106.1...v0.106.2) - 2026-11-10

### Added

- command steps, launch checks and a live-edit hook ([#1510](https://github.com/nickderobertis/onepipeline/pull/1510))

## [0.106.1](https://github.com/nickderobertis/onepipeline/compare/v0.106.0...v0.106.1) - 2026-11-10

### Fixed

- a view refresh of a rewritten journal cannot hang on Windows ([#1509](https://github.com/nickderobertis/onepipeline/pull/1509))

## [0.106.0](https://github.com/nickderobertis/onepipeline/compare/v0.105.0...v0.106.0) - 2026-11-10

### Added

- *(observer)* [**breaking**] let the observer graph follow the run journal, and deprecate the built-in clock reset ([#1483](https://github.com/nickderobertis/onepipeline/pull/1483))

### Fixed

- make the in-use maintenance sweep journey pass reliably on Windows ([#1504](https://github.com/nickderobertis/onepipeline/pull/1504))
- give CI's failed-test re-runs what the live smoke needs ([#1501](https://github.com/nickderobertis/onepipeline/pull/1501))

## [0.105.0](https://github.com/nickderobertis/onepipeline/compare/v0.104.0...v0.105.0) - 2026-11-09

### Added

- *(channel)* [**breaking**] run the bus's message hooks, and state a dropped or changed envelope in the receipt ([#1491](https://github.com/nickderobertis/onepipeline/pull/1491))

### Breaking

- *(channel)* `--envelope-reviewer` is a hook in behaviour: a reviewer now passes by printing the document it read, and an existing reviewer that prints nothing on a pass is refused as unjudged; its stdout is the document, so narration belongs on stderr
- *(channel)* `verbs::ReplyOutcome` gains `Dropped`, `verbs::Receipt` gains `changed` and `commands_dropped`, and `RecordedBusConfig::config` exposes the `onemessagebus` 0.10 types

### Added

- *(channel)* run the bus's hooks on every planner-channel offer: a reply, its command envelope and a surface are applied as the hooks left them, drops are recorded by the bus, and `onepipeline ask` answers `dropped` for a question a hook dropped

## [0.104.0](https://github.com/nickderobertis/onepipeline/compare/v0.103.0...v0.104.0) - 2026-11-09

### Added

- *(human-items)* [**breaking**] offer choices on a question, record choice and text answers, and answer several items as one batch ([#1485](https://github.com/nickderobertis/onepipeline/pull/1485))

## [0.103.0](https://github.com/nickderobertis/onepipeline/compare/v0.102.3...v0.103.0) - 2026-11-09

### Added

- *(dispatch)* [**breaking**] show a failed worktree provisioning to the worker and the manager ([#1482](https://github.com/nickderobertis/onepipeline/pull/1482))
- [**breaking**] status stops asking providers by default; long runs read faster ([#1455](https://github.com/nickderobertis/onepipeline/pull/1455))

### Fixed

- make the driver-panic and pacemaker-reset journeys reliable ([#1479](https://github.com/nickderobertis/onepipeline/pull/1479))
- *(deps)* link the onetaskgraph release that finds earlier Linear counterparts ([#1480](https://github.com/nickderobertis/onepipeline/pull/1480))

## [0.102.3](https://github.com/nickderobertis/onepipeline/compare/v0.102.2...v0.102.3) - 2026-11-08

### Fixed

- *(writeback)* stop settlement write-backs reading an item to screen stored terms ([#1456](https://github.com/nickderobertis/onepipeline/pull/1456))
- *(deps)* link the onetaskgraph release that copies reference-style links to Linear inline ([#1458](https://github.com/nickderobertis/onepipeline/pull/1458))

## [0.102.1](https://github.com/nickderobertis/onepipeline/compare/v0.102.0...v0.102.1) - 2026-11-07

### Fixed

- *(ci)* put real numbers in the onepipeline budget report ([#1450](https://github.com/nickderobertis/onepipeline/pull/1450))

## [0.102.0](https://github.com/nickderobertis/onepipeline/compare/v0.101.5...v0.102.0) - 2026-11-07

### Added

- *(human-items)* [**breaking**] reopen items, add notes afterwards, and declare an undo for a completion script ([#1446](https://github.com/nickderobertis/onepipeline/pull/1446))

### Fixed

- *(deps)* link the onetaskgraph release that rewrites private-destination reference links ([#1442](https://github.com/nickderobertis/onepipeline/pull/1442))

## [0.101.5](https://github.com/nickderobertis/onepipeline/compare/v0.101.4...v0.101.5) - 2026-11-06

### Added

- *(ci)* report every budget on onepipeline pull requests ([#1416](https://github.com/nickderobertis/onepipeline/pull/1416))

## [0.101.4](https://github.com/nickderobertis/onepipeline/compare/v0.101.3...v0.101.4) - 2026-11-06

### Fixed

- *(deps)* link the plan store that keeps copied design-document references working ([#1414](https://github.com/nickderobertis/onepipeline/pull/1414))

## [0.101.3](https://github.com/nickderobertis/onepipeline/compare/v0.101.2...v0.101.3) - 2026-11-06

### Fixed

- *(deps)* link the onetaskgraph release that keeps copied private-source section links ([#1412](https://github.com/nickderobertis/onepipeline/pull/1412))

## [0.101.2](https://github.com/nickderobertis/onepipeline/compare/v0.101.1...v0.101.2) - 2026-11-05

### Added

- *(deps)* link the onevcs and plan store that rewrite declared private terms on screened writes ([#1407](https://github.com/nickderobertis/onepipeline/pull/1407))

## [0.101.1](https://github.com/nickderobertis/onepipeline/compare/v0.101.0...v0.101.1) - 2026-11-05

### Fixed

- *(test)* keep two CI checks from failing on runner load ([#1406](https://github.com/nickderobertis/onepipeline/pull/1406))

## [0.101.0](https://github.com/nickderobertis/onepipeline/compare/v0.100.0...v0.101.0) - 2026-11-04

### Added

- *(boundary)* [**breaking**] link the onevcs whose export carries every file, and carry its opaque patterns ([#1396](https://github.com/nickderobertis/onepipeline/pull/1396))

### Fixed

- *(deps)* link the onetaskgraph release that keeps private homes out of section links ([#1395](https://github.com/nickderobertis/onepipeline/pull/1395))

## [0.100.0](https://github.com/nickderobertis/onepipeline/compare/v0.99.0...v0.100.0) - 2026-11-04

### Added

- surface each failing check, required or not, and what holds a release ([#1382](https://github.com/nickderobertis/onepipeline/pull/1382))

### Fixed

- *(test)* wait for the re-read red check to be recorded before the run settles ([#1394](https://github.com/nickderobertis/onepipeline/pull/1394))

## [0.99.0](https://github.com/nickderobertis/onepipeline/compare/v0.98.4...v0.99.0) - 2026-11-03

### Added

- *(deps)* [**breaking**] link the onetaskgraph release that lands section links on their headings ([#1385](https://github.com/nickderobertis/onepipeline/pull/1385))

## [0.98.4](https://github.com/nickderobertis/onepipeline/compare/v0.98.3...v0.98.4) - 2026-11-03

### Fixed

- *(deps)* link the plan store that creates new Linear projects again ([#1384](https://github.com/nickderobertis/onepipeline/pull/1384))

## [0.98.3](https://github.com/nickderobertis/onepipeline/compare/v0.98.2...v0.98.3) - 2026-11-03

### Fixed

- *(plans)* read a plan from its own source and retry export ends in any reply ([#1379](https://github.com/nickderobertis/onepipeline/pull/1379))

## [0.98.2](https://github.com/nickderobertis/onepipeline/compare/v0.98.1...v0.98.2) - 2026-11-02

### Fixed

- *(writeback)* hold home completion until the last projection lands ([#1356](https://github.com/nickderobertis/onepipeline/pull/1356))

## [0.98.1](https://github.com/nickderobertis/onepipeline/compare/v0.98.0...v0.98.1) - 2026-11-02

### Fixed

- *(takeover)* mint a successor id distinct from the displaced driver's ([#1352](https://github.com/nickderobertis/onepipeline/pull/1352))

## [0.98.0](https://github.com/nickderobertis/onepipeline/compare/v0.97.5...v0.98.0) - 2026-11-02

### Added

- summarize human items by default and scope them to the asking session ([#1353](https://github.com/nickderobertis/onepipeline/pull/1353))

### Fixed

- *(reply)* [**breaking**] let a note applied with nothing driving be withdrawn ([#1350](https://github.com/nickderobertis/onepipeline/pull/1350))
- project a plan's human items onto the configured human board ([#1344](https://github.com/nickderobertis/onepipeline/pull/1344))

## [0.97.5](https://github.com/nickderobertis/onepipeline/compare/v0.97.4...v0.97.5) - 2026-11-02

### Fixed

- keep a stop's answer when it runs inside the run it stops ([#1351](https://github.com/nickderobertis/onepipeline/pull/1351))

## [0.97.3](https://github.com/nickderobertis/onepipeline/compare/v0.97.2...v0.97.3) - 2026-11-01

### Fixed

- make the retry-safe create and authoring recovery journeys pass on Windows ([#1333](https://github.com/nickderobertis/onepipeline/pull/1333))
- *(test)* let the library tests compile on Windows again ([#1330](https://github.com/nickderobertis/onepipeline/pull/1330))

## [0.97.2](https://github.com/nickderobertis/onepipeline/compare/v0.97.1...v0.97.2) - 2026-10-31

### Added

- *(deps)* link the plan store that makes a create safe to retry and guards its writes ([#1325](https://github.com/nickderobertis/onepipeline/pull/1325))

## [0.97.1](https://github.com/nickderobertis/onepipeline/compare/v0.97.0...v0.97.1) - 2026-10-31

### Performance

- cut onepipeline's per-test cost in the e2e suite and library ([#1278](https://github.com/nickderobertis/onepipeline/pull/1278))

## [0.97.0](https://github.com/nickderobertis/onepipeline/compare/v0.96.2...v0.97.0) - 2026-10-31

### Added

- operate durable human items across host sessions ([#1317](https://github.com/nickderobertis/onepipeline/pull/1317))

## [0.96.2](https://github.com/nickderobertis/onepipeline/compare/v0.96.1...v0.96.2) - 2026-10-30

### Fixed

- *(deps)* link the plan store that sends no write when an unchanged plan is copied again ([#1302](https://github.com/nickderobertis/onepipeline/pull/1302))

## [0.96.1](https://github.com/nickderobertis/onepipeline/compare/v0.96.0...v0.96.1) - 2026-10-30

### Fixed

- *(deps)* link the onejudge that keeps a stopped observer's turn from reading as lost ([#1300](https://github.com/nickderobertis/onepipeline/pull/1300))

## [0.96.0](https://github.com/nickderobertis/onepipeline/compare/v0.95.7...v0.96.0) - 2026-10-30

### Added

- declare additive human action item contracts ([#1297](https://github.com/nickderobertis/onepipeline/pull/1297))

### Fixed

- *(deps)* link the onevcs whose public boundary check never refuses a removal ([#1301](https://github.com/nickderobertis/onepipeline/pull/1301))
- prove the human items schema exporter without compiling inside a test ([#1304](https://github.com/nickderobertis/onepipeline/pull/1304))
- *(deps)* link the store that lets a private GitHub home hold public tasks ([#1299](https://github.com/nickderobertis/onepipeline/pull/1299))
- *(test)* keep the pooled-slot tier green on Windows, where its tests do not apply ([#1295](https://github.com/nickderobertis/onepipeline/pull/1295))
- *(npm)* keep the Windows node_modules/.bin launch's output the engine's own ([#1291](https://github.com/nickderobertis/onepipeline/pull/1291))

## [0.95.7](https://github.com/nickderobertis/onepipeline/compare/v0.95.6...v0.95.7) - 2026-10-29

### Fixed

- *(test)* make the post-adoption driver panic journey reliable on a loaded runner ([#1285](https://github.com/nickderobertis/onepipeline/pull/1285))

## [0.95.6](https://github.com/nickderobertis/onepipeline/compare/v0.95.5...v0.95.6) - 2026-10-29

### Fixed

- *(tests)* make the busy review-round journey wait for the write it judges ([#1274](https://github.com/nickderobertis/onepipeline/pull/1274))
- *(test)* make the restack-before-checks journey reliable on a loaded runner ([#1261](https://github.com/nickderobertis/onepipeline/pull/1261))
- *(dispatch)* end an unsignallable settled observer's judge deterministically ([#1283](https://github.com/nickderobertis/onepipeline/pull/1283))

## [0.95.5](https://github.com/nickderobertis/onepipeline/compare/v0.95.4...v0.95.5) - 2026-10-29

### Added

- *(deps)* link the plan store that routes by organization and classification together ([#1262](https://github.com/nickderobertis/onepipeline/pull/1262))

### Fixed

- *(test)* make the pooled-slot hand-back journey reliable on a loaded runner ([#1279](https://github.com/nickderobertis/onepipeline/pull/1279))
- *(tests)* make the activity-rule liveness test wait for the spawned tree to exit ([#1268](https://github.com/nickderobertis/onepipeline/pull/1268))
- *(tests)* make the live-judge note journey wait for the worker's presentation record ([#1273](https://github.com/nickderobertis/onepipeline/pull/1273))
- *(npm)* run the npm launcher journeys on Windows ([#1259](https://github.com/nickderobertis/onepipeline/pull/1259))
- *(deps)* link the plan store that keeps a private Linear home's public projections ([#1256](https://github.com/nickderobertis/onepipeline/pull/1256))

## [0.95.4](https://github.com/nickderobertis/onepipeline/compare/v0.95.3...v0.95.4) - 2026-10-28

### Fixed

- *(npm)* make the npm-installed onepipeline command become the engine process instead of running it as a child ([#1240](https://github.com/nickderobertis/onepipeline/pull/1240))

## [0.95.3](https://github.com/nickderobertis/onepipeline/compare/v0.95.2...v0.95.3) - 2026-10-27

### Fixed

- *(tests)* make the settled-from-evidence adoption journey deterministic on Windows ([#1234](https://github.com/nickderobertis/onepipeline/pull/1234))

### Performance

- *(deps)* link the store that batches private-source copies ([#1236](https://github.com/nickderobertis/onepipeline/pull/1236))
- *(driver)* hold the combined driver's cost flat across journal sizes ([#1230](https://github.com/nickderobertis/onepipeline/pull/1230))

## [0.95.2](https://github.com/nickderobertis/onepipeline/compare/v0.95.1...v0.95.2) - 2026-10-27

### Fixed

- *(budgets)* count one task update per settlement write-back on every run ([#1229](https://github.com/nickderobertis/onepipeline/pull/1229))

## [0.95.1](https://github.com/nickderobertis/onepipeline/compare/v0.95.0...v0.95.1) - 2026-10-27

### Fixed

- *(test)* stop two tests failing slow Windows runners on wall-clock bounds ([#1228](https://github.com/nickderobertis/onepipeline/pull/1228))

## [0.95.0](https://github.com/nickderobertis/onepipeline/compare/v0.94.0...v0.95.0) - 2026-10-26

### Added

- *(deps)* [**breaking**] link the plan store that records what Linear stores from each write ([#1212](https://github.com/nickderobertis/onepipeline/pull/1212))

### Performance

- *(driver)* keep a driver's cost flat however large its journal grows, with liveness out of it ([#1200](https://github.com/nickderobertis/onepipeline/pull/1200))

## [0.94.0](https://github.com/nickderobertis/onepipeline/compare/v0.93.1...v0.94.0) - 2026-10-26

### Added

- *(release)* [**breaking**] hold a fast local-direct node's landing until the release it adopted early ([#1214](https://github.com/nickderobertis/onepipeline/pull/1214))

## [0.93.1](https://github.com/nickderobertis/onepipeline/compare/v0.93.0...v0.93.1) - 2026-10-26

### Fixed

- *(deps)* link the plan store that carries an id-only anchor into a public projection ([#1213](https://github.com/nickderobertis/onepipeline/pull/1213))

## [0.93.0](https://github.com/nickderobertis/onepipeline/compare/v0.92.0...v0.93.0) - 2026-10-25

### Fixed

- *(deps)* [**breaking**] link the oneagentgraph and onejudge that keep a member's worker side on its own config ([#1207](https://github.com/nickderobertis/onepipeline/pull/1207))

### Performance

- *(deps)* link the protected fast-copy store ([#1209](https://github.com/nickderobertis/onepipeline/pull/1209))

## [0.92.0](https://github.com/nickderobertis/onepipeline/compare/v0.91.1...v0.92.0) - 2026-10-25

### Added

- *(deps)* [**breaking**] link the onevcs whose private-term check honours a host's public phrases ([#1205](https://github.com/nickderobertis/onepipeline/pull/1205))

### Fixed

- *(test)* hold the loop-cost journey to when the loop reads, not how many passes a slow runner completes ([#1206](https://github.com/nickderobertis/onepipeline/pull/1206))

## [0.91.1](https://github.com/nickderobertis/onepipeline/compare/v0.91.0...v0.91.1) - 2026-10-25

### Fixed

- *(observer)* end the monitor's judge command when its run ends ([#1186](https://github.com/nickderobertis/onepipeline/pull/1186))

## [0.91.0](https://github.com/nickderobertis/onepipeline/compare/v0.90.0...v0.91.0) - 2026-10-25

### Added

- [**breaking**] execute private coordination plans with task-owned visibility ([#1152](https://github.com/nickderobertis/onepipeline/pull/1152))

### Fixed

- free the run's event store before the Windows stop-guard journey replaces it ([#1160](https://github.com/nickderobertis/onepipeline/pull/1160))

## [0.90.0](https://github.com/nickderobertis/onepipeline/compare/v0.89.3...v0.90.0) - 2026-10-25

### Added

- [**breaking**] hold a node only on trackers its edges name, until the provider's reset ([#1153](https://github.com/nickderobertis/onepipeline/pull/1153))

### Fixed

- *(tests)* keep three of onepipeline's e2e journeys reliable on a loaded runner ([#1086](https://github.com/nickderobertis/onepipeline/pull/1086))

## [0.89.3](https://github.com/nickderobertis/onepipeline/compare/v0.89.2...v0.89.3) - 2026-10-24

### Fixed

- *(driver)* stop reading the project claim on a timer and never end work over a failed read ([#1116](https://github.com/nickderobertis/onepipeline/pull/1116))

## [0.89.2](https://github.com/nickderobertis/onepipeline/compare/v0.89.1...v0.89.2) - 2026-10-24

### Fixed

- *(retirement)* leave a branch a node comes to name during a retirement pass ([#1117](https://github.com/nickderobertis/onepipeline/pull/1117))
- *(stop)* end every process a node dispatch started, including turns started during the stop ([#1128](https://github.com/nickderobertis/onepipeline/pull/1128))

## [0.89.1](https://github.com/nickderobertis/onepipeline/compare/v0.89.0...v0.89.1) - 2026-10-24

### Performance

- *(review)* start far fewer git processes in a busy review round ([#1133](https://github.com/nickderobertis/onepipeline/pull/1133))

## [0.89.0](https://github.com/nickderobertis/onepipeline/compare/v0.88.1...v0.89.0) - 2026-10-24

### Added

- *(deps)* [**breaking**] link the agent graph whose turn records point at the transcript, and onevcs's check times ([#1120](https://github.com/nickderobertis/onepipeline/pull/1120))

### Fixed

- *(watch)* never return a cursor past a record the watch did not emit ([#1134](https://github.com/nickderobertis/onepipeline/pull/1134))
- *(tests)* keep the three-manager landing and public-id claim journeys reliable ([#1132](https://github.com/nickderobertis/onepipeline/pull/1132))

## [0.88.1](https://github.com/nickderobertis/onepipeline/compare/v0.88.0...v0.88.1) - 2026-10-24

### Fixed

- *(writeback)* never show a reader a torn shadow task document ([#1130](https://github.com/nickderobertis/onepipeline/pull/1130))
- *(journal)* let another process append to a run's journal on Windows while a driver holds it ([#1129](https://github.com/nickderobertis/onepipeline/pull/1129))

## [0.88.0](https://github.com/nickderobertis/onepipeline/compare/v0.87.1...v0.88.0) - 2026-10-23

### Added

- *(adopt)* let an adoption revise the run's per-item write-back budget ([#1122](https://github.com/nickderobertis/onepipeline/pull/1122))

### Fixed

- *(tests)* keep the observer-finished and refused-note tests reliable on Windows ([#1114](https://github.com/nickderobertis/onepipeline/pull/1114))
- *(deps)* move tokio past RUSTSEC-2026-0386 ([#1127](https://github.com/nickderobertis/onepipeline/pull/1127))

## [0.87.1](https://github.com/nickderobertis/onepipeline/compare/v0.87.0...v0.87.1) - 2026-10-23

### Fixed

- *(tests)* keep two of onepipeline's continuation tests reliable on Windows ([#1121](https://github.com/nickderobertis/onepipeline/pull/1121))

## [0.87.0](https://github.com/nickderobertis/onepipeline/compare/v0.86.0...v0.87.0) - 2026-10-23

### Performance

- *(writeback)* [**breaking**] add a node to an existing board project without reading or rewriting it ([#1111](https://github.com/nickderobertis/onepipeline/pull/1111))

## [0.86.0](https://github.com/nickderobertis/onepipeline/compare/v0.85.1...v0.86.0) - 2026-10-23

### Performance

- *(deps)* [**breaking**] link the plan store whose approval takes one request per call ([#1115](https://github.com/nickderobertis/onepipeline/pull/1115))

## [0.85.1](https://github.com/nickderobertis/onepipeline/compare/v0.85.0...v0.85.1) - 2026-10-23

### Fixed

- *(driver)* end a run's observers for good when it is stopped ([#1112](https://github.com/nickderobertis/onepipeline/pull/1112))

## [0.85.0](https://github.com/nickderobertis/onepipeline/compare/v0.84.1...v0.85.0) - 2026-10-22

### Added

- *(edits)* [**breaking**] carry a live-added task's image assets onto the board ([#1106](https://github.com/nickderobertis/onepipeline/pull/1106))
- *(views)* refresh a run view from only what its journal appended ([#1105](https://github.com/nickderobertis/onepipeline/pull/1105))

## [0.84.1](https://github.com/nickderobertis/onepipeline/compare/v0.84.0...v0.84.1) - 2026-10-22

### Fixed

- *(deps)* link the oneharness core that stops a pooled server after its last lease ([#1107](https://github.com/nickderobertis/onepipeline/pull/1107))
- *(launch)* leave a board plan's withdrawn tasks out of the executable graph ([#1101](https://github.com/nickderobertis/onepipeline/pull/1101))

## [0.84.0](https://github.com/nickderobertis/onepipeline/compare/v0.83.0...v0.84.0) - 2026-10-22

### Added

- [**breaking**] record run labels and the project each run belongs to, and let them be set later ([#1100](https://github.com/nickderobertis/onepipeline/pull/1100))

## [0.83.0](https://github.com/nickderobertis/onepipeline/compare/v0.82.1...v0.83.0) - 2026-10-22

### Fixed

- *(channel)* [**breaking**] answer an envelope as soon as its notes are queued for their receivers ([#1094](https://github.com/nickderobertis/onepipeline/pull/1094))

## [0.82.1](https://github.com/nickderobertis/onepipeline/compare/v0.82.0...v0.82.1) - 2026-10-21

### Fixed

- *(tests)* keep onepipeline's rework retitle journey reliable on a slower runner ([#1098](https://github.com/nickderobertis/onepipeline/pull/1098))

## [0.82.0](https://github.com/nickderobertis/onepipeline/compare/v0.81.0...v0.82.0) - 2026-10-21

### Added

- *(deps)* [**breaking**] link the store that verifies Linear copies, and give each run a public id ([#1080](https://github.com/nickderobertis/onepipeline/pull/1080))

## [0.81.0](https://github.com/nickderobertis/onepipeline/compare/v0.80.2...v0.81.0) - 2026-10-21

### Performance

- *(deps)* [**breaking**] link the plan store that copies without walking the board ([#1070](https://github.com/nickderobertis/onepipeline/pull/1070))

## [0.80.2](https://github.com/nickderobertis/onepipeline/compare/v0.80.1...v0.80.2) - 2026-10-20

### Added

- withdraw a live manager note while its delivery is awaited ([#1054](https://github.com/nickderobertis/onepipeline/pull/1054))

### Fixed

- *(tests)* steady the writeback-cost journey and ask a follow its session only when the answer can matter ([#1065](https://github.com/nickderobertis/onepipeline/pull/1065))
- *(release)* finish a re-run whose earlier attempt already published, and wait longer for npm ([#1067](https://github.com/nickderobertis/onepipeline/pull/1067))

## [0.80.1](https://github.com/nickderobertis/onepipeline/compare/v0.80.0...v0.80.1) - 2026-10-20

### Added

- *(writeback)* mark a plan's home done when its run settles ([#1051](https://github.com/nickderobertis/onepipeline/pull/1051))

## [0.80.0](https://github.com/nickderobertis/onepipeline/compare/v0.79.2...v0.80.0) - 2026-10-20

### Added

- *(release)* build, publish and verify linux-arm64 again as a sixth release job ([#1052](https://github.com/nickderobertis/onepipeline/pull/1052))
- [**breaking**] interrupt live turns with manager notes and bound or withdraw their delivery ([#1048](https://github.com/nickderobertis/onepipeline/pull/1048))

## [0.79.2](https://github.com/nickderobertis/onepipeline/compare/v0.79.1...v0.79.2) - 2026-10-20

### Fixed

- *(e2e)* keep the busy review round within its bound on Windows ([#1047](https://github.com/nickderobertis/onepipeline/pull/1047))

## [0.79.1](https://github.com/nickderobertis/onepipeline/compare/v0.79.0...v0.79.1) - 2026-10-20

### Fixed

- *(deps)* link the onevcs and onetaskgraph releases carrying this plan's fixes ([#1027](https://github.com/nickderobertis/onepipeline/pull/1027))

## [0.79.0](https://github.com/nickderobertis/onepipeline/compare/v0.78.0...v0.79.0) - 2026-10-19

### Added

- *(writeback)* [**breaking**] move the issues a landing closes to done ([#1036](https://github.com/nickderobertis/onepipeline/pull/1036))

### Fixed

- *(deps)* link the harness core that shares one Codex app-server across dispatches ([#1028](https://github.com/nickderobertis/onepipeline/pull/1028))
- *(review)* bring the review-round quota budget and its Windows reporter test back to green ([#1031](https://github.com/nickderobertis/onepipeline/pull/1031))

## [0.78.0](https://github.com/nickderobertis/onepipeline/compare/v0.77.0...v0.78.0) - 2026-10-19

### Fixed

- hold live notes per receiver and never hold findings behind them ([#1026](https://github.com/nickderobertis/onepipeline/pull/1026))
- *(deps)* adopt the plan store that tolerates a source no layer defines ([#1030](https://github.com/nickderobertis/onepipeline/pull/1030))

## [0.77.0](https://github.com/nickderobertis/onepipeline/compare/v0.76.0...v0.77.0) - 2026-10-19

### Added

- *(review)* reply on review comments and decline them by replying, from any host ([#935](https://github.com/nickderobertis/onepipeline/pull/935))

### Fixed

- *(deps)* link the harness core that launches Codex with plugins off ([#904](https://github.com/nickderobertis/onepipeline/pull/904))
- *(driver)* report a detached adoption's refusal on every platform ([#1001](https://github.com/nickderobertis/onepipeline/pull/1001))
- *(tests)* keep the debuginfo build check within its bound beside the rest of its tier ([#1021](https://github.com/nickderobertis/onepipeline/pull/1021))
- *(e2e)* publish the GitHub loopback endpoint's URL atomically ([#986](https://github.com/nickderobertis/onepipeline/pull/986))
- *(e2e)* settle a two-source run within its documented bound on every platform ([#1016](https://github.com/nickderobertis/onepipeline/pull/1016))
- *(continuation)* never dispatch a node the displaced driver settled ([#1014](https://github.com/nickderobertis/onepipeline/pull/1014))
- *(scratch)* record a retained dispatch's scratch path as the dispatch was given it on Windows ([#969](https://github.com/nickderobertis/onepipeline/pull/969))
- *(e2e)* accept a cut-short sweep's record in the maintenance journey and hold the cut with failpoints ([#999](https://github.com/nickderobertis/onepipeline/pull/999))
- *(readjust)* hold a deferred republication's outstanding check verdict until the views read it ([#1013](https://github.com/nickderobertis/onepipeline/pull/1013))

## [0.76.0](https://github.com/nickderobertis/onepipeline/compare/v0.75.0...v0.76.0) - 2026-10-18

### Fixed

- *(smoke)* start the node above a settled stack within the continuation journey's bound ([#1000](https://github.com/nickderobertis/onepipeline/pull/1000))
- *(e2e)* hold the observer-restart journey's node until its dispatch is past its script ([#994](https://github.com/nickderobertis/onepipeline/pull/994))
- *(ci)* make flaky e2e journeys deterministic and fit the Windows leg ([#982](https://github.com/nickderobertis/onepipeline/pull/982))
- *(driver)* stop a released driver rewriting the run's launch record ([#1003](https://github.com/nickderobertis/onepipeline/pull/1003))

## [0.75.0](https://github.com/nickderobertis/onepipeline/compare/v0.74.1...v0.75.0) - 2026-10-17

### Added

- *(deps)* [**breaking**] read YAML with serde-saphyr and link the onetaskgraph and sibling releases that do ([#923](https://github.com/nickderobertis/onepipeline/pull/923))

### Fixed

- *(scratch)* name an added node's scratch directory the same way on Windows ([#977](https://github.com/nickderobertis/onepipeline/pull/977))
- *(e2e)* close the multi-source stop race and the readjust placement flake ([#951](https://github.com/nickderobertis/onepipeline/pull/951))

### Performance

- *(driver)* read the driver claim on an interval and make an adopting driver wait for the one it displaces ([#965](https://github.com/nickderobertis/onepipeline/pull/965))

## [0.74.1](https://github.com/nickderobertis/onepipeline/compare/v0.74.0...v0.74.1) - 2026-10-16

### Added

- run each repository's declared pool maintenance and report what it freed ([#911](https://github.com/nickderobertis/onepipeline/pull/911))

### Fixed

- *(deps)* adopt the plan store that copies a private source's documents ([#943](https://github.com/nickderobertis/onepipeline/pull/943))

## [0.74.0](https://github.com/nickderobertis/onepipeline/compare/v0.73.1...v0.74.0) - 2026-10-16

### Added

- *(scratch)* [**breaking**] remove a successful run's dispatch scratch and report what other endings keep ([#910](https://github.com/nickderobertis/onepipeline/pull/910))

## [0.73.1](https://github.com/nickderobertis/onepipeline/compare/v0.73.0...v0.73.1) - 2026-10-15

### Fixed

- *(test)* end every process a test spawns before the test returns ([#922](https://github.com/nickderobertis/onepipeline/pull/922))

## [0.73.0](https://github.com/nickderobertis/onepipeline/compare/v0.72.0...v0.73.0) - 2026-10-15

### Added

- *(deps)* [**breaking**] link the versioned project and document cache ([#942](https://github.com/nickderobertis/onepipeline/pull/942))

## [0.72.0](https://github.com/nickderobertis/onepipeline/compare/v0.71.1...v0.72.0) - 2026-10-14

### Added

- [**breaking**] supervise manager-started landings through flows ([#914](https://github.com/nickderobertis/onepipeline/pull/914))

## [0.71.1](https://github.com/nickderobertis/onepipeline/compare/v0.71.0...v0.71.1) - 2026-10-13

### Fixed

- *(deps)* link the root-member boundary correction ([#909](https://github.com/nickderobertis/onepipeline/pull/909))

## [0.71.0](https://github.com/nickderobertis/onepipeline/compare/v0.70.1...v0.71.0) - 2026-10-13

### Added

- *(review)* bring review comments into a run with their state read from the host ([#891](https://github.com/nickderobertis/onepipeline/pull/891))

### Fixed

- *(e2e)* stop the Windows e2e journeys failing on timing alone ([#892](https://github.com/nickderobertis/onepipeline/pull/892))

## [0.70.1](https://github.com/nickderobertis/onepipeline/compare/v0.70.0...v0.70.1) - 2026-10-13

### Fixed

- *(deps)* link the onevcs that retires a branch only on its own repository's merged change request ([#886](https://github.com/nickderobertis/onepipeline/pull/886))

## [0.70.0](https://github.com/nickderobertis/onepipeline/compare/v0.69.0...v0.70.0) - 2026-10-13

### Added

- *(channel)* rework a settled review draft on its own branch and restack the drafts above it ([#865](https://github.com/nickderobertis/onepipeline/pull/865))
- *(deps)* [**breaking**] link the onetaskgraph release that carries comments on copy and caches remote sources ([#884](https://github.com/nickderobertis/onepipeline/pull/884))
- *(unpublished)* answer whether a session owes a preserved branch, natively in the stop guard ([#828](https://github.com/nickderobertis/onepipeline/pull/828))

### Fixed

- *(hooks)* remove CI-duplicated pre-push checks ([#887](https://github.com/nickderobertis/onepipeline/pull/887))
- *(deps)* link the onevcs release that keeps a draft while work on its head still runs ([#875](https://github.com/nickderobertis/onepipeline/pull/875))

## [0.69.0](https://github.com/nickderobertis/onepipeline/compare/v0.68.1...v0.69.0) - 2026-10-12

### Added

- *(start)* [**breaking**] continue a project from its store's settlements and claim it for one driver ([#862](https://github.com/nickderobertis/onepipeline/pull/862))
- *(host)* [**breaking**] answer from live runs alone, and print the reading as JSON ([#861](https://github.com/nickderobertis/onepipeline/pull/861))

### Performance

- *(build)* drop dev and test debuginfo; ignore RUSTSEC-2024-0449 until the YAML crate is replaced ([#878](https://github.com/nickderobertis/onepipeline/pull/878))

## [0.68.1](https://github.com/nickderobertis/onepipeline/compare/v0.68.0...v0.68.1) - 2026-10-12

### Fixed

- read private sandbox identities from configuration ([#868](https://github.com/nickderobertis/onepipeline/pull/868))

## [0.68.0](https://github.com/nickderobertis/onepipeline/compare/v0.67.0...v0.68.0) - 2026-10-12

### Added

- enforce clearances and export-only public dependencies ([#852](https://github.com/nickderobertis/onepipeline/pull/852))

## [0.67.0](https://github.com/nickderobertis/onepipeline/compare/v0.66.0...v0.67.0) - 2026-10-11

### Added

- *(stack)* [**breaking**] stack a landing node on its unlanded same-repository parents ([#853](https://github.com/nickderobertis/onepipeline/pull/853))

## [0.66.0](https://github.com/nickderobertis/onepipeline/compare/v0.65.0...v0.66.0) - 2026-10-11

### Added

- *(flow)* hold a session for a launch flow that starts runs over time ([#849](https://github.com/nickderobertis/onepipeline/pull/849))

## [0.65.0](https://github.com/nickderobertis/onepipeline/compare/v0.64.0...v0.65.0) - 2026-10-11

### Added

- *(deps)* [**breaking**] link the onetaskgraph release that projects metadata onto board fields ([#848](https://github.com/nickderobertis/onepipeline/pull/848))

## [0.64.0](https://github.com/nickderobertis/onepipeline/compare/v0.63.7...v0.64.0) - 2026-10-10

### Added

- *(deps)* [**breaking**] link the oneagentgraph and onejudge with judge settings ([#840](https://github.com/nickderobertis/onepipeline/pull/840))

## [0.63.7](https://github.com/nickderobertis/onepipeline/compare/v0.63.6...v0.63.7) - 2026-10-10

### Added

- *(deps)* link the onetaskgraph release that prints a project's dependency graph ([#833](https://github.com/nickderobertis/onepipeline/pull/833))

## [0.63.6](https://github.com/nickderobertis/onepipeline/compare/v0.63.5...v0.63.6) - 2026-10-09

### Added

- *(channel)* replay the commands a dead driver claimed, linking the fixed onevcs and onetaskgraph ([#827](https://github.com/nickderobertis/onepipeline/pull/827))

## [0.63.5](https://github.com/nickderobertis/onepipeline/compare/v0.63.4...v0.63.5) - 2026-10-09

### Fixed

- *(channel)* let a cancel preempt the live note its node has not answered ([#819](https://github.com/nickderobertis/onepipeline/pull/819))

## [0.63.4](https://github.com/nickderobertis/onepipeline/compare/v0.63.3...v0.63.4) - 2026-10-09

### Fixed

- *(deps)* link the onevcs release whose reclaim never removes a live run root ([#813](https://github.com/nickderobertis/onepipeline/pull/813))

## [0.63.3](https://github.com/nickderobertis/onepipeline/compare/v0.63.2...v0.63.3) - 2026-10-08

### Fixed

- *(tests)* make five intermittently failing tests deterministic ([#810](https://github.com/nickderobertis/onepipeline/pull/810))

## [0.63.2](https://github.com/nickderobertis/onepipeline/compare/v0.63.1...v0.63.2) - 2026-10-08

### Added

- *(deps)* link the onetaskgraph release that carries image assets ([#806](https://github.com/nickderobertis/onepipeline/pull/806))

## [0.63.1](https://github.com/nickderobertis/onepipeline/compare/v0.63.0...v0.63.1) - 2026-10-07

### Fixed

- *(deps)* link the plan store that carries a reference's fragment through a copy ([#793](https://github.com/nickderobertis/onepipeline/pull/793))

## [0.63.0](https://github.com/nickderobertis/onepipeline/compare/v0.62.0...v0.63.0) - 2026-10-07

### Added

- *(deps)* [**breaking**] link the onetaskgraph release that maps statuses per item kind ([#775](https://github.com/nickderobertis/onepipeline/pull/775))

## [0.62.0](https://github.com/nickderobertis/onepipeline/compare/v0.61.1...v0.62.0) - 2026-10-07

### Added

- *(lifecycle)* let a preserved node build on a preserved dependency ([#776](https://github.com/nickderobertis/onepipeline/pull/776))
- *(templates)* register project templates and check a stored project's rendering ([#778](https://github.com/nickderobertis/onepipeline/pull/778))

## [0.61.1](https://github.com/nickderobertis/onepipeline/compare/v0.61.0...v0.61.1) - 2026-10-06

### Fixed

- *(edits)* let a waiting, unattested human approval be reparented ([#777](https://github.com/nickderobertis/onepipeline/pull/777))

## [0.61.0](https://github.com/nickderobertis/onepipeline/compare/v0.60.5...v0.61.0) - 2026-10-05

### Added

- *(telemetry)* aggregate each change's cycle time from its dispatches, gate runs and landing ([#757](https://github.com/nickderobertis/onepipeline/pull/757))
- *(lifecycle)* keep a node's branch on its origin instead of landing it with publish: preserve ([#755](https://github.com/nickderobertis/onepipeline/pull/755))

## [0.60.5](https://github.com/nickderobertis/onepipeline/compare/v0.60.4...v0.60.5) - 2026-10-04

### Fixed

- *(test)* keep the pacing and wake-budget journeys deterministic on a slow runner ([#738](https://github.com/nickderobertis/onepipeline/pull/738))

## [0.60.4](https://github.com/nickderobertis/onepipeline/compare/v0.60.3...v0.60.4) - 2026-10-04

### Fixed

- *(views)* name a died dispatch's landing, not its retired branch ([#726](https://github.com/nickderobertis/onepipeline/pull/726))
- *(deps)* link the onevcs and harness core that hold, resume and release publications ([#731](https://github.com/nickderobertis/onepipeline/pull/731))

## [0.60.3](https://github.com/nickderobertis/onepipeline/compare/v0.60.2...v0.60.3) - 2026-10-03

### Fixed

- *(deps)* link the onevcs and onetaskgraph releases with these fixes ([#724](https://github.com/nickderobertis/onepipeline/pull/724))

## [0.60.2](https://github.com/nickderobertis/onepipeline/compare/v0.60.1...v0.60.2) - 2026-10-03

### Fixed

- *(channel)* hold behind a live note only the commands that name its node ([#725](https://github.com/nickderobertis/onepipeline/pull/725))
- *(land)* publish an out-of-band landing under its owning node's title ([#723](https://github.com/nickderobertis/onepipeline/pull/723))
- *(lifecycle)* let a cancel or retry interrupt a publication watch ([#717](https://github.com/nickderobertis/onepipeline/pull/717))

## [0.60.1](https://github.com/nickderobertis/onepipeline/compare/v0.60.0...v0.60.1) - 2026-10-03

### Added

- *(payload)* publish every pipeline payload schema and its registry ([#709](https://github.com/nickderobertis/onepipeline/pull/709))

### Fixed

- *(lifecycle)* queue an unchanged workspace wait again only once its predecessor is read ([#711](https://github.com/nickderobertis/onepipeline/pull/711))
- *(views)* read a live, quiet driver as parked and driven, never as nothing driving ([#701](https://github.com/nickderobertis/onepipeline/pull/701))

## [0.60.0](https://github.com/nickderobertis/onepipeline/compare/v0.59.0...v0.60.0) - 2026-10-02

### Added

- *(store)* run one plan across its home and member projects ([#703](https://github.com/nickderobertis/onepipeline/pull/703))

## [0.59.0](https://github.com/nickderobertis/onepipeline/compare/v0.58.0...v0.59.0) - 2026-10-02

### Added

- *(views)* read a run's ending from its hook verdict and print it as JSON ([#694](https://github.com/nickderobertis/onepipeline/pull/694))
- *(journal)* record every driver's ending with its settlement and last answered command ([#691](https://github.com/nickderobertis/onepipeline/pull/691))

### Fixed

- *(unwatched)* keep a detached driver's run document current with its journal at handback ([#702](https://github.com/nickderobertis/onepipeline/pull/702))
- *(hooks)* start a new hook epoch when an adoption finds the graph live ([#699](https://github.com/nickderobertis/onepipeline/pull/699))
- *(tests)* remove the races behind the write-back and summary flakes ([#683](https://github.com/nickderobertis/onepipeline/pull/683))
- *(ci)* name why a test leg stopped and whether a failed test reproduces ([#670](https://github.com/nickderobertis/onepipeline/pull/670))

## [0.58.0](https://github.com/nickderobertis/onepipeline/compare/v0.57.4...v0.58.0) - 2026-10-02

### Fixed

- *(channel)* refuse an envelope that does not decode instead of discarding it ([#685](https://github.com/nickderobertis/onepipeline/pull/685))

## [0.57.4](https://github.com/nickderobertis/onepipeline/compare/v0.57.3...v0.57.4) - 2026-10-02

### Fixed

- *(tests)* remove the races behind the driver, session and pool flakes ([#673](https://github.com/nickderobertis/onepipeline/pull/673))

## [0.57.3](https://github.com/nickderobertis/onepipeline/compare/v0.57.2...v0.57.3) - 2026-10-02

### Added

- *(lifecycle)* dispatch the worker into a session that opened with a merge conflict ([#653](https://github.com/nickderobertis/onepipeline/pull/653))

### Fixed

- *(reply)* give a correlated ruling to its question, settled or live ([#667](https://github.com/nickderobertis/onepipeline/pull/667))

## [0.57.2](https://github.com/nickderobertis/onepipeline/compare/v0.57.1...v0.57.2) - 2026-10-01

### Fixed

- *(deps)* link the onetaskgraph release whose board searches fetch only the pages they need ([#651](https://github.com/nickderobertis/onepipeline/pull/651))

## [0.57.1](https://github.com/nickderobertis/onepipeline/compare/v0.57.0...v0.57.1) - 2026-10-01

### Fixed

- *(tests)* keep wall-clock tests from failing the Windows leg on scheduler latency ([#634](https://github.com/nickderobertis/onepipeline/pull/634))

## [0.57.0](https://github.com/nickderobertis/onepipeline/compare/v0.56.0...v0.57.0) - 2026-10-01

### Added

- *(lifecycle)* [**breaking**] settle a green change request kept as a draft for its user's review as done ([#612](https://github.com/nickderobertis/onepipeline/pull/612))

## [0.56.0](https://github.com/nickderobertis/onepipeline/compare/v0.55.0...v0.56.0) - 2026-10-01

### Added

- *(templates)* let a template layer extend the same name in a lower layer ([#614](https://github.com/nickderobertis/onepipeline/pull/614))

### Fixed

- *(deps)* link the harness stack whose history never scans ([#613](https://github.com/nickderobertis/onepipeline/pull/613))

## [0.55.0](https://github.com/nickderobertis/onepipeline/compare/v0.54.0...v0.55.0) - 2026-09-30

### Added

- *(concurrency)* let a cross-DAG dependency acknowledge the holder it waits on ([#604](https://github.com/nickderobertis/onepipeline/pull/604))
- *(deps)* adopt oneagentgraph, onejudge and oneharness-core with layered config and readable streams ([#605](https://github.com/nickderobertis/onepipeline/pull/605))
- *(watch)* wake on every planner surface, wait on an undriven run, and summarise a deadline ([#599](https://github.com/nickderobertis/onepipeline/pull/599))

### Fixed

- *(test)* remove the orderings behind three intermittent watch and driver e2e failures ([#611](https://github.com/nickderobertis/onepipeline/pull/611))
- *(deps)* move off the yanked yoke-derive release ([#608](https://github.com/nickderobertis/onepipeline/pull/608))

## [0.54.0](https://github.com/nickderobertis/onepipeline/compare/v0.53.3...v0.54.0) - 2026-09-30

### Added

- *(stop-guard)* hold a session's owed runs to a wake budget until each is closed ([#592](https://github.com/nickderobertis/onepipeline/pull/592))

### Fixed

- *(deps)* link the onevcs release whose retirement reuses verdicts ([#600](https://github.com/nickderobertis/onepipeline/pull/600))

## [0.53.3](https://github.com/nickderobertis/onepipeline/compare/v0.53.2...v0.53.3) - 2026-09-30

### Fixed

- *(deps)* link the onetaskgraph release that searches boards natively and follows copy links ([#598](https://github.com/nickderobertis/onepipeline/pull/598))

## [0.53.2](https://github.com/nickderobertis/onepipeline/compare/v0.53.1...v0.53.2) - 2026-09-30

### Fixed

- *(maintenance)* stop a closing driver's sweep at the next identity ([#595](https://github.com/nickderobertis/onepipeline/pull/595))
- *(channel)* answer a decision surface when an edit removes its node ([#591](https://github.com/nickderobertis/onepipeline/pull/591))

## [0.53.1](https://github.com/nickderobertis/onepipeline/compare/v0.53.0...v0.53.1) - 2026-09-29

### Fixed

- *(deps)* link the onetaskgraph release that gives copied tasks destination-scoped ids ([#580](https://github.com/nickderobertis/onepipeline/pull/580))

## [0.53.0](https://github.com/nickderobertis/onepipeline/compare/v0.52.1...v0.53.0) - 2026-09-29

### Added

- *(views)* add `status --no-providers` and `watch --log PATH` ([#574](https://github.com/nickderobertis/onepipeline/pull/574))

### Fixed

- *(engine)* deliver live manager notes off the run's single writer ([#573](https://github.com/nickderobertis/onepipeline/pull/573))
- *(deps)* link the onetaskgraph release that filters tasks by comment activity ([#575](https://github.com/nickderobertis/onepipeline/pull/575))
- *(lifecycle)* name the published tip in a re-dispatch and require commits on top of it ([#569](https://github.com/nickderobertis/onepipeline/pull/569))

## [0.52.1](https://github.com/nickderobertis/onepipeline/compare/v0.52.0...v0.52.1) - 2026-09-28

### Performance

- *(writeback)* write changes to existing items through targeted updates ([#559](https://github.com/nickderobertis/onepipeline/pull/559))

## [0.52.0](https://github.com/nickderobertis/onepipeline/compare/v0.51.0...v0.52.0) - 2026-09-28

### Added

- register, layer, validate and require rendered task templates ([#554](https://github.com/nickderobertis/onepipeline/pull/554))
- *(writeback)* wait out a rate limit for as long as the store asked ([#556](https://github.com/nickderobertis/onepipeline/pull/556))

## [0.51.0](https://github.com/nickderobertis/onepipeline/compare/v0.50.1...v0.51.0) - 2026-09-27

### Added

- *(lifecycle)* record the branches a landed retry superseded and retire finished branches when idle ([#543](https://github.com/nickderobertis/onepipeline/pull/543))

### Fixed

- *(retirement)* keep branches a node names mid-sweep, and lock and validate supersession recording ([#553](https://github.com/nickderobertis/onepipeline/pull/553))
- *(release)* build the Linux wheels now that the linked store brings vendored OpenSSL ([#550](https://github.com/nickderobertis/onepipeline/pull/550))

## [0.50.1](https://github.com/nickderobertis/onepipeline/compare/v0.50.0...v0.50.1) - 2026-09-27

### Added

- *(writeback)* read a delivered ticket's failure class through onetaskgraph's typed accessor ([#546](https://github.com/nickderobertis/onepipeline/pull/546))

## [0.50.0](https://github.com/nickderobertis/onepipeline/compare/v0.49.0...v0.50.0) - 2026-09-27

### Added

- *(taskgraph)* read and project plans through the linked onetaskgraph crates ([#542](https://github.com/nickderobertis/onepipeline/pull/542))

## [0.49.0](https://github.com/nickderobertis/onepipeline/compare/v0.48.1...v0.49.0) - 2026-09-27

### Added

- [**breaking**] refuse any dispatched task without acceptance criteria ([#541](https://github.com/nickderobertis/onepipeline/pull/541))

## [0.48.0](https://github.com/nickderobertis/onepipeline/compare/v0.47.0...v0.48.0) - 2026-09-26

### Added

- *(session)* name a node's branch from a template over its task and plan ([#532](https://github.com/nickderobertis/onepipeline/pull/532))

## [0.47.0](https://github.com/nickderobertis/onepipeline/compare/v0.46.0...v0.47.0) - 2026-09-26

### Added

- *(config)* per-node and live node-scope graph overrides ([#495](https://github.com/nickderobertis/onepipeline/pull/495))

## [0.46.0](https://github.com/nickderobertis/onepipeline/compare/v0.45.0...v0.46.0) - 2026-09-26

### Added

- *(stop-guard)* let a host declare further verdict sources with --source ([#519](https://github.com/nickderobertis/onepipeline/pull/519))
- *(shots)* capture the CLI's real views and rebuild the README around them ([#486](https://github.com/nickderobertis/onepipeline/pull/486))

### Fixed

- *(release)* ask a stated squash commit's release again at the change request the run knows ([#517](https://github.com/nickderobertis/onepipeline/pull/517))
- *(tests)* make the Windows cross leg deterministic ([#511](https://github.com/nickderobertis/onepipeline/pull/511))
- *(deps)* relink onevcs, phrase an unavailable slot, and list identities through the library ([#497](https://github.com/nickderobertis/onepipeline/pull/497))
- *(writeback)* publish projected task files atomically, and give the loopcost runs their own stores ([#492](https://github.com/nickderobertis/onepipeline/pull/492))

## [0.45.0](https://github.com/nickderobertis/onepipeline/compare/v0.44.4...v0.45.0) - 2026-09-24

### Added

- *(event)* [**breaking**] own the agent stack's event vocabulary and publish its schemas ([#490](https://github.com/nickderobertis/onepipeline/pull/490))

### Fixed

- *(deps)* link the oneagentgraph that sees a long-lived tree on macOS ([#494](https://github.com/nickderobertis/onepipeline/pull/494))
- *(channel)* let the retry a reconciler finding requests answer that finding ([#472](https://github.com/nickderobertis/onepipeline/pull/472))

## [0.44.4](https://github.com/nickderobertis/onepipeline/compare/v0.44.3...v0.44.4) - 2026-09-23

### Added

- *(lifecycle)* label every session a node opens with its run, node and launching session; relink onevcs ([#482](https://github.com/nickderobertis/onepipeline/pull/482))

## [0.44.3](https://github.com/nickderobertis/onepipeline/compare/v0.44.2...v0.44.3) - 2026-09-23

### Fixed

- *(deps)* close the engine-currency check on the patches this workspace already permits ([#477](https://github.com/nickderobertis/onepipeline/pull/477))

## [0.44.2](https://github.com/nickderobertis/onepipeline/compare/v0.44.1...v0.44.2) - 2026-09-22

### Added

- *(dispatch)* resolve an extends chain when reading a member's harness config ([#469](https://github.com/nickderobertis/onepipeline/pull/469))

## [0.44.1](https://github.com/nickderobertis/onepipeline/compare/v0.44.0...v0.44.1) - 2026-09-22

### Fixed

- *(deps)* relink the onevcs and oneagentgraph releases carrying the JSON sweep reports ([#452](https://github.com/nickderobertis/onepipeline/pull/452))

## [0.44.0](https://github.com/nickderobertis/onepipeline/compare/v0.43.1...v0.44.0) - 2026-09-22

### Added

- *(lifecycle)* publish-branch and repo-recover verbs that draft the body the run path drafts ([#448](https://github.com/nickderobertis/onepipeline/pull/448))

## [0.43.1](https://github.com/nickderobertis/onepipeline/compare/v0.43.0...v0.43.1) - 2026-09-21

### Fixed

- *(deps)* relink onevcs, oneagentgraph, onejudge and the bus onto the bus 0.8.0 ([#445](https://github.com/nickderobertis/onepipeline/pull/445))

## [0.43.0](https://github.com/nickderobertis/onepipeline/compare/v0.42.1...v0.43.0) - 2026-09-21

### Added

- *(views)* a harness-neutral stop guard, free space on host and status, and an ask verb ([#437](https://github.com/nickderobertis/onepipeline/pull/437))

### Fixed

- *(package)* ship the planner-channel envelope schemas in the published crate ([#443](https://github.com/nickderobertis/onepipeline/pull/443))

## [0.42.1](https://github.com/nickderobertis/onepipeline/compare/v0.42.0...v0.42.1) - 2026-09-21

### Fixed

- *(channel)* own the planner-channel layout and its journeys, and read an older record's bus config ([#439](https://github.com/nickderobertis/onepipeline/pull/439))

## [0.42.0](https://github.com/nickderobertis/onepipeline/compare/v0.41.2...v0.42.0) - 2026-09-21

### Added

- *(shutdown)* stop running work gracefully and preserve every branch it leaves ([#435](https://github.com/nickderobertis/onepipeline/pull/435))

## [0.41.2](https://github.com/nickderobertis/onepipeline/compare/v0.41.1...v0.41.2) - 2026-09-21

### Fixed

- *(node)* discard a release-wait surface its hold has outlived, and render an amendment as the criteria it replaces ([#434](https://github.com/nickderobertis/onepipeline/pull/434))

## [0.41.1](https://github.com/nickderobertis/onepipeline/compare/v0.41.0...v0.41.1) - 2026-09-21

### Fixed

- *(run)* fire the success hook after a settle completes an ended run, and count a reused board item once ([#433](https://github.com/nickderobertis/onepipeline/pull/433))

## [0.41.0](https://github.com/nickderobertis/onepipeline/compare/v0.40.0...v0.41.0) - 2026-09-20

### Added

- *(dispatch)* stamp every dispatch with history labels and a per-run pointer file, and read the agents it launched ([#414](https://github.com/nickderobertis/onepipeline/pull/414))

## [0.40.0](https://github.com/nickderobertis/onepipeline/compare/v0.39.0...v0.40.0) - 2026-09-20

### Added

- *(driver)* maintain idle pool slots from the idle branch on a persistent every-duration schedule ([#405](https://github.com/nickderobertis/onepipeline/pull/405))
- *(scheduler)* hold a node for workspace capacity per identity, and requeue on a pool refusal ([#401](https://github.com/nickderobertis/onepipeline/pull/401))

## [0.39.0](https://github.com/nickderobertis/onepipeline/compare/v0.38.2...v0.39.0) - 2026-09-20

### Added

- *(sdk)* give every post-launch verb a typed library call and group runs by project ([#402](https://github.com/nickderobertis/onepipeline/pull/402))

## [0.38.2](https://github.com/nickderobertis/onepipeline/compare/v0.38.1...v0.38.2) - 2026-09-20

### Fixed

- *(deps)* relink the fixed onevcs and oneharness-core, settle a host-prerequisite refusal without redispatch ([#394](https://github.com/nickderobertis/onepipeline/pull/394))
- *(tests)* provision strace, bound hook journeys, snapshot the unwatched fixture, close the validator race ([#389](https://github.com/nickderobertis/onepipeline/pull/389))

## [0.38.1](https://github.com/nickderobertis/onepipeline/compare/v0.38.0...v0.38.1) - 2026-09-19

### Fixed

- *(views)* read an adopted run as live, label superseded hooks, and report release holds ([#390](https://github.com/nickderobertis/onepipeline/pull/390))

## [0.38.0](https://github.com/nickderobertis/onepipeline/compare/v0.37.0...v0.38.0) - 2026-09-19

### Fixed

- *(release)* hold a published node whose dependency could not be resolved this pass ([#386](https://github.com/nickderobertis/onepipeline/pull/386))
- *(writeback)* reuse one board item for the life of a node's lineage ([#385](https://github.com/nickderobertis/onepipeline/pull/385))

## [0.37.0](https://github.com/nickderobertis/onepipeline/compare/v0.36.0...v0.37.0) - 2026-09-18

### Added

- *(channel)* [**breaking**] name no observer member in the engine: edit-applied, resettable check-in, the detailed profile ([#350](https://github.com/nickderobertis/onepipeline/pull/350))

## [0.36.0](https://github.com/nickderobertis/onepipeline/compare/v0.35.0...v0.36.0) - 2026-09-18

### Added

- *(dispatch)* refresh a node's environment from a hook before launch ([#358](https://github.com/nickderobertis/onepipeline/pull/358))

### Fixed

- *(tests)* stop e2e store commands inheriting ONETASKGRAPH_BIN ([#336](https://github.com/nickderobertis/onepipeline/pull/336))
- *(deps)* relink the harness core, onejudge, oneagentgraph and onevcs ([#353](https://github.com/nickderobertis/onepipeline/pull/353))

## [0.35.0](https://github.com/nickderobertis/onepipeline/compare/v0.34.0...v0.35.0) - 2026-09-17

### Added

- *(channel)* [**breaking**] open the surface kind vocabulary and retire channel serve ([#346](https://github.com/nickderobertis/onepipeline/pull/346))

### Fixed

- *(tests)* give each writeback test its own scratch directory ([#340](https://github.com/nickderobertis/onepipeline/pull/340))

## [0.34.0](https://github.com/nickderobertis/onepipeline/compare/v0.33.2...v0.34.0) - 2026-09-16

### Fixed

- *(settle)* give a stated landing one authoritative reading and release evidence ([#318](https://github.com/nickderobertis/onepipeline/pull/318))

## [0.33.2](https://github.com/nickderobertis/onepipeline/compare/v0.33.1...v0.33.2) - 2026-09-16

### Fixed

- *(deps)* relink oneharness-core for the Claude login-refusal classifier ([#314](https://github.com/nickderobertis/onepipeline/pull/314))
- *(hooks)* give run-end hook idempotency a retry epoch ([#311](https://github.com/nickderobertis/onepipeline/pull/311))

## [0.33.1](https://github.com/nickderobertis/onepipeline/compare/v0.33.0...v0.33.1) - 2026-09-16

### Fixed

- *(tests)* declare the scripts the crate's tests drive and serve local-md in process ([#310](https://github.com/nickderobertis/onepipeline/pull/310))

## [0.33.0](https://github.com/nickderobertis/onepipeline/compare/v0.32.0...v0.33.0) - 2026-09-16

### Added

- *(writeback)* write a launched run's work queued before dispatch, and carry delivers ([#301](https://github.com/nickderobertis/onepipeline/pull/301))

## [0.32.0](https://github.com/nickderobertis/onepipeline/compare/v0.31.0...v0.32.0) - 2026-09-15

### Added

- *(channel)* run the planner channel on onemessagebus queues, asks and validators, and take a bus config at launch ([#293](https://github.com/nickderobertis/onepipeline/pull/293))

## [0.31.0](https://github.com/nickderobertis/onepipeline/compare/v0.30.0...v0.31.0) - 2026-09-14

### Changed

- *(event)* take the envelope, filter, registry and merge from onemessagebus, and link the adopted siblings ([#288](https://github.com/nickderobertis/onepipeline/pull/288))

## [0.30.0](https://github.com/nickderobertis/onepipeline/compare/v0.29.4...v0.30.0) - 2026-09-14

### Added

- *(driver)* run a success hook or a failure hook once when a run ends ([#290](https://github.com/nickderobertis/onepipeline/pull/290))

## [0.29.4](https://github.com/nickderobertis/onepipeline/compare/v0.29.3...v0.29.4) - 2026-09-14

### Added

- *(writeback)* project only changed nodes, and record each projection ([#287](https://github.com/nickderobertis/onepipeline/pull/287))

### Fixed

- *(writeback)* stop retrying on a timer a projection the store refused ([#285](https://github.com/nickderobertis/onepipeline/pull/285))

## [0.29.3](https://github.com/nickderobertis/onepipeline/compare/v0.29.2...v0.29.3) - 2026-09-14

### Added

- *(deps)* link the onevcs, onejudge and oneagentgraph fixes ([#283](https://github.com/nickderobertis/onepipeline/pull/283))

## [0.29.2](https://github.com/nickderobertis/onepipeline/compare/v0.29.1...v0.29.2) - 2026-09-14

### Added

- *(monitor)* resume from a cursor and print one to resume from ([#274](https://github.com/nickderobertis/onepipeline/pull/274))

### Fixed

- *(taskgraph)* retire the revision pin for a released onetaskgraph floor ([#276](https://github.com/nickderobertis/onepipeline/pull/276))

## [0.29.1](https://github.com/nickderobertis/onepipeline/compare/v0.29.0...v0.29.1) - 2026-09-13

### Fixed

- *(writeback)* report a store that is gone at once instead of waiting out its floor ([#262](https://github.com/nickderobertis/onepipeline/pull/262))

## [0.29.0](https://github.com/nickderobertis/onepipeline/compare/v0.28.3...v0.29.0) - 2026-09-13

### Added

- *(writeback)* bound the settlement copy per item, and let a launch set the per-item budget ([#248](https://github.com/nickderobertis/onepipeline/pull/248))

### Fixed

- *(ledger)* make a lock's record complete before its name can be seen ([#259](https://github.com/nickderobertis/onepipeline/pull/259))
- *(ledger)* let exactly one reclaimer take a dead holder's lock ([#255](https://github.com/nickderobertis/onepipeline/pull/255))
- *(deps)* link the oneagentgraph and onejudge releases that stack judges, and relay which judge decided what ([#252](https://github.com/nickderobertis/onepipeline/pull/252))

## [0.28.2](https://github.com/nickderobertis/onepipeline/compare/v0.28.1...v0.28.2) - 2026-09-12

### Fixed

- *(deps)* link the oneagentgraph release that paces a two-party member ([#240](https://github.com/nickderobertis/onepipeline/pull/240))

## [0.28.1](https://github.com/nickderobertis/onepipeline/compare/v0.28.0...v0.28.1) - 2026-09-12

### Added

- *(dispatch)* tell a manager note from a supervisor turn, and carry one across a re-dispatch ([#231](https://github.com/nickderobertis/onepipeline/pull/231))

### Fixed

- *(unwatched)* prove a driven run settled from its own record, and name a document behind its journal as undecided ([#232](https://github.com/nickderobertis/onepipeline/pull/232))

## [0.28.0](https://github.com/nickderobertis/onepipeline/compare/v0.27.2...v0.28.0) - 2026-09-12

### Added

- *(lifecycle)* finish a change request the worker opened as a draft at closeout ([#235](https://github.com/nickderobertis/onepipeline/pull/235))

### Fixed

- *(channel)* make the surface log the record and the queue a projection of it ([#227](https://github.com/nickderobertis/onepipeline/pull/227))

## [0.27.2](https://github.com/nickderobertis/onepipeline/compare/v0.27.1...v0.27.2) - 2026-09-12

### Fixed

- *(deps)* link the newest permitted oneagentgraph and oneharness-core, and say when a sibling holds a release back ([#236](https://github.com/nickderobertis/onepipeline/pull/236))
- *(engine)* clear a park wherever a node settles, and report an empty branch and an unnamed failure ([#229](https://github.com/nickderobertis/onepipeline/pull/229))

## [0.27.1](https://github.com/nickderobertis/onepipeline/compare/v0.27.0...v0.27.1) - 2026-09-11

### Fixed

- *(e2e)* have a spawned child announce itself instead of waiting on a fixed deadline ([#228](https://github.com/nickderobertis/onepipeline/pull/228))

## [0.27.0](https://github.com/nickderobertis/onepipeline/compare/v0.26.1...v0.27.0) - 2026-09-10

### Added

- serve run listings from the summary document and report which owned runs nothing watches ([#225](https://github.com/nickderobertis/onepipeline/pull/225))

## [0.26.1](https://github.com/nickderobertis/onepipeline/compare/v0.26.0...v0.26.1) - 2026-09-10

### Fixed

- *(driver)* guarantee a handed-off edit is applied, and date the surface it hands out ([#223](https://github.com/nickderobertis/onepipeline/pull/223))

## [0.26.0](https://github.com/nickderobertis/onepipeline/compare/v0.25.0...v0.26.0) - 2026-09-09

### Fixed

- *(engine)* apply a command envelope whole, and make the records it writes say what they mean ([#221](https://github.com/nickderobertis/onepipeline/pull/221))

## [0.25.0](https://github.com/nickderobertis/onepipeline/compare/v0.24.1...v0.25.0) - 2026-09-09

### Added

- *(watch)* return on a validated event selector instead of on a clock ([#219](https://github.com/nickderobertis/onepipeline/pull/219))

### Fixed

- *(release)* resolve every platform package before verifying the launcher, and isolate two racing tests ([#220](https://github.com/nickderobertis/onepipeline/pull/220))

### Performance

- *(engine)* fold a run's state from a checkpoint instead of replaying its whole journal ([#217](https://github.com/nickderobertis/onepipeline/pull/217))

## [0.24.1](https://github.com/nickderobertis/onepipeline/compare/v0.24.0...v0.24.1) - 2026-09-09

### Fixed

- *(scheduler)* decide a node's dependents from its outcome, not from its status alone ([#213](https://github.com/nickderobertis/onepipeline/pull/213))

## [0.24.0](https://github.com/nickderobertis/onepipeline/compare/v0.23.0...v0.24.0) - 2026-09-08

### Fixed

- *(release)* record the landing a manager settles from, and latch a hold once it is satisfied ([#214](https://github.com/nickderobertis/onepipeline/pull/214))
- *(plan)* refuse at load what a node's publication policy would refuse after the dispatch ([#211](https://github.com/nickderobertis/onepipeline/pull/211))

## [0.23.0](https://github.com/nickderobertis/onepipeline/compare/v0.22.3...v0.23.0) - 2026-09-07

### Fixed

- *(observer)* stop reading a graph's ending from a record written after it settles ([#209](https://github.com/nickderobertis/onepipeline/pull/209))

## [0.22.3](https://github.com/nickderobertis/onepipeline/compare/v0.22.2...v0.22.3) - 2026-09-07

### Fixed

- *(deps)* resolve the newest sibling engines this build's requirements already permit ([#208](https://github.com/nickderobertis/onepipeline/pull/208))
- *(channel)* hold a verdict carried beside commands to the allowlist, journal it, and report both halves ([#206](https://github.com/nickderobertis/onepipeline/pull/206))

## [0.22.2](https://github.com/nickderobertis/onepipeline/compare/v0.22.1...v0.22.2) - 2026-09-06

### Fixed

- *(channel)* keep a blocking question answerable while its asker re-arms ([#204](https://github.com/nickderobertis/onepipeline/pull/204))

## [0.22.1](https://github.com/nickderobertis/onepipeline/compare/v0.22.0...v0.22.1) - 2026-09-05

### Added

- *(views)* report a node's landing from a read taken when the view renders ([#201](https://github.com/nickderobertis/onepipeline/pull/201))

### Fixed

- *(channel)* stop counting a surface whose reader has gone as one waiting for the planner ([#199](https://github.com/nickderobertis/onepipeline/pull/199))

## [0.22.0](https://github.com/nickderobertis/onepipeline/compare/v0.21.1...v0.22.0) - 2026-09-05

### Added

- [**breaking**] collapse the two manager-note ops into one and remove `context` ([#200](https://github.com/nickderobertis/onepipeline/pull/200))

## [0.21.1](https://github.com/nickderobertis/onepipeline/compare/v0.21.0...v0.21.1) - 2026-09-05

### Fixed

- *(driver)* keep an observer watching a live run and record why one ended ([#197](https://github.com/nickderobertis/onepipeline/pull/197))

## [0.21.0](https://github.com/nickderobertis/onepipeline/compare/v0.20.0...v0.21.0) - 2026-09-03

### Added

- *(watch)* give a supervisor one bounded, resumable wait with a status to branch on ([#194](https://github.com/nickderobertis/onepipeline/pull/194))

## [0.20.0](https://github.com/nickderobertis/onepipeline/compare/v0.19.0...v0.20.0) - 2026-09-03

### Added

- *(edits)* say who parked a node and why, and settle one from evidence ([#193](https://github.com/nickderobertis/onepipeline/pull/193))

### Fixed

- keep the write-back off a plan's own records, and hand back a launch whose observer died ([#191](https://github.com/nickderobertis/onepipeline/pull/191))

## [0.19.0](https://github.com/nickderobertis/onepipeline/compare/v0.18.5...v0.19.0) - 2026-09-02

### Added

- say why a ready node is not running, and stop the loop spending a core on a converged run ([#185](https://github.com/nickderobertis/onepipeline/pull/185))
- *(views)* serve a run's row from a summary document instead of folding its journal ([#184](https://github.com/nickderobertis/onepipeline/pull/184))

### Fixed

- *(writeback)* read the plan store's answer without refusing fields this engine does not know ([#181](https://github.com/nickderobertis/onepipeline/pull/181))

## [0.18.5](https://github.com/nickderobertis/onepipeline/compare/v0.18.4...v0.18.5) - 2026-09-01

### Fixed

- *(edits)* carry a node's release targets across every live edit that moves its deps ([#182](https://github.com/nickderobertis/onepipeline/pull/182))

## [0.18.4](https://github.com/nickderobertis/onepipeline/compare/v0.18.3...v0.18.4) - 2026-09-01

### Fixed

- *(writeback)* back off a failing plan-store projection instead of retrying it four times a second ([#176](https://github.com/nickderobertis/onepipeline/pull/176))

## [0.18.3](https://github.com/nickderobertis/onepipeline/compare/v0.18.2...v0.18.3) - 2026-08-31

### Added

- render the producer's adoption instruction at both places a consumer reads one ([#174](https://github.com/nickderobertis/onepipeline/pull/174))
- check a plan through the engine's own loader, with consumer checks plugged in ([#172](https://github.com/nickderobertis/onepipeline/pull/172))

## [0.18.2](https://github.com/nickderobertis/onepipeline/compare/v0.18.1...v0.18.2) - 2026-08-31

### Added

- *(notes)* deliver a manager note to both parties of a live dispatch ([#170](https://github.com/nickderobertis/onepipeline/pull/170))

## [0.18.1](https://github.com/nickderobertis/onepipeline/compare/v0.18.0...v0.18.1) - 2026-08-31

### Added

- settle a fast-adoption node complete-but-draft until its dependency publishes ([#164](https://github.com/nickderobertis/onepipeline/pull/164))

## [0.18.0](https://github.com/nickderobertis/onepipeline/compare/v0.17.5...v0.18.0) - 2026-08-30

### Added

- give every dispatch its own scratch directory, and stop killing completed turns ([#162](https://github.com/nickderobertis/onepipeline/pull/162))
- *(settlement)* check a criterion naming a literal in a named file, and report a mismatch as a finding ([#161](https://github.com/nickderobertis/onepipeline/pull/161))

### Fixed

- give the settlement write-back a truthful status vocabulary and fixtures that can fail ([#163](https://github.com/nickderobertis/onepipeline/pull/163))
- make the run views and the ledger say what actually happened to a node ([#159](https://github.com/nickderobertis/onepipeline/pull/159))

## [0.17.5](https://github.com/nickderobertis/onepipeline/compare/v0.17.4...v0.17.5) - 2026-08-29

### Fixed

- *(deps)* link the newest engine releases each requirement already permits ([#156](https://github.com/nickderobertis/onepipeline/pull/156))

## [0.17.4](https://github.com/nickderobertis/onepipeline/compare/v0.17.3...v0.17.4) - 2026-08-29

### Changed

- *(release)* declare release targets in the canonical release-targets.toml ([#154](https://github.com/nickderobertis/onepipeline/pull/154))

### Fixed

- *(ci)* read back what gh answered a write with, rather than printing it as a URL ([#153](https://github.com/nickderobertis/onepipeline/pull/153))

## [0.17.3](https://github.com/nickderobertis/onepipeline/compare/v0.17.2...v0.17.3) - 2026-08-29

### Fixed

- *(engine)* report a settled run and a dead provider as what they are ([#151](https://github.com/nickderobertis/onepipeline/pull/151))

## [0.17.2](https://github.com/nickderobertis/onepipeline/compare/v0.17.1...v0.17.2) - 2026-08-29

### Fixed

- *(writeback)* own what the plan declares and preserve what it does not ([#149](https://github.com/nickderobertis/onepipeline/pull/149))

## [0.17.1](https://github.com/nickderobertis/onepipeline/compare/v0.17.0...v0.17.1) - 2026-08-28

### Fixed

- *(deps)* link the onevcs and onejudge releases carrying three landed fixes ([#147](https://github.com/nickderobertis/onepipeline/pull/147))

## [0.17.0](https://github.com/nickderobertis/onepipeline/compare/v0.16.4...v0.17.0) - 2026-08-28

### Added

- *(edits)* offer a whole accepted edit to a validator, beside the per-command one ([#145](https://github.com/nickderobertis/onepipeline/pull/145))

## [0.16.4](https://github.com/nickderobertis/onepipeline/compare/v0.16.3...v0.16.4) - 2026-08-28

### Added

- *(release)* declare this repository's release targets and prove them complete ([#144](https://github.com/nickderobertis/onepipeline/pull/144))

### Fixed

- *(views)* say a judge rejected the work, and advise reviewing that verdict ([#142](https://github.com/nickderobertis/onepipeline/pull/142))

## [0.16.3](https://github.com/nickderobertis/onepipeline/compare/v0.16.2...v0.16.3) - 2026-08-27

### Fixed

- *(writeback)* preserve authored content the write-back does not own ([#140](https://github.com/nickderobertis/onepipeline/pull/140))

## [0.16.2](https://github.com/nickderobertis/onepipeline/compare/v0.16.1...v0.16.2) - 2026-08-27

### Added

- write node settlement and live graph edits back to the onetaskgraph plan ([#136](https://github.com/nickderobertis/onepipeline/pull/136))

## [0.16.1](https://github.com/nickderobertis/onepipeline/compare/v0.16.0...v0.16.1) - 2026-08-26

### Fixed

- *(deps)* adopt the published onevcs, oneharness-core, oneagentgraph and onejudge ([#137](https://github.com/nickderobertis/onepipeline/pull/137))

## [0.16.0](https://github.com/nickderobertis/onepipeline/compare/v0.15.2...v0.16.0) - 2026-08-26

### Added

- [**breaking**] read a plan from a onetaskgraph project instead of a file ([#134](https://github.com/nickderobertis/onepipeline/pull/134))

## [0.15.2](https://github.com/nickderobertis/onepipeline/compare/v0.15.1...v0.15.2) - 2026-08-26

### Added

- *(driver)* give adopt the attach/detach pair start has ([#133](https://github.com/nickderobertis/onepipeline/pull/133))

### Fixed

- *(sys)* keep a process start token from decaying, and stop reporting a stop that stopped nothing ([#132](https://github.com/nickderobertis/onepipeline/pull/132))
- *(views)* stop prescribing adopt for a settled run, and name requeue for a parked one ([#130](https://github.com/nickderobertis/onepipeline/pull/130))

## [0.15.1](https://github.com/nickderobertis/onepipeline/compare/v0.15.0...v0.15.1) - 2026-08-26

### Fixed

- *(deps)* resolve onevcs 0.15.2, the repair of the 0.15.1 capture regression ([#128](https://github.com/nickderobertis/onepipeline/pull/128))

## [0.15.0](https://github.com/nickderobertis/onepipeline/compare/v0.14.2...v0.15.0) - 2026-08-26

### Added

- add a binding amend op and validate the nodes a live edit introduces ([#120](https://github.com/nickderobertis/onepipeline/pull/120))
- *(engine)* tell a dispatch that died from an agent that failed its task ([#125](https://github.com/nickderobertis/onepipeline/pull/125))

### Fixed

- *(dispatch)* settle library runs on their terminal event ([#126](https://github.com/nickderobertis/onepipeline/pull/126))
- *(engine)* apply every queued message in one reconcile pass ([#127](https://github.com/nickderobertis/onepipeline/pull/127))
- *(release)* ask one release question per release, and tell a pending probe from a failed one ([#121](https://github.com/nickderobertis/onepipeline/pull/121))

## [0.14.2](https://github.com/nickderobertis/onepipeline/compare/v0.14.1...v0.14.2) - 2026-08-25

### Added

- pin every engine at its newest release, refuse a split lock, and stop a stale check ending a publication ([#122](https://github.com/nickderobertis/onepipeline/pull/122))

## [0.14.1](https://github.com/nickderobertis/onepipeline/compare/v0.14.0...v0.14.1) - 2026-08-25

### Fixed

- stop a Windows run deterministically and read a run record an earlier build wrote ([#118](https://github.com/nickderobertis/onepipeline/pull/118))

## [0.14.0](https://github.com/nickderobertis/onepipeline/compare/v0.13.0...v0.14.0) - 2026-08-24

### Added

- *(events)* relay session-correlated release events ([#117](https://github.com/nickderobertis/onepipeline/pull/117))

### Fixed

- *(ci)* read the crates.io index in the shape it serves ([#115](https://github.com/nickderobertis/onepipeline/pull/115))

## [0.13.0](https://github.com/nickderobertis/onepipeline/compare/v0.12.4...v0.13.0) - 2026-08-24

### Added

- give every plan node an adoption mode over its dependencies' releases ([#113](https://github.com/nickderobertis/onepipeline/pull/113))

## [0.12.3](https://github.com/nickderobertis/onepipeline/compare/v0.12.2...v0.12.3) - 2026-08-23

### Added

- *(deps)* link the current engines and route a pushed-unverified publication ([#109](https://github.com/nickderobertis/onepipeline/pull/109))

## [0.12.2](https://github.com/nickderobertis/onepipeline/compare/v0.12.1...v0.12.2) - 2026-08-23

### Fixed

- land the transcript refinements stranded after PR #102 squash-merged ([#108](https://github.com/nickderobertis/onepipeline/pull/108))
- confirm the whole process tree on Windows so a reaped test leaves nothing holding its handle ([#106](https://github.com/nickderobertis/onepipeline/pull/106))

## [0.12.1](https://github.com/nickderobertis/onepipeline/compare/v0.12.0...v0.12.1) - 2026-08-22

### Fixed

- make the transcript carry tool outputs and the telemetry buckets balance ([#102](https://github.com/nickderobertis/onepipeline/pull/102))

## [0.12.0](https://github.com/nickderobertis/onepipeline/compare/v0.11.0...v0.12.0) - 2026-08-22

### Added

- take a surface message off the command line and let a monitor report findings ([#101](https://github.com/nickderobertis/onepipeline/pull/101))

## [0.11.0](https://github.com/nickderobertis/onepipeline/compare/v0.10.1...v0.11.0) - 2026-08-22

### Added

- [**breaking**] let each repository's own merge path verify the change, on the onevcs release with no gate ([#98](https://github.com/nickderobertis/onepipeline/pull/98))

## [0.10.1](https://github.com/nickderobertis/onepipeline/compare/v0.10.0...v0.10.1) - 2026-08-21

### Fixed

- *(deps)* resolve the producer that publishes tool results and per-turn usage ([#96](https://github.com/nickderobertis/onepipeline/pull/96))

## [0.10.0](https://github.com/nickderobertis/onepipeline/compare/v0.9.0...v0.10.0) - 2026-08-21

### Added

- *(lifecycle)* route a failed publication back to a live worker with its evidence ([#93](https://github.com/nickderobertis/onepipeline/pull/93))

## [0.9.0](https://github.com/nickderobertis/onepipeline/compare/v0.8.6...v0.9.0) - 2026-08-20

### Fixed

- *(channel)* [**breaking**] route a reply by the halves it carries, not by arrival order ([#90](https://github.com/nickderobertis/onepipeline/pull/90))

## [0.8.6](https://github.com/nickderobertis/onepipeline/compare/v0.8.5...v0.8.6) - 2026-08-20

### Fixed

- *(views)* tell a recovered identity chain from one that ran out ([#89](https://github.com/nickderobertis/onepipeline/pull/89))

## [0.8.5](https://github.com/nickderobertis/onepipeline/compare/v0.8.4...v0.8.5) - 2026-08-20

### Fixed

- *(deps)* adopt onevcs 0.8.0 in the declaration, the lock, and the call sites ([#86](https://github.com/nickderobertis/onepipeline/pull/86))

## [0.8.4](https://github.com/nickderobertis/onepipeline/compare/v0.8.3...v0.8.4) - 2026-08-20

### Fixed

- *(adopt)* resume or name the dispatch a fresh driver leaves behind ([#84](https://github.com/nickderobertis/onepipeline/pull/84))

## [0.8.3](https://github.com/nickderobertis/onepipeline/compare/v0.8.2...v0.8.3) - 2026-08-19

### Fixed

- link the conversation producer, and prove the stream carries it ([#82](https://github.com/nickderobertis/onepipeline/pull/82))

## [0.8.2](https://github.com/nickderobertis/onepipeline/compare/v0.8.1...v0.8.2) - 2026-08-19

### Added

- *(views)* name every skipped node and the dependency that skipped it ([#80](https://github.com/nickderobertis/onepipeline/pull/80))

## [0.8.1](https://github.com/nickderobertis/onepipeline/compare/v0.8.0...v0.8.1) - 2026-08-19

### Fixed

- *(executor)* hand every node dispatch the run it belongs to ([#76](https://github.com/nickderobertis/onepipeline/pull/76))

## [0.8.0](https://github.com/nickderobertis/onepipeline/compare/v0.7.5...v0.8.0) - 2026-08-18

### Added

- [**breaking**] move onto oneagentgraph 0.3.0 and its persona format ([#74](https://github.com/nickderobertis/onepipeline/pull/74))

## [0.7.5](https://github.com/nickderobertis/onepipeline/compare/v0.7.4...v0.7.5) - 2026-08-18

### Added

- *(lifecycle)* name the ending when a change request's body is not drafted ([#72](https://github.com/nickderobertis/onepipeline/pull/72))

## [0.7.4](https://github.com/nickderobertis/onepipeline/compare/v0.7.3...v0.7.4) - 2026-08-18

### Fixed

- *(ledger)* never leave a torn record, and say when one was found ([#68](https://github.com/nickderobertis/onepipeline/pull/68))

## [0.7.3](https://github.com/nickderobertis/onepipeline/compare/v0.7.2...v0.7.3) - 2026-08-18

### Added

- *(contract)* publish report retention and its path as a supported surface ([#69](https://github.com/nickderobertis/onepipeline/pull/69))

## [0.7.2](https://github.com/nickderobertis/onepipeline/compare/v0.7.1...v0.7.2) - 2026-08-18

### Fixed

- tell a cancelling node from a parked one, and stop heartbeats hiding a stall ([#67](https://github.com/nickderobertis/onepipeline/pull/67))
- prove a recorded pid is still its process, and stop what a run is running ([#65](https://github.com/nickderobertis/onepipeline/pull/65))
- *(deps)* take up a stranded branch's session instead of refusing the retry ([#64](https://github.com/nickderobertis/onepipeline/pull/64))

## [0.7.1](https://github.com/nickderobertis/onepipeline/compare/v0.7.0...v0.7.1) - 2026-08-16

### Fixed

- stop a cancelled dispatch, and stop lying about what a settled node did ([#62](https://github.com/nickderobertis/onepipeline/pull/62))

## [0.7.0](https://github.com/nickderobertis/onepipeline/compare/v0.6.3...v0.7.0) - 2026-08-16

### Added

- *(config)* [**breaking**] bump the launch config to schema 2 for the drafting graph ([#60](https://github.com/nickderobertis/onepipeline/pull/60))

## [0.6.3](https://github.com/nickderobertis/onepipeline/compare/v0.6.2...v0.6.3) - 2026-08-16

### Fixed

- *(deps)* adopt the released oneagentgraph and onevcs ([#58](https://github.com/nickderobertis/onepipeline/pull/58))

## [0.6.1](https://github.com/nickderobertis/onepipeline/compare/v0.6.0...v0.6.1) - 2026-08-15

### Added

- *(plan)* validate node titles at load against onevcs's limit ([#54](https://github.com/nickderobertis/onepipeline/pull/54))

## [0.6.0](https://github.com/nickderobertis/onepipeline/compare/v0.5.0...v0.6.0) - 2026-08-15

### Fixed

- *(views)* report rejections, prove liveness, attribute failures ([#51](https://github.com/nickderobertis/onepipeline/pull/51))

## [0.5.0](https://github.com/nickderobertis/onepipeline/compare/v0.4.0...v0.5.0) - 2026-08-15

### Added

- filter what a run relays, and what one reader of it sees ([#48](https://github.com/nickderobertis/onepipeline/pull/48))

### Fixed

- name the package in the documented install, and let its check block ([#49](https://github.com/nickderobertis/onepipeline/pull/49))

## [0.4.0](https://github.com/nickderobertis/onepipeline/compare/v0.3.1...v0.4.0) - 2026-08-15

### Added

- [**breaking**] replace rounds with a continuous, dependency-driven engine loop ([#46](https://github.com/nickderobertis/onepipeline/pull/46))

## [0.3.1](https://github.com/nickderobertis/onepipeline/compare/v0.3.0...v0.3.1) - 2026-08-15

### Fixed

- link the released sibling and report a node landed, not settled ([#44](https://github.com/nickderobertis/onepipeline/pull/44))

## [0.3.0](https://github.com/nickderobertis/onepipeline/compare/v0.2.0...v0.3.0) - 2026-08-15

### Fixed

- [**breaking**] forward a node's turn budget and refuse a node-level done_when ([#42](https://github.com/nickderobertis/onepipeline/pull/42))

## [0.2.0](https://github.com/nickderobertis/onepipeline/compare/v0.1.15...v0.2.0) - 2026-08-14

### Added

- [**breaking**] say what the run is, not who drives it ([#40](https://github.com/nickderobertis/onepipeline/pull/40))

## [0.1.15](https://github.com/nickderobertis/onepipeline/compare/v0.1.14...v0.1.15) - 2026-08-14

### Fixed

- classify a Windows teardown from what it can check ([#38](https://github.com/nickderobertis/onepipeline/pull/38))

## [0.1.13](https://github.com/nickderobertis/onepipeline/compare/v0.1.12...v0.1.13) - 2026-08-13

### Fixed

- agree on launch state and settle a round honestly ([#32](https://github.com/nickderobertis/onepipeline/pull/32))

## [0.1.12](https://github.com/nickderobertis/onepipeline/compare/v0.1.11...v0.1.12) - 2026-08-13

### Fixed

- cancel a graph run whichever way it is running ([#30](https://github.com/nickderobertis/onepipeline/pull/30))

## [0.1.11](https://github.com/nickderobertis/onepipeline/compare/v0.1.10...v0.1.11) - 2026-08-13

### Fixed

- resolve agent-graph paths against the launch directory ([#27](https://github.com/nickderobertis/onepipeline/pull/27))

## [0.1.10](https://github.com/nickderobertis/onepipeline/compare/v0.1.9...v0.1.10) - 2026-08-12

### Fixed

- refuse to launch onto an identity a live run already holds ([#24](https://github.com/nickderobertis/onepipeline/pull/24))

## [0.1.9](https://github.com/nickderobertis/onepipeline/compare/v0.1.8...v0.1.9) - 2026-08-12

### Fixed

- forward plan persona to node graph ([#22](https://github.com/nickderobertis/onepipeline/pull/22))

## [0.1.8](https://github.com/nickderobertis/onepipeline/compare/v0.1.7...v0.1.8) - 2026-08-12

### Added

- forward per-run graph overrides through start and adopt ([#19](https://github.com/nickderobertis/onepipeline/pull/19))

## [0.1.7](https://github.com/nickderobertis/onepipeline/compare/v0.1.6...v0.1.7) - 2026-08-12

### Added

- deliver a context note into the running turn ([#17](https://github.com/nickderobertis/onepipeline/pull/17))

## [0.1.6](https://github.com/nickderobertis/onepipeline/compare/v0.1.5...v0.1.6) - 2026-08-11

### Changed

- reach onevcs by calling it, not by spawning it ([#15](https://github.com/nickderobertis/onepipeline/pull/15))

## [0.1.5](https://github.com/nickderobertis/onepipeline/compare/v0.1.4...v0.1.5) - 2026-08-11

### Fixed

- read a publication's outcome from the stream onevcs writes ([#13](https://github.com/nickderobertis/onepipeline/pull/13))

## [0.1.4](https://github.com/nickderobertis/onepipeline/compare/v0.1.3...v0.1.4) - 2026-08-10

### Fixed

- make the ingest-refusal journey pass on Windows ([#11](https://github.com/nickderobertis/onepipeline/pull/11))

## [0.1.3](https://github.com/nickderobertis/onepipeline/compare/v0.1.2...v0.1.3) - 2026-08-09

### Fixed

- dispatch through oneagentgraph, and fail a launch it refuses ([#7](https://github.com/nickderobertis/onepipeline/pull/7))

## [0.1.1](https://github.com/nickderobertis/onepipeline/compare/v0.1.0...v0.1.1) - 2026-08-09

### Added

- port e2e suite and implement the onepipeline contract ([#2](https://github.com/nickderobertis/onepipeline/pull/2))

## [0.1.0](https://github.com/nickderobertis/onepipeline/releases/tag/v0.1.0) - 2026-08-08

### Added

- bootstrap the repo and lay the contract down interface-only

### Documentation

- say each thing where it is true and nowhere else

### Fixed

- gate the copies of the contract that live outside it
- close the llmlint findings the first full-tree run surfaced
# Changelog

All notable changes to this project are documented here.

This file is maintained by [release-plz](https://release-plz.dev/) from
Conventional Commits — do not edit it by hand.
