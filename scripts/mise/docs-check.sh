#!/usr/bin/env bash
# Fails when the tree in ARCHITECTURE.md, section "The folders", does not name a folder
# at the root, or names one that is not there, or when a skill links to what an application does not
# get. Run it as `mise run docs:check`.
set -euo pipefail

cd "$(dirname "$0")/../.."

tree=$(awk '/^#+ /{ here = ($0 ~ /^#+ The folders$/) } here' ARCHITECTURE.md)
# Tracked files and new ones, so that a folder counts before it is added to git.
failed=0
while read -r folder; do
  if ! grep -qE "^${folder//./\\.}/ " <<<"$tree"; then
    echo "ARCHITECTURE.md, section \"The folders\", does not name $folder/" >&2
    failed=1
  fi
done < <(git ls-files --cached --others --exclude-standard | awk -F/ 'NF > 1 { print $1 }' | sort -u)
while read -r folder; do
  if [[ ! -d "$folder" ]]; then
    echo "ARCHITECTURE.md, section \"The folders\", names $folder/, which is not there" >&2
    failed=1
  fi
done < <(sed -nE 's|^([^/ ]+)/ .*|\1|p' <<<"$tree")
skills=$(mktemp -d)
trap 'rm -rf "$skills"' EXIT
bash scripts/mise/release-skills.sh "$skills" 0.0.0 || failed=1
exit "$failed"
