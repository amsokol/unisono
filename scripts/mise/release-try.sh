#!/usr/bin/env bash
# Unpacks an archive of a release on the system that it is for, and looks whether each program in
# it runs. On a tag each has to say the version of the tag.
# Run it as `bash scripts/mise/release-try.sh <archive>`: it needs no tool.
set -euo pipefail

cd "$(dirname "$0")/../.."

archive=${1:?say an archive}
tag=$(git tag --points-at HEAD 'v[0-9]*')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xzf "$archive" -C "$work"

[[ -f "$work/proto/unisono/signin/v1/sign_in.proto" ]] || { echo "$archive has no protos" >&2; exit 1; }
[[ -f "$work/skills/unisono-component/example/loans/rust/src/lib.rs.txt" ]] || { echo "$archive has no skills" >&2; exit 1; }
[[ -f "$work/licenses/google.golang.org/protobuf/LICENSE" ]] || { echo "$archive has no licenses of others" >&2; exit 1; }
for program in buf-plugin-unisono protoc-gen-unisono protoc-gen-unisono-rust; do
  said=$("$work/bin/$program" --version)
  echo "$said"
  if [[ "$said" != "$program v"* || (-n "$tag" && "$said" != "$program $tag") ]]; then
    echo "$program of $archive should say \"$program ${tag:-v…}\"" >&2
    exit 1
  fi
done
