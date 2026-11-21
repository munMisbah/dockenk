#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo 'Usage: package.sh --binary PATH --output DIR' >&2
  exit 2
}

binary=
output=
while (($#)); do
  case "$1" in
    --binary) (($# >= 2)) || usage; binary=$2; shift 2 ;;
    --output) (($# >= 2)) || usage; output=$2; shift 2 ;;
    *) usage ;;
  esac
done
[[ -n $binary && -n $output ]] || usage

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
semver='^donk ((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-((0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)(\.(0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*))*))?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?)$'
version_output=$("$binary" --version)
if [[ ! $version_output =~ $semver ]]; then
  echo "Invalid donk version output" >&2
  exit 1
fi
version=${BASH_REMATCH[1]}

mkdir -p -- "$output"
stage=$(mktemp -d -- "$output/.donk-package.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
bundle=$stage/donk-linux-x86_64
mkdir -p -- "$bundle"
install -m 755 -- "$binary" "$bundle/donk"
install -m 755 -- "$repo/scripts/install.sh" "$bundle/install.sh"
printf '%s\n' "$version" > "$bundle/VERSION"
chmod 644 "$bundle/VERSION"
install -m 644 -- "$repo/config.toml.example" "$bundle/config.toml.example"
tar --owner=0 --group=0 --numeric-owner -czf "$stage/donk-linux-x86_64.tar.gz" -C "$stage" donk-linux-x86_64
(cd "$stage" && sha256sum donk-linux-x86_64.tar.gz > donk-linux-x86_64.tar.gz.sha256)
# Do not leave an old checksum claiming to describe a newly replaced archive.
rm -f -- "$output/donk-linux-x86_64.tar.gz.sha256"
mv -f -- "$stage/donk-linux-x86_64.tar.gz" "$output/donk-linux-x86_64.tar.gz"
mv -f -- "$stage/donk-linux-x86_64.tar.gz.sha256" "$output/donk-linux-x86_64.tar.gz.sha256"
printf 'Paket dan checksum tersedia di %q\n' "$output"
