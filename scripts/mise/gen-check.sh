#!/usr/bin/env bash
# Fails when a generated file is not what the current tools write.
# Run it as `mise run gen:check`.
set -euo pipefail

cd "$(dirname "$0")/../.."

fresh=$(mktemp -d)
trap 'rm -rf "$fresh"' EXIT
bash scripts/mise/gen.sh "$fresh"

stale=0
while read -r file; do
  if ! diff -u "$file" "$fresh/$file" >&2; then
    stale=1
  fi
done < <(cd "$fresh" && find . -type f | sed 's|^\./||' | sort)
# What was written once and is written no more. A document that is written by hand has a
# program that is made from it.
for file in generator/examples/*/openapi.json; do
  if [[ ! -e "$fresh/$file" && ! -e "$(dirname "$file")/rust" ]]; then
    echo "$file is left over, no contract gives it: delete it" >&2
    stale=1
  fi
done

for settings in generator/examples/*/rust/openapi-mcp-rust.toml; do
  cargo run --quiet --locked --package openapi-mcp-rust -- check --settings "$settings" || stale=1
done
cargo run --quiet --locked --package unisono-generator -- check example || stale=1

# A program that takes the code in has settings of its own for rustfmt, and they change nothing.
own=$fresh/own
mkdir -p "$own/rust"
cp generator/examples/by-hand/openapi.json "$own/"
cp -R generator/examples/by-hand/rust/openapi-mcp-rust.toml generator/examples/by-hand/rust/src "$own/rust/"
for form in 'max_width = 120\nuse_small_heuristics = "Max"' 'max_width = 60\nstyle_edition = "2021"\nhard_tabs = true'; do
  printf '%b\n' "$form" >"$own/rust/rustfmt.toml"
  rustfmt --edition 2024 "$own/rust/src/lib.rs"
  cargo run --quiet --locked --package openapi-mcp-rust -- \
    check --settings "$own/rust/openapi-mcp-rust.toml" || stale=1
done
if [[ "$stale" == 1 ]]; then
  echo 'generated files are out of date: run mise run gen' >&2
fi
exit "$stale"
