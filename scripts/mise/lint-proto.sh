#!/usr/bin/env bash
# Checks the contracts: their form, the rules of buf and our own, and that nothing here lets buf
# ask the Buf Schema Registry. Run it as `mise run lint:proto`.
set -euo pipefail

cd "$(dirname "$0")/../.."

failed=0
fail() {
  echo "$1" >&2
  failed=1
}

buf lint || failed=1

while read -r file; do
  [[ -e "$file" ]] || continue
  buf format --diff --exit-code "$file" || fail "$file: buf format -w \"$file\" sets it right"
  grep -qx 'edition = "2024";' "$file" || fail "$file: a contract is written in edition 2024"
done < <(git ls-files --cached --others --exclude-standard '*.proto')

while read -r file; do
  [[ -e "$file" ]] || continue
  if grep -nE '^\s*(-\s*)?(deps|remote|module|git_repo)\s*:' "$file" >&2; then
    fail "$file: mise brings what a contract needs, and buf nothing: scripts/mise/protos.sh"
  fi
done < <(git ls-files --cached --others --exclude-standard '*buf.yaml' '*buf.gen.yaml')
if [[ -n "$(git ls-files --cached --others --exclude-standard '*buf.lock')" ]]; then
  fail 'a buf.lock says that buf takes something from the Buf Schema Registry'
fi
exit "$failed"
