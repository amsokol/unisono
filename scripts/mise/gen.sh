#!/usr/bin/env bash
# Writes the generated files. Run it as `mise run gen`.
# Each buf.gen.yaml says what is made of one contract, and where it goes. All of it lies in folders
# with the name generated, and nothing else does.
# Another folder to write into may be given, which `mise run gen:check` does. Our own programs for
# buf have to be built before: `mise run plugins`.
set -euo pipefail

cd "$(dirname "$0")/../.."
into=${1:-.}

while read -r template; do
  if [[ -d "$into/$(dirname "$template")" ]]; then
    find "$into/$(dirname "$template")" -type d -name generated -prune -exec rm -r {} +
  fi
  buf generate --template "$template" --output "$into"
done < <(git ls-files --cached --others --exclude-standard '*buf.gen.yaml' | sort)
