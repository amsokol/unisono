#!/usr/bin/env bash
# Writes the skills as an application gets them, each whole in its folder. Here they link to the
# example and to our documents. There a file of the example goes along, with `.txt` behind its name so
# that no tool of the application takes it for one of its own, and all else is named by its address
# in the version that it belongs to.
# Run it as `bash scripts/mise/release-skills.sh <folder> <version>`: it needs no tool.
set -euo pipefail

cd "$(dirname "$0")/../.."

out=${1:?say a folder}
version=${2:?say a version}
for skill in skills/*/; do
  into=$out/$(basename "$skill")
  mkdir -p "$into"
  while read -r file; do
    mkdir -p "$into/$(dirname "$file")"
    cp "$file" "$into/$file.txt"
  done < <(grep -oE '\]\(\.\./\.\./example/[^)]+' "$skill/SKILL.md" | sed 's|](../../||' | sort -u)
  sed -E -e 's#\]\(\.\./\.\./(example/[^)]+)\)#](\1.txt)#g' \
    -e "s#\]\(\.\./\.\./#](https://github.com/amsokol/unisono/blob/v$version/#g" \
    "$skill/SKILL.md" >"$into/SKILL.md"
  if grep -nE '\]\(\.\.?/' "$into/SKILL.md" >&2; then
    echo "$skill/SKILL.md links to what an application does not have" >&2
    exit 1
  fi
done
