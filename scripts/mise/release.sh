#!/usr/bin/env bash
# Makes a version of one program ready: its number, and its part of the changelog, which
# is built from the records of changes. The commit, the push and the tag are not made here.
# Run it as `mise run release -- <changelog> [<version>]`, such as `rust 0.1.0`. Without a
# version the last one is raised by the kinds of the changes; the first one has to be said.
set -euo pipefail

cd "$(dirname "$0")/../.."

stop() {
  echo "$1" >&2
  exit 1
}

key=${1:-}
manifest=generator/$key/Cargo.toml
if [[ -z "$key" || ! -f "$manifest" ]] || ! grep -qx "    key: $key" .changie.yaml; then
  stop 'say which program: mise run release -- <changelog> [<version>]'
fi
[[ -z "$(git status --porcelain)" ]] || stop 'the working tree has changes: commit them first'

# All is looked at before the first file is changed.
program=$(sed -n 's/^name = "\(.*\)"$/\1/p' "$manifest")
last=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$manifest")
version=${2:-}
if [[ -z "$version" ]]; then
  [[ "$last" != 0.0.0 ]] || stop "say the first version of $program: mise run release -- $key 0.1.0"
  version=$(changie next auto --project "$key")
  version=${version#"$key"}
  version=${version#v}
fi
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || stop "\"$version\" is no version: it has three numbers, such as 0.1.0"
newest=$(printf '%s\n' "$last" "$version" | sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1)
[[ "$version" != "$last" && "$version" == "$newest" ]] || stop "$program is at $last already: $version is not above it"

changie batch "$version" --project "$key" --allow-no-changes=false
sed -i.old "s/^version = \".*\"\$/version = \"$version\"/" "$manifest"
rm "$manifest.old"
cargo update --quiet --workspace --offline
# The README says which version to install.
sed -i.old "/version_prefix = \"$program-v\"/{n;s/\".*\"/\"$version\"/;}" generator/README.md
rm generator/README.md.old
mise run changelog

echo
grep -q "version_prefix = \"$program-v\"" generator/README.md || echo "generator/README.md does not say yet how to install $program: write it."
cat <<EOF
$program $version is ready to be committed. When the commit is on main, rehearse the release:
  gh workflow run release.yml --field program=$program
When that is green, the tag makes the release:
  git tag -m "$program $version" $program-v$version && git push origin $program-v$version
EOF
