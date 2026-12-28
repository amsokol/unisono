#!/usr/bin/env bash
# Makes a version ready: its number in Cargo.toml, and its part of the changelog, which is built
# from the records of changes. The commit, the push and the tag are not made here.
# Run it as `mise run release -- [<version>]`. Without a version the last one is raised by the
# kinds of the changes.
set -euo pipefail

cd "$(dirname "$0")/../.."

stop() {
  echo "$1" >&2
  exit 1
}

[[ -z "$(git status --porcelain)" ]] || stop 'the working tree has changes: commit them first'
last=$(changie latest --remove-prefix)
version=${1:-$(changie next auto)}
version=${version#v}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || stop "\"$version\" is no version: it has three numbers, such as 0.1.0"
newest=$(printf '%s\n' "$last" "$version" | sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1)
[[ "$version" != "$last" && "$version" == "$newest" ]] || stop "$last is there already: $version is not above it"

changie batch "$version" --allow-no-changes=false
sed -i.old "s/^version = \".*\"\$/version = \"$version\"/" Cargo.toml
rm Cargo.toml.old
cargo update --quiet --workspace --offline
mise run changelog

cat <<EOF

$version is ready to be committed. When the commit is on main and its checks are green, rehearse:
  gh workflow run release.yml
Then the tag makes the release:
  git tag -m "unisono $version" v$version && git push origin v$version
EOF
