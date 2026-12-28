#!/usr/bin/env bash
# Writes the generated files. Run it as `mise run gen`.
#   generator/examples/<name>/openapi.json: the whole OpenAPI document of the contract there.
#   generator/marks/tests/carried/: what `smithy build` alone gives for the contract
#   there, from which the tests go on.
#   generator/examples/<name>/rust/src/api/: the code that openapi-mcp-rust writes for the example.
#   example/<component>/: the document, the code and the clients of each component of the example,
#   all by the command unisono.
# Another folder for the first two may be given, which `mise run gen:check` does: the
# third knows by itself whether its code is out of date.
set -euo pipefail

cd "$(dirname "$0")/../.."
into=$(cd "${1:-.}" && pwd)

built=$(mktemp -d)
trap 'rm -rf "$built"' EXIT

# Builds the contract of a folder, and says where its model and its document are.
build() {
  (cd "$1" && smithy build --quiet --output "$built/$1" >&2)
  model=$built/$1/server/model/model.json
  openapi=$(echo "$built/$1"/server/openapi/*.openapi.json)
}

for settings in generator/examples/*/smithy-build.json; do
  folder=$(dirname "$settings")
  build "$folder"
  mkdir -p "$into/$folder"
  cargo run --quiet --locked --package smithy-openapi-marks -- \
    --model "$model" --openapi "$openapi" \
    --service "$(sed -nE 's/^ *"service": "([^"]+)".*/\1/p' "$settings")" \
    --constant 'example.library#errorCode=code' \
    --output "$into/$folder/openapi.json"
done

folder=generator/marks/tests/carried
build "$folder"
mkdir -p "$into/$folder"
cp "$model" "$into/$folder/model.json"
cp "$openapi" "$into/$folder/openapi.json"

if [[ $# == 0 ]]; then
  for settings in generator/examples/*/rust/openapi-mcp-rust.toml; do
    cargo run --quiet --locked --package openapi-mcp-rust -- generate --settings "$settings"
  done
  cargo run --quiet --locked --package unisono-generator -- generate example
fi
