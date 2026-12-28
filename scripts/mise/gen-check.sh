#!/usr/bin/env bash
# Fails when a generated file is not what the current tools write, or when one is left over that
# they write no more. Run it as `mise run gen:check`.
set -euo pipefail

cd "$(dirname "$0")/../.."

fresh=$(mktemp -d)
trap 'rm -rf "$fresh"' EXIT
bash scripts/mise/gen.sh "$fresh"

written=$(cd "$fresh" && find . -type f | sed 's|^\./||' | sort)
kept=$(git ls-files --cached --others --exclude-standard -- '*/generated/*' '*.openapi.yaml' '*.mcp.json' |
  while read -r file; do [[ ! -e "$file" ]] || echo "$file"; done | sort)
stale=0
diff -u --label 'in the repository' --label 'written now' <(echo "$kept") <(echo "$written") >&2 || stale=1
while read -r file; do
  [[ ! -e "$file" ]] || diff -u "$file" "$fresh/$file" >&2 || stale=1
done <<<"$written"
if [[ "$stale" == 1 ]]; then
  echo 'generated files are out of date: run mise run gen' >&2
fi
exit "$stale"
