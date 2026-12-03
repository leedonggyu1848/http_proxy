#!/usr/bin/env bash
# Remove local worktrees and branches whose PR is merged.
# Worktrees with uncommitted changes and branches without a merged PR are kept.
# GitHub deletes the remote branch on merge; this prunes the stale remote refs.
#
# Usage: scripts/agent/cleanup-merged.sh [--dry-run]
set -euo pipefail

dry_run=false
case "${1:-}" in
    "") ;;
    --dry-run) dry_run=true ;;
    *) echo "usage: scripts/agent/cleanup-merged.sh [--dry-run]" >&2; exit 2 ;;
esac

main_root=$(git rev-parse --path-format=absolute --git-common-dir)
main_root=${main_root%/.git}
cd "$main_root"
git fetch --prune --quiet origin

is_merged() {
    [ "$(gh pr list --head "$1" --state merged --json number --jq length)" -gt 0 ]
}

worktree=""
while IFS= read -r line; do
    case "$line" in
        "worktree "*) worktree=${line#worktree } ;;
        "branch refs/heads/"*)
            branch=${line#branch refs/heads/}
            [ "$worktree" != "$main_root" ] || continue
            [ "$branch" != main ] || continue
            is_merged "$branch" || continue
            if [ -n "$(git -C "$worktree" status --porcelain)" ]; then
                echo "keep  $worktree ($branch): uncommitted changes"
                continue
            fi
            echo "remove $worktree ($branch)"
            if ! $dry_run; then
                git worktree remove "$worktree"
                git branch -D "$branch" > /dev/null
            fi
            ;;
    esac
done < <(git worktree list --porcelain)

# Merged branches that no longer have a worktree.
while IFS= read -r branch; do
    [ "$branch" != main ] || continue
    git worktree list --porcelain | grep -qx "branch refs/heads/$branch" && continue
    is_merged "$branch" || continue
    echo "remove branch $branch"
    $dry_run || git branch -D "$branch" > /dev/null
done < <(git for-each-ref --format='%(refname:short)' refs/heads/)
