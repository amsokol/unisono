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

if git ls-files -z --cached --others --exclude-standard | xargs -0 grep -nIiwE -- "$words" >&2; then
  echo 'these words must not stand in this repository' >&2
  failed=1
fi
if git log --all --format='%h %an%n%B' --patch --unified=0 | grep -aiwE -- "$words" >&2; then
  echo 'these words must not stand in its history' >&2
  failed=1
fi

# What a person writes of a component, without the code that is generated beside it.
logic=$(git ls-files --cached --others --exclude-standard 'example/books/rust/src/*.rs' 'example/loans/rust/src/*.rs' |
  grep -vE '/src/(api|books)/')
if xargs grep -niwE 'http|mcp' >&2 <<<"$logic"; then
  echo 'the logic of a component knows how a call travels' >&2
  failed=1
fi
exit "$failed"
