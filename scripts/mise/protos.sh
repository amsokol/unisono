#!/usr/bin/env bash
# Puts the protos of others that ours import into .cache/proto, where buf finds them. mise brings
# them: buf itself never asks the Buf Schema Registry.
# Run it as `mise run protos`.
set -euo pipefail

cd "$(dirname "$0")/../.."

out=.cache/proto
rm -rf "$out"
mkdir -p "$out/buf/validate"
# Only the .proto files: the archive carries other files too.
cp "$(mise where http:protovalidate)"/proto/protovalidate/buf/validate/*.proto "$out/buf/validate/"
