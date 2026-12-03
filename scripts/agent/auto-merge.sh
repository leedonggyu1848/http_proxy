#!/usr/bin/env bash
# Enable squash auto-merge for a PR and exit without waiting for CI.
# The squash subject is the PR's first commit title plus " (#N)", so a Korean PR
# title never becomes the commit title. GitHub merges once the required pr-gate check passes.
#
# Usage: scripts/agent/auto-merge.sh [--dry-run] <PR number>
set -euo pipefail

dry_run=false
if [ "${1:-}" = --dry-run ]; then
    dry_run=true
    shift
fi
[ $# -eq 1 ] && [[ $1 =~ ^[0-9]+$ ]] || {
    echo "usage: scripts/agent/auto-merge.sh [--dry-run] <PR number>" >&2
    exit 2
}
pr=$1

# messageHeadline truncates long titles with an ellipsis, so read the full message.
headline=$(gh api "repos/{owner}/{repo}/pulls/$pr/commits" --jq '.[0].commit.message' | head -n 1)
# <type>: <imperative summary> in English, as AGENTS.md "Git과 커밋 지침" requires.
if ! LC_ALL=C bash -c '[[ $1 =~ ^[a-z]+(\([a-z0-9-]+\))?:\ [A-Z][\ -~]*$ ]]' _ "$headline"; then
    echo "first commit title does not match '<type>: <Imperative summary>': $headline" >&2
    exit 1
fi

subject="$headline (#$pr)"
if $dry_run; then
    echo "would enable auto-merge: $subject"
    exit 0
fi
gh pr merge "$pr" --auto --squash --subject "$subject"
echo "auto-merge enabled: $subject"
