#!/usr/bin/env bash
# Records a change, then rebuilds CHANGELOG.md with it.
# Run it as `mise run change -- -k <kind> -b <text>`.
set -euo pipefail

cd "$(dirname "$0")/../.."

changie new "$@"
mise run changelog
