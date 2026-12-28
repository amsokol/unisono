#!/usr/bin/env bash
# Builds our plugins of protoc and buf into a folder, the way a release gives them out: for the
# system that GOOS and GOARCH name, or for this one.
# Run it as `bash scripts/mise/release-programs.sh <folder>`.
set -euo pipefail

cd "$(dirname "$0")/../.."

mkdir -p "${1:?say a folder}"
CGO_ENABLED=0 go build -trimpath -ldflags='-s -w' -o "$1/" ./buf/... ./protoc/...
