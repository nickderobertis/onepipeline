#!/usr/bin/env bash
# SPIKE: the launch check deciding from the `reviews` the engine hands it. It asks the store
# nothing to accept a plan, or to refuse one whose review lapsed. Only an unapproved design,
# whose question needs the document's key, still asks for that key.
set -euo pipefail
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
root=$(dirname -- "$script_dir")
cd -- "$root"
export PATH="$root/.venv/bin:$PATH"
input=$(mktemp "${TMPDIR:-/tmp}/plan-attestation-check.XXXXXX")
trap 'rm -f -- "$input"' EXIT
# The reviews alone: the plan beside them is a megabyte no later step reads.
jq -ce '{project, name, reviews: (.reviews // error("the engine handed this check no reviews"))}' >"$input"
# An approval answered here and not yet on the board is told to it first, and this reading of the
# board then predates it: the launch is refused with that said, and the next one finds it there.
waiting=()
if [ "${ORCHESTRATOR_SPIKE_APPROVAL:-}" = here ]; then
    for answered in "$ORCHESTRATOR_SPIKE_HELD"/approvals/*.json; do
        [ -f "$answered" ] || continue
        scripts/design-approval.sh finish "$answered" once && waiting+=(told) || waiting+=(untold)
    done
fi
bar=$(oneagentgraph run graphs/planner.yaml --judge-only --member worker --persona graphs/../personas/planner.yaml --bar-fingerprint)
[ -n "$bar" ]
found=$(jq -c --arg bar "$bar" '
    def held($kind; $under): ([.attestations[] | select(.kind == $kind)][0]) as $a
        | if $a == null then {state: "absent", reason: null} elif $a.state == "valid" and $a.bar != $under then {state: "void", reason: "bar-moved"} else {state: $a.state, reason: $a.reason} end;
    .project as $plan | .reviews as $r
    | [$r.records[] | select(.record != "task" or ((.status // "") | IN("done", "cancelled") | not))
        | {item: .id, kind: "plan-review"} + held("plan-review"; $bar)]
      + (if $r.launched then [] else
          ([$r.records[] | select(.output.template == "design-doc") | {item: .id, kind: "design-approval", template: .output.template_digest, location: .output.location} + held("design-approval"; .output.template_digest)]
           | if . == [] then [{item: $plan, kind: "design-approval", state: "absent", reason: "the plan holds no design document rendered from onepipeline:design-doc"}] else . end) end)
    | map(select(.state != "valid"))' "$input")
if [ "${#waiting[@]}" -gt 0 ] && [ "$found" != "[]" ]; then
    said="an approval answered on this host had not reached the board when it was read"
    [[ " ${waiting[*]} " != *" untold "* ]] && said+="; it is there now" || said+=", and the board did not take it"
    printf '{"refusals":[{"node":null,"field":null,"reason":"%s; launch again"}]}\n' "$said"
    exit 0
fi
if [ "$found" = "[]" ]; then
    printf '{"refusals":[]}\n'
    exit 0
fi
plan=$(jq -r .project "$input")
name=$(jq -r '.name // .project' "$input")
. "$script_dir/launcher-session.sh"
while IFS= read -r line; do
    document=$(jq -r 'select(.kind == "design-approval" and .template) | .item' <<<"$line")
    if [ -n "$document" ] && [ -n "${ONEPIPELINE_LAUNCHER_SESSION:-}" ]; then
        snapshot=$(onetaskgraph document approval snapshot "$document" --kind design-approval --bar "$(jq -r .template <<<"$line")" --json --no-interactive)
        line=$(jq -c --argjson snapshot "$snapshot" --arg plan "$plan" --arg name "$name" --arg session "$ONEPIPELINE_LAUNCHER_SESSION" '. + {human_item: {schema_version: 1,
            dedup_key: "design-approval:\(.item):\($snapshot.key)", kind: "question", priority: "medium", title: "Is the design of \"\($name)\" approved?",
            body: "[Read the design document](\(.location)) for \"\($name)\".", choices: [{id: "approve", title: "Approve", description: "The design is right as written, and the plan may run."}],
            owner: {session: $session, run: null, plan: $plan}, block: {scope: "nothing"}, approval: {board_copy: .item, key: $snapshot.key}, approval_action: {adapter: "design-approval", choice: "approve"}}}' <<<"$line")
    fi
    printf '%s\n' "$line"
done < <(jq -c '.[]' <<<"$found") |
    jq -cs '{refusals: [.[] | {node: null, field: null, reason: "\(.item): \(.kind) is \(.state)\(if .reason then " (\(.reason))" else "" end)"} + (if .human_item then {human_item} else {} end)]}'
