#!/usr/bin/env bash
# Builds one program for the system of this machine, as it is given out: a file that needs
# no library but those of the system itself. Looks whether that is so, tries the program on
# the examples, and packs it into target/packed/.
# Run it as `mise run release:build -- <program>`.
set -euo pipefail

cd "$(dirname "$0")/../.."

stop() {
  echo "$1" >&2
  exit 1
}

program=${1:?say a program}
version=$(cargo pkgid --package "$program" | sed 's/.*[#@]//')

# In own stand the libraries that a program may need, as a part of the system. On Linux it
# is none: the target brings the C library along. For Windows .cargo/config.toml says the
# same of the C library, and for macOS there is no way to do so.
host=$(rustc -vV | sed -n 's/^host: //p')
target=$host
end=
case "$host" in
  x86_64-unknown-linux-*) system=linux-x64 target=x86_64-unknown-linux-musl ;;
  aarch64-unknown-linux-*) system=linux-arm64 target=aarch64-unknown-linux-musl ;;
  aarch64-apple-darwin) system=macos-arm64 ;;
  x86_64-pc-windows-msvc) system=windows-x64 end=.exe ;;
  aarch64-pc-windows-msvc) system=windows-arm64 end=.exe ;;
  *) stop "nothing is given out for $host" ;;
esac
case "$system" in
  linux-*) own='^$' ;;
  macos-*) own='^/usr/lib/libSystem\.B\.dylib$' ;;
  windows-*) own='^(kernel32|ntdll|bcryptprimitives|advapi32|userenv|ws2_32|api-ms-win-core-[a-z0-9-]+)\.dll$' ;;
esac

rustup --quiet target add "$target"
rustup --quiet component add llvm-tools
cargo build --release --locked --target "$target" --package "$program"
built=target/$target/release/$program$end

reader=$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-readobj$end
read=$("$reader" --needed-libs "$built")
grep -q '^NeededLibraries \[' <<<"$read" || stop "it cannot be told what $built needs: $read"
needed=$(sed -n '/^NeededLibraries \[/,/^\]/s/^  //p' <<<"$read")
echo "$built needs: ${needed:-nothing}"
if grep -ivE "$own" <<<"$needed"; then
  stop "$built needs a library that a system may not have"
fi

told=$("$built" --version)
[[ "$told" == "$program $version" ]] || stop "$built says that it is $told"
# The code of the examples has to come out the same on every system. What the other program
# writes is held against the right document by its tests: here it only has to do its work.
case "$program" in
  openapi-mcp-rust)
    for settings in generator/examples/*/rust/openapi-mcp-rust.toml; do
      "$built" check --settings "$settings"
    done
    ;;
  smithy-openapi-marks)
    carried=generator/marks/tests/carried
    "$built" --model $carried/model.json --openapi $carried/openapi.json \
      --service "$(sed -nE 's/^ *"service": "([^"]+)".*/\1/p' $carried/smithy-build.json)" \
      --constant 'example.library#code=code' \
      --output target/carried.json
    ;;
  *) stop "nothing tries $program" ;;
esac

packed=target/packed
rm -rf "$packed"
mkdir -p "$packed/$system"
cp "$built" LICENSE "$packed/$system"
name=$program-v$version-$system
if [[ -n "$end" ]]; then
  # The tar of Windows writes zip too, that of Git does not.
  (cd "$packed/$system" && "$SYSTEMROOT/System32/tar.exe" -a -cf "../$name.zip" "$program$end" LICENSE)
else
  # Without this the tar of macOS adds files of its own.
  COPYFILE_DISABLE=1 tar -czf "$packed/$name.tar.gz" -C "$packed/$system" "$program" LICENSE
fi
rm -r "${packed:?}/$system"
ls -l "$packed"
