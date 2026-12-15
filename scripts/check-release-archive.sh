#!/usr/bin/env bash
# Check one release archive the way a user gets it: it unpacks, holds exactly the expected files in one folder, and its
# `seat` is a non-empty executable for the target's operating system and CPU. With --run it also starts that `seat`
# (only where the runner can execute the target) and checks the version it reports against Cargo.toml.
#
#   scripts/check-release-archive.sh <archive> <target> [--run]
#
# The release workflow runs it on every archive it builds, in releases and in the preflight alike.
set -euo pipefail

archive="${1:?usage: check-release-archive.sh <archive> <target> [--run]}"
target="${2:?usage: check-release-archive.sh <archive> <target> [--run]}"
run="${3:-}"

fail() {
  echo "check-release-archive: $archive: $*" >&2
  exit 1
}

[ -s "$archive" ] || fail "missing or empty"

exe=seat
case "$target" in *windows*) exe=seat.exe ;; esac
base="$(basename "$archive")"
case "$base" in
  *.tar.gz) name="${base%.tar.gz}" ;;
  *.zip) name="${base%.zip}" ;;
  *) fail "neither .tar.gz nor .zip" ;;
esac
case "$target" in
  *windows*) [ "${base%.zip}" != "$base" ] || fail "a Windows archive must be .zip" ;;
  *) [ "${base%.tar.gz}" != "$base" ] || fail "a non-Windows archive must be .tar.gz" ;;
esac

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
case "$base" in
  *.zip) 7z x -o"$tmp" "$archive" > /dev/null || fail "does not unpack" ;;
  *) tar xzf "$archive" -C "$tmp" || fail "does not unpack" ;;
esac

expected="$(printf '%s\n' "$name/CHANGELOG.md" "$name/LICENSE" "$name/README.md" "$name/config.example.toml" "$name/$exe" | LC_ALL=C sort)"
actual="$(cd "$tmp" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)"
[ "$actual" = "$expected" ] || fail "holds
$actual
expected
$expected"
for f in $expected; do
  [ -s "$tmp/$f" ] || fail "$f is empty"
done

bin="$tmp/$name/$exe"
hex() { od -An -tx1 -j "$1" -N "$2" "$bin" | tr -d ' \n'; }
case "$target" in
  x86_64-unknown-linux-*) want=elf:3e00 ;;
  aarch64-unknown-linux-*) want=elf:b700 ;;
  x86_64-apple-darwin) want=macho:07000001 ;;
  aarch64-apple-darwin) want=macho:0c000001 ;;
  x86_64-pc-windows-*) want=pe:6486 ;;
  aarch64-pc-windows-*) want=pe:64aa ;;
  *) fail "no architecture check for $target" ;;
esac
case "$want" in
  elf:*) [ "$(hex 0 4)" = 7f454c46 ] || fail "$exe is not an ELF file"; got="elf:$(hex 18 2)" ;;
  macho:*) [ "$(hex 0 4)" = cffaedfe ] || fail "$exe is not a 64-bit Mach-O file"; got="macho:$(hex 4 4)" ;;
  pe:*)
    [ "$(hex 0 2)" = 4d5a ] || fail "$exe is not a Windows executable"
    h="$(hex 60 4)"
    pe=$((16#${h:6:2}${h:4:2}${h:2:2}${h:0:2}))
    [ "$(hex "$pe" 4)" = 50450000 ] || fail "$exe has no PE header"
    got="pe:$(hex $((pe + 4)) 2)"
    ;;
esac
[ "$got" = "$want" ] || fail "$exe is $got, $target needs $want"

size=$(wc -c < "$bin" | tr -d ' ')
echo "ok: $base holds $exe for $target ($size bytes)"

if [ "$run" = --run ]; then
  version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
  out="$("$bin" --version)" || fail "$exe --version failed"
  [ "$out" = "seat $version" ] || fail "$exe --version said '$out', Cargo.toml says $version"
  echo "ok: $exe --version: $out"
fi
