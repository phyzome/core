#!/bin/sh
# Tag the version a commit of main introduces, and start the release workflow.
#
#   sh scripts/release/tag.sh COMMIT
#
# Run by .github/workflows/tag.yml from a checkout of COMMIT, after every check
# of that commit passed. Most commits introduce no version: then this says why
# and changes nothing. Running it again is safe: it never moves a tag, and never
# starts a second release run for a commit that has one.
#
# Needs `gh` with a token that may write contents and actions, and
# GITHUB_REPOSITORY.
set -eu
commit=$1
repo=repos/$GITHUB_REPOSITORY

skip() { echo "nothing to tag: $1"; exit 0; }

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
printf '%s\n' "$version" | grep -q -E '^[0-9]+\.[0-9]+\.[0-9]+$' || skip "version '$version' is not X.Y.Z"
tag=v$version

entry=$(awk -v h="## $version" '$0 == h { on = 1; next } /^## / { on = 0 } on' CHANGELOG.md)
[ -n "$entry" ] || skip "CHANGELOG.md has no '## $version' section"
# The same test as the gate of release.yml: the first line with text is a date.
printf '%s\n' "$entry" | awk 'NF { print; exit }' | grep -q -E '^[0-9]{1,2} [A-Z][a-z]+ 20[0-9]{2}\.' || skip "the changelog entry for $version does not begin with its release date"

# matching-refs answers by prefix (v1.2.3 also finds v1.2.30) and with an empty
# list, not an error, when there is none.
refs=$(gh api "$repo/git/matching-refs/tags/$tag")
found=$(printf '%s\n' "$refs" | jq -r --arg r "refs/tags/$tag" '.[] | select(.ref == $r) | "\(.object.type) \(.object.sha)"')
if [ -n "$found" ]; then
  at=${found#* }
  # An annotated tag, as made by hand, names a tag object: ask for its commit.
  if [ "${found%% *}" = tag ]; then
    object=$(gh api "$repo/git/tags/$at")
    at=$(printf '%s\n' "$object" | jq -r '.object.sha')
  fi
  [ "$at" = "$commit" ] || skip "$tag already exists, on $at"
  # Tagged by hand, or by an earlier run of this script that stopped here.
  runs=$(gh api "$repo/actions/workflows/release.yml/runs?head_sha=$commit&per_page=1")
  count=$(printf '%s\n' "$runs" | jq -r '.total_count')
  [ "$count" = 0 ] || skip "$tag exists on this commit and its release run was started; if it failed, run it again from the Actions page"
else
  gh api --method POST "$repo/git/refs" -f "ref=refs/tags/$tag" -f "sha=$commit" >/dev/null
  echo "created $tag on $commit"
fi

# GitHub starts no workflow for a tag pushed with a workflow's own token, so
# ask for the release explicitly.
gh workflow run release.yml --repo "$GITHUB_REPOSITORY" --ref "$tag"
echo "started the release of $tag"
