#!/usr/bin/env bash
# SPIKE: the approval adapter starting the store once. The bar is the design template's digest,
# which the engine resolves from files: read straight from it, without the launcher in between.
set -euo pipefail
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
cd -- "$(dirname -- "$script_dir")"
. scripts/credentials-env.sh
export_host_credentials design-approval
case "${1:-}" in
    record)
        bar=$("${ORCHESTRATOR_SPIKE_ENGINE:?the engine program}" template resolve design-doc --json </dev/null | jq -er .digest)
        exec .venv/bin/onetaskgraph document approval record --kind design-approval --bar "$bar" --label Design --no-interactive
        ;;
    undo) exec .venv/bin/onetaskgraph document approval undo --kind design-approval --no-interactive ;;
    *) exit 2 ;;
esac
