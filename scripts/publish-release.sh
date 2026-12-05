#!/usr/bin/env bash
set -euo pipefail

fail() {
  echo "::error::$*" >&2
  exit 1
}

find_release() {
  gh api --paginate --slurp "repos/$GH_REPO/releases?per_page=100" |
    jq -r --arg tag "$RELEASE_TAG" '
      [.[][] | select(.tag_name == $tag)] |
      if length > 1 then error("Multiple releases for " + $tag)
      else .[] | [.id, .draft] | @tsv end'
}

list_assets() {
  gh api --paginate --slurp "$release_api/assets?per_page=100" | jq -c '[.[][] | {name, state}]'
}

ref="refs/tags/$RELEASE_TAG"
refs="$(git ls-remote origin "$ref" "$ref^{}")"
sha="$(awk -v ref="$ref" '$2 == ref { sha = $1 } $2 == ref "^{}" { peeled = $1 } END { print (peeled ? peeled : sha) }' <<< "$refs")"
checkout_sha="$(git rev-parse HEAD)"
[[ "$sha" == "$checkout_sha" ]] || fail "Tag $RELEASE_TAG no longer points to $checkout_sha"

shopt -s nullglob
files=("$1"/*)
((${#files[@]})) || fail "No verified packages in $1"
expected="$(jq -cn --args '$ARGS.positional | sort' "${files[@]##*/}")"
release="$(find_release)"
IFS=$'\t' read -r release_id draft <<< "$release"
case "$draft" in
  false) exit 0 ;;
  true)
    release_api="repos/$GH_REPO/releases/$release_id"
    assets="$(list_assets)"
    unexpected="$(jq -cr --argjson expected "$expected" '[.[].name] - $expected' <<< "$assets")"
    [[ "$unexpected" == '[]' ]] || fail "Release draft $RELEASE_TAG has unexpected assets: $unexpected"
    gh release upload "$RELEASE_TAG" "${files[@]}" --clobber
    ;;
  '')
    bash scripts/package.sh --notes "${RELEASE_TAG#v}" > release-notes.md
    prerelease=false
    case "$RELEASE_TAG" in *-*) prerelease=true ;; esac
    gh release create "$RELEASE_TAG" "${files[@]}" --verify-tag --draft \
      --prerelease="$prerelease" --notes-file release-notes.md --generate-notes
    release="$(find_release)"
    IFS=$'\t' read -r release_id draft <<< "$release"
    [[ "$draft" == true ]] || fail "Could not find the draft for $RELEASE_TAG"
    release_api="repos/$GH_REPO/releases/$release_id"
    ;;
  *) fail "Invalid release state for $RELEASE_TAG" ;;
esac

assets="$(list_assets)"
if ! jq -e --argjson expected "$expected" '
  (map(.name) | sort) == $expected and all(.[]; .state == "uploaded")
' <<< "$assets" >/dev/null; then
  fail "Draft $RELEASE_TAG does not contain exactly the verified uploads: $assets"
fi
gh api --method PATCH "$release_api" -F draft=false --silent
