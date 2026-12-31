#!/usr/bin/env bash
# `onevcs boundary inspect` as a store asks it, once per repository, answered from one question
# about every repository of the plan: what a copy that asked them together would spend.
# Reads one request on stdin; REPOSITORIES (space separated owner/name) and KEEP are its own.
set -euo pipefail
request=$(cat)
if [ ! -s "$KEEP" ]; then
    query='query{'
    n=0
    for slug in $REPOSITORIES; do
        query+="r$n: repository(owner: \"${slug%/*}\", name: \"${slug#*/}\"){nameWithOwner visibility defaultBranchRef{branchProtectionRule{requiredStatusCheckContexts}}} "
        n=$((n + 1))
    done
    "$ONEVCS_GH" api graphql -f query="$query}" >"$KEEP"
fi
slug=$(jq -r '.repository | sub("^github.com/"; "")' <<<"$request")
jq -c --arg slug "$slug" '{visibility: ([.data[] | select(.nameWithOwner == $slug) | .visibility][0] // "unknown" | ascii_downcase)}' "$KEEP"
