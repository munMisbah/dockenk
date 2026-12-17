#!/usr/bin/env bash
# Lints every GitHub Actions workflow with a pinned, checksum-verified actionlint.
set -euo pipefail

VERSION=1.7.12
SHA256=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

curl -fsSL -o "$stage/actionlint.tgz" \
    "https://github.com/rhysd/actionlint/releases/download/v${VERSION}/actionlint_${VERSION}_linux_amd64.tar.gz"
printf '%s  %s\n' "$SHA256" "$stage/actionlint.tgz" | sha256sum --check --status -
tar -xzf "$stage/actionlint.tgz" -C "$stage" actionlint

cd "$repo"
"$stage/actionlint" -color .github/workflows/*.yml
printf 'PASS workflow lint (actionlint %s)\n' "$VERSION"
