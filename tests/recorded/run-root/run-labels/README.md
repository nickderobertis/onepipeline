Recorded on 2026-10-21 from this host's `ai-orchestrator/runs`:
`ended` is `nx-heal-removal-revise`; `driven` is
`dag-ui-project-centric`, which was being driven by another session.
Only launch, plan, journal and old summary are retained. The test replays the
live record's process claim against a driver it starts itself, so it neither
requires nor signals the original host process.

`overlay-0.121/labels.json` was written on 2026-11-30 by the released
`onepipeline 0.121.0` binary's `label` verb over a copy of `ended`, under the
64-character label-value rule, with two values at that bound: `parent`
(ASCII) and `title` (64 `é`).

`overlay-v2/labels.json` was written on 2026-11-30 by this repository's own
`label` verb (the build that introduced `labels.json` `schema_version` 2) over
a copy of `ended`, with `parent` at the 255-character bound and `title` (65
`é`) one past the version-1 rule, so it is written at version 2.
