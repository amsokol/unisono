#!/usr/bin/env bash
# Fails when a contract breaks those who call it as it was in the last release, or in the commit that
# is named. Run it as `mise run lint:breaking -- [<commit>]`.
set -euo pipefail

cd "$(dirname "$0")/../.."

was=${1:-$(git describe --tags --abbrev=0 --match 'v*')}
echo "The contracts against $was" >&2
before=$(mktemp -d)
trap 'rm -rf "$before"' EXIT
git archive "$was" | tar -x -C "$before"
mkdir -p "$before/.cache"
cp -R .cache/proto "$before/.cache/proto"

# buf compares each folder of contracts by itself. Without this, a file of another folder that a
# contract no longer imports would be one that has gone.
buf breaking --exclude-imports --against "$before" || {
  echo "A change that callers do not feel stays in the package; any other goes into a new one, v2 beside v1." >&2
  exit 1
}
