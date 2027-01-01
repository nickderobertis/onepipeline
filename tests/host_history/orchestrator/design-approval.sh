#!/usr/bin/env bash
# SPIKE: the approval adapter starting the store once. The bar is the design template's digest,
# which the engine resolves from files: asked of it straight, without the launcher in between.
# With ORCHESTRATOR_SPIKE_APPROVAL=here the answer is kept on this host and confirmed at once, and
# a process left running tells the board: `finish FILE` is that process, and the launch check runs
# it for an answer that has not got there yet.
set -euo pipefail
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
cd -- "$(dirname -- "$script_dir")"
. scripts/credentials-env.sh
export_host_credentials design-approval
bar() { "${ORCHESTRATOR_SPIKE_ENGINE:?the engine program}" template resolve design-doc --json </dev/null | jq -er .digest; }
tell_the_board() {
    .venv/bin/onetaskgraph document approval record --kind design-approval --bar "$(bar)" --label Design --no-interactive
}
case "${1:-}" in
    record)
        if [ "${ORCHESTRATOR_SPIKE_APPROVAL:-}" != here ]; then
            tell_the_board
            exit
        fi
        kept=$ORCHESTRATOR_SPIKE_HELD/approvals
        mkdir -p "$kept"
        cat >"$kept/partial.$$"
        key=$(jq -er '.key | select(test("^v1:[0-9a-f]{64}$"))' "$kept/partial.$$")
        mv "$kept/partial.$$" "$kept/${key#v1:}.json"
        setsid "$0" finish "$kept/${key#v1:}.json" </dev/null >/dev/null 2>&1 &
        jq -c '{board_copy, key}' "$kept/${key#v1:}.json"
        ;;
    finish)
        # One teller at a time; another that comes meanwhile waits and finds it told.
        exec 9>"$2.lock"
        flock 9
        [ -f "$2" ] || exit 0
        for wait in 1 2 4 8 0; do
            if answer=$(ORCHESTRATOR_SPIKE_APPROVAL=version tell_the_board <"$2" 2>"$2.why"); then
                key=$(jq -r .key "$2")
                if jq -e --arg key "$key" '.key == $key' <<<"$answer" >/dev/null 2>&1 || [ "$(cut -f2 <<<"$answer")" = "$key" ]; then
                    mv "$2" "${2%.json}.told"
                else
                    # The document moved on since the person read it: nobody approved what it is now.
                    mv "$2" "${2%.json}.stale"
                fi
                exit 0
            fi
            [ "${3:-}" != once ] || break
            sleep "$wait"
        done
        exit 1
        ;;
    undo) exec .venv/bin/onetaskgraph document approval undo --kind design-approval --no-interactive ;;
    *) exit 2 ;;
esac
