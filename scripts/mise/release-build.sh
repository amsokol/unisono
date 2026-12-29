#!/usr/bin/env bash
# Builds what a release gives out, an archive for each system in target/release-files/:
#   bin/    our plugins of protoc and buf
#   proto/  the options of the framework, which the contracts of an application import
#   skills/  what the agents of an application read before they write with the framework
#   licenses/  those of Go and of the modules that are in the plugins
# Go builds for every system on one machine. It has to be Linux, whose tar writes the same archive
# each time. The archive for it is unpacked and tried.
# Run it as `mise run release:build`.
set -euo pipefail

cd "$(dirname "$0")/../.."

stop() {
  echo "$1" >&2
  exit 1
}

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
[[ -n "$version" ]] || stop 'Cargo.toml says no version'
tag=$(git tag --points-at HEAD 'v[0-9]*')
[[ -z "$tag" || "$tag" == "v$version" ]] || stop "the tag says $tag, and Cargo.toml $version"

out=target/release-files
rm -rf "$out"
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

licenses() {
  local folder=$1 modules module from
  mkdir -p "$folder/licenses/go"
  cp "$(go env GOROOT)/LICENSE" "$folder/licenses/go/"
  modules=$(go version -m "$folder/bin" | awk '$1 == "dep" { print $2 }' | sort -u)
  # shellcheck disable=SC2086 # The names of modules hold no spaces.
  go list -m -f '{{.Path}} {{.Dir}}' $modules | while read -r module from; do
    mkdir -p "$folder/licenses/$module"
    find "$from" -maxdepth 1 -type f \( -iname 'licen[sc]e*' -o -iname 'notice*' -o -iname 'copying*' -o -iname 'patents*' \) \
      -exec cp {} "$folder/licenses/$module/" \;
    [[ -n "$(ls "$folder/licenses/$module")" ]] || stop "$module has no license"
  done
}

pack() {
  local system=$1 folder=$work/$1
  mkdir -p "$folder"
  GOOS=$2 GOARCH=$3 bash scripts/mise/release-programs.sh "$folder/bin"
  cp -R proto LICENSE "$folder"
  bash scripts/mise/release-skills.sh "$folder/skills" "$version"
  licenses "$folder"
  tar --create --directory="$folder" --sort=name --owner=0 --group=0 --numeric-owner --mode=u+rwX,go+rX,go-w \
    --mtime="@$(git log -1 --format=%ct)" bin licenses proto skills LICENSE |
    gzip --no-name --best >"$out/unisono-v$version-$system.tar.gz"
}
packing=()
pack linux-x64 linux amd64 & packing+=($!)
pack linux-arm64 linux arm64 & packing+=($!)
pack macos-arm64 darwin arm64 & packing+=($!)
pack windows-x64 windows amd64 & packing+=($!)
pack windows-arm64 windows arm64 & packing+=($!)
for one in "${packing[@]}"; do
  wait "$one"
done
(cd "$out" && sha256sum -- *.tar.gz >SHA256SUMS)

case "$(uname -m)" in
  x86_64) here=linux-x64 ;;
  aarch64) here=linux-arm64 ;;
  *) stop "nothing is given out for $(uname -m)" ;;
esac
bash scripts/mise/release-try.sh "$out/unisono-v$version-$here.tar.gz"
ls -l "$out"
