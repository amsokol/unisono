#!/usr/bin/env bash
# Fails when a word stands where it must not. Run it as `mise run lint:words`.
#   Everywhere, in every commit too: the word that would make of a framework more than it is, and
#   the names of private programs that use it. Those stand one on a line in .private-words, which
#   git ignores: this repository is public, so not even this check may say them.
#   In the logic of the example: how a call travels.
set -euo pipefail

cd "$(dirname "$0")/../.."

failed=0
# The brackets keep this file itself out of what is found.
words='kerne[l]'
if [[ -s .private-words ]]; then
  words+="|$(paste -sd '|' .private-words)"
fi

# Whether the words stand in the files, also in those that git does not know yet. That the search
# itself has failed is no answer.
found() {
  local code=0
  git grep --untracked -nIiwE "$@" >&2 || code=$?
  ((code <= 1)) || exit "$code"
  return "$code"
}

if found -e "$words"; then
  echo 'these words must not stand in this repository' >&2
  failed=1
fi
if git log --all --format='%h %an%n%B' --patch --unified=0 | grep -aiwE -- "$words" >&2; then
  echo 'these words must not stand in its history' >&2
  failed=1
fi

if found -e 'http|mcp' -- 'example/books/rust/src/*.rs' 'example/loans/rust/src/*.rs'; then
  echo 'the logic of a component knows how a call travels' >&2
  failed=1
fi
exit "$failed"
