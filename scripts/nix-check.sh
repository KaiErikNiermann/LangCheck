#!/usr/bin/env bash
# Test the flake as a user would use it: its checks, a build of the default
# package, and `nix run` on a document with a misspelling. Needs Nix with the
# `nix-command` and `flakes` features.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

nix flake check --print-build-logs
nix build --print-build-logs --no-link
scripts/check-cli-spelling.sh nix run "$root" --
