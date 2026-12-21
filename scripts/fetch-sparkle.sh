#!/bin/sh
# Fetches the pinned Sparkle release into target/sparkle/<version>/ (once) and
# prints that folder. The archive must match the SHA256 below, which is the
# digest GitHub recorded when Sparkle's release bot uploaded it.
set -eu
cd "$(dirname "$0")/.."
version=2.11.0
sha256=34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e
dir="$PWD/target/sparkle/$version"
if [ ! -d "$dir/Sparkle.framework" ]; then
  work=$(mktemp -d "${TMPDIR:-/tmp}/sparkle.XXXXXX")
  trap 'rm -rf "$work"' EXIT
  curl -sSfL -o "$work/sparkle.tar.xz" \
    "https://github.com/sparkle-project/Sparkle/releases/download/$version/Sparkle-$version.tar.xz"
  echo "$sha256  $work/sparkle.tar.xz" | shasum -a 256 -c - >/dev/null
  mkdir "$work/x"
  tar -xJf "$work/sparkle.tar.xz" -C "$work/x"
  rm -rf "$dir"
  mkdir -p "$(dirname "$dir")"
  mv "$work/x" "$dir"
fi
echo "$dir"
