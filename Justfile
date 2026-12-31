set shell := ["bash", "-eu", "-o", "pipefail", "-c"]

# List recipes
default:
    @just --list

# --- Development setup ---

# Install lefthook hooks and prepare dev environment
dev:
    lefthook install
    @echo "Development environment ready!"

# --- Rust ---

# Build rust-core (debug)
build-rust:
    cd rust-core && cargo build

# Build rust-core (release) — the binary `install-local` wires VS Code to
build-rust-release:
    cd rust-core && cargo build --release

# Run rust tests
test-rust:
    cd rust-core && cargo test

# Run the tests of the match_str! macro, a crate `cargo test` in rust-core leaves out
test-match-str:
    cd rust-core/lang-check-str-match && cargo test

# Check formatting and clippy of the match_str! macro
lint-match-str:
    cd rust-core/lang-check-str-match && cargo fmt --check && cargo clippy --all-targets -- -D warnings

# Run clippy
clippy:
    cd rust-core && cargo clippy -- -D warnings

# Check rust formatting
fmt-check:
    cd rust-core && cargo fmt --check

# Fix rust formatting
fmt:
    cd rust-core && cargo fmt

# Run cargo deny (advisories, licenses, bans)
deny:
    cd rust-core && cargo deny check

# Run Miri (UB / aliasing checker) over the FFI-free unsafe paths. The full
# suite can't run under Miri — tree-sitter grammars are C and extism/wasmtime
# are native — so this targets the hand-rolled byte manipulation (extract_text's
# `as_bytes_mut` blanking, the prose merge/skip utils, and the offset tables).
# Requires the nightly toolchain with the `miri` component.
miri:
    cd rust-core && cargo +nightly miri test --lib -- \
        extract_text 'prose::shared::tests' to_byte

# Run all rust checks
check-rust: fmt-check clippy lint-match-str test-rust test-match-str deny

# --- TypeScript ---

# Install extension dependencies
install-ts:
    cd extension && pnpm install --frozen-lockfile

# Build extension
build-ts: install-ts
    cd extension && pnpm run build

# Build the browser extension into web/dist (its prepare step generates the
# client's protobuf bindings, so the client's dependencies come first)
build-web: install-ts
    cd web && pnpm install --frozen-lockfile && pnpm run build

# Type check extension
typecheck-ts: install-ts
    cd extension && pnpm run typecheck

# Lint extension
lint-ts: install-ts
    cd extension && pnpm run lint

# Fix lint issues
lint-ts-fix: install-ts
    cd extension && pnpm run lint -- --fix

# Check l10n key completeness
check-l10n:
    ./scripts/check-l10n-keys.sh

# The threshold that fails it is in each package's .jscpd.json.
#
# Copy-paste check over the extension and the browser extension
lint-dup-ts: install-ts
    cd extension && pnpm run lint:dup
    cd web && pnpm install --frozen-lockfile && pnpm run lint:dup

# Type check, lint and unit-test the browser extension
check-web: install-ts
    cd web && pnpm install --frozen-lockfile && pnpm run typecheck && pnpm run lint && pnpm run test

# Run all TypeScript checks
check-ts: typecheck-ts lint-ts lint-dup-ts build-ts check-l10n check-web

# Bombadil types, clicks, fixes and undoes at random in two real VS Code
# windows, one per check trigger, and stops at the first broken invariant
# (extension/bombadil/editor.spec.ts lists them). Run before a release; it is
# not part of `check` or CI. A failure names its log under
# extension/.vscode-test/explore-logs/.
#
# Random user behaviour against real VS Code windows, for SECONDS each, side by side
explore-vscode seconds="600": build-rust-release build-ts
    cd extension && pnpm --dir bombadil install --ignore-workspace --frozen-lockfile && pnpm exec tsc --noEmit -p bombadil
    cd extension && EXPLORE_SECONDS={{ quote(seconds) }} node scripts/virtual-display.mjs pnpm exec playwright test --config bombadil/playwright.config.ts

# --- Docs ---

# Create docs/.venv if missing and install requirements into it. The venv is
# gitignored, so a fresh clone has none — every docs recipe depends on this.
docs-venv:
    #!/usr/bin/env bash
    set -euo pipefail
    cd docs
    if [ ! -x .venv/bin/python ]; then
      python3 -m venv .venv
      .venv/bin/python -m pip install -q --upgrade pip
    fi
    .venv/bin/python -m pip install -q -r requirements.txt

# Build docs locally, from scratch: a broken link or anchor fails, also in a page that did not change
docs: docs-venv
    cd docs && .venv/bin/sphinx-build -E -a -n -W --keep-going -b html . _build/html

# Serve docs locally with live reload
docs-serve: docs-venv
    cd docs && .venv/bin/python -m pip install -q sphinx-autobuild && .venv/bin/sphinx-autobuild . _build/html

# Extract translatable strings from docs into .pot files
docs-gettext: docs-venv
    cd docs && .venv/bin/sphinx-build -b gettext . _build/gettext

# Update .po files for all doc languages from .pot files
docs-intl-update: docs-gettext
    cd docs && .venv/bin/sphinx-intl update -p _build/gettext -l de -l fr -l es -l ja

# Rebuild the vendored ninja-keys bundle behind the docs command palette from a
# local checkout of https://github.com/KaiErikNiermann/ninja-keys. The bundle is
# committed, so the docs build needs no Node toolchain.
docs-palette-bundle checkout="~/Projects/web-tooling/ninja-keys":
    #!/usr/bin/env bash
    set -euo pipefail
    src=$(eval echo {{checkout}})
    if [ ! -f "$src/package.json" ]; then
      echo "No ninja-keys checkout at $src — pass one: just docs-palette-bundle /path/to/ninja-keys"
      exit 1
    fi
    (cd "$src" && npm install --silent && npm run bundle)
    version=$(python3 -c "import json; print(json.load(open('$src/package.json'))['version'])")
    rev=$(git -C "$src" rev-parse --short HEAD)
    {
      printf '/*! ninja-keys %s (MIT) — https://github.com/KaiErikNiermann/ninja-keys @ %s\n' "$version" "$rev"
      printf ' * Vendored build output. Regenerate with `just docs-palette-bundle`; do not edit. */\n'
      cat "$src/dist/ninja-keys.bundled.js"
    } > docs/_static/vendor/ninja-keys.bundled.js
    echo "Vendored ninja-keys $version ($rev)"

# Build docs for a specific language (e.g. just docs-lang fr)
docs-lang lang: docs-venv
    cd docs && .venv/bin/sphinx-build -b html -D language={{lang}} . _build/html/{{lang}}

# --- Local install ---

# Build the latest local core and both clients, and install them for live
# testing: the VS Code extension (install-local-vscode) and the browser
# extension with its native host (install-local-web).
install-local: install-local-vscode install-local-web

# Build the latest local core + extension and install into VS Code (or VSCodium,
# whichever CLI is on PATH — override with EDITOR_CLI=codium) for live testing.
# Unlike dev-mode (F5), this installs a real production extension, so it must be
# pointed at the locally-built core via `languageCheck.core.binaryPath`
# — otherwise it downloads the latest *released* binary instead of your build.
install-local-vscode: build-rust-release build-ts
    #!/usr/bin/env bash
    set -euo pipefail
    bin="$(pwd)/rust-core/target/release/language-check-server"
    editor="${EDITOR_CLI:-}"
    if [ -z "$editor" ]; then
      for candidate in code codium code-oss vscodium; do
        if command -v "$candidate" >/dev/null 2>&1; then editor="$candidate"; break; fi
      done
    fi
    if [ -z "$editor" ]; then
      echo "No editor CLI found (tried code, codium, code-oss, vscodium)." >&2
      echo "Set EDITOR_CLI to the command for your editor and re-run." >&2
      exit 1
    fi
    cd extension
    npx @vscode/vsce package --no-dependencies
    vsix=$(ls -t *.vsix | head -1)
    "$editor" --install-extension "$vsix" --force
    echo
    echo "Installed $vsix into $editor"
    echo
    echo "┌─ Live local testing ────────────────────────────────────────────────"
    echo "│ This is a PRODUCTION install. To run it against the core you just"
    echo "│ built (instead of the latest released binary), set in your"
    echo "│ editor's user settings.json:"
    echo "│"
    echo "│   \"languageCheck.core.binaryPath\": \"$bin\""
    echo "│"
    echo "│ Then run 'Developer: Reload Window'. Re-run 'just install-local'"
    echo "│ after any frontend or backend change to refresh the live build."
    echo "└─────────────────────────────────────────────────────────────────────"

# Build the browser extension (web/dist) against the latest local core, and
# register the release native host with Firefox (and Chrome when
# CHROME_EXTENSION_ID is set). A browser cannot install a temporary add-on
# from the command line: reload it from about:debugging (or
# chrome://extensions) afterwards.
install-local-web: build-rust-release build-web
    #!/usr/bin/env bash
    set -euo pipefail
    host="$(pwd)/rust-core/target/release/language-check-native-host"
    "$host" install --browser firefox
    if [ -n "${CHROME_EXTENSION_ID:-}" ]; then
      "$host" install --browser chrome --chrome-extension-id "$CHROME_EXTENSION_ID"
    fi
    "$host" doctor || true
    echo
    echo "┌─ Browser extension ─────────────────────────────────────────────────"
    echo "│ Built $(pwd)/web/dist"
    echo "│ Firefox: about:debugging → This Firefox → Reload (first time: Load"
    echo "│   Temporary Add-on → web/dist/manifest.json)."
    echo "│ Chrome: chrome://extensions → reload (first time: Load unpacked →"
    echo "│   web/dist), then re-run with CHROME_EXTENSION_ID=<its id>."
    echo "└─────────────────────────────────────────────────────────────────────"

# The dev build reloads itself in your own browser after each build, with no
# Reload click. Load web/dist-dev once (Firefox: about:debugging → Load
# Temporary Add-on → web/dist-dev/manifest.json; Chrome: Load unpacked, with
# developer mode on, then register the host for its id with
# CHROME_EXTENSION_ID). Runs until stopped.
# Build the web extension into web/dist-dev, rebuilding and reloading on save
dev-web: build-rust-release install-ts
    #!/usr/bin/env bash
    set -euo pipefail
    host="$(pwd)/rust-core/target/release/language-check-native-host"
    "$host" install --browser firefox
    if [ -n "${CHROME_EXTENSION_ID:-}" ]; then
      "$host" install --browser chrome --chrome-extension-id "$CHROME_EXTENSION_ID"
    fi
    cd web && pnpm install --frozen-lockfile && pnpm run dev

# --- Lua ---

# Check Lua formatting with stylua
fmt-lua-check:
    stylua --check editors/nvim/ .github/nvim-lsp-test.lua

# Fix Lua formatting with stylua
fmt-lua:
    stylua editors/nvim/ .github/nvim-lsp-test.lua

# Lint Lua with luacheck
lint-lua:
    luacheck editors/nvim/ .github/nvim-lsp-test.lua

# Run all Lua checks
check-lua: fmt-lua-check lint-lua

# --- WASM Plugins ---

# Build WASM plugins (requires TinyGo)
build-wasm:
    cd plugins/wordiness-check && make build

# Run WASM plugin tests (Go unit tests + Rust integration)
test-wasm:
    cd plugins/wordiness-check && go test -v ./...
    cd rust-core && cargo test --test wasm_plugin

# --- Tree-sitter parsers ---

# Standalone parse binary for one grammar (typst or tree-sitter-typst) in rust-core/target/ts-parse/; prints its path
build-ts-parser name:
    @./scripts/ts-parse/build.sh {{name}}

# Build every grammar as a standalone parse binary
build-ts-parsers:
    @./scripts/ts-parse/build.sh --all

# List the grammars build-ts-parser accepts
list-ts-parsers:
    @./scripts/ts-parse/build.sh --list

# --- Pattern lint ---

# Reuse + convention patterns (.semgrep/). Advisory: not part of `check` while the count comes down.
lint-patterns *TARGETS:
    ./scripts/lint-patterns.sh {{TARGETS}}

# Pattern lint without the registry round-trip (offline, local rules only)
lint-patterns-local:
    PATTERNS_NO_REGISTRY=1 ./scripts/lint-patterns.sh

# --- Inflection audit ---

# Judge the generated inflections against UniMorph and SCOWL (needs hunspell; downloads pinned data)
inflection-audit *args:
    PYTHONPATH=scripts python3 -m inflection_audit {{args}}

# Lint, type-check and test the audit tool itself
check-inflection-audit:
    uvx ruff@0.15.22 check scripts/inflection_audit
    uvx ruff@0.15.22 format --check scripts/inflection_audit
    uvx pyright@1.1.408 -p scripts/inflection_audit/pyrightconfig.json
    uvx radon@6.0.1 cc --min C scripts/inflection_audit | (! grep .)
    PYTHONPATH=scripts python3 -m unittest discover -s scripts/inflection_audit -t scripts

# --- Nix ---

# Flake checks, build and a spelling run of the built CLI, as the Nix workflow does (needs Nix)
check-nix:
    ./scripts/nix-check.sh

# --- Combined ---

# Run all checks (rust + TypeScript + Lua)
check: check-rust check-ts check-lua

# Clean build artifacts
clean:
    cd rust-core && cargo clean
    rm -rf extension/out extension/node_modules
    rm -rf docs/_build
    cd plugins/wordiness-check && make clean

# --- Backlog board ---
#
# Tasks live in backlog/ (gitignored: local planning, not shared). The board is a fork of Backlog.md
# that adds a Graph view; it serves this project on port 6437 so it can run beside other projects'
# boards on the default 6420.

# Checkout of the Backlog.md fork that adds a Graph view to the web board (override: BACKLOG_BOARD_DIR)
board_dir := env("BACKLOG_BOARD_DIR", home_directory() / "Projects/ext-projects/Backlog.md")

# Build the board fork (needs bun 1.4.4); run again after pulling or editing the fork
board-build:
    cd {{ board_dir }} && bun install --frozen-lockfile --ignore-scripts && bun scripts/build.ts

# Open this project's Backlog board (LAN host + printed ?token= URL; `just board 6437 127.0.0.1` stays local)
board port="6437" host=env("BACKLOG_BOARD_HOST", ""):
    #!/usr/bin/env bash
    set -euo pipefail
    # On a non-loopback address the server refuses every request without a session token: open the
    # `?token=` URL it prints once per browser (it sets a cookie), or send `Authorization: Bearer
    # <token>`. The token is random per start; BACKLOG_BROWSER_TOKEN (16+ characters) keeps it across
    # restarts. Anyone who holds it can edit tasks, so treat the URL as a password.
    test -x {{ board_dir }}/dist/backlog || { echo "no build in {{ board_dir }}: run just board-build (or set BACKLOG_BOARD_DIR)" >&2; exit 1; }
    test -f backlog/config.yml || { echo "no backlog/ here: run {{ board_dir }}/dist/backlog init" >&2; exit 1; }
    host={{ quote(host) }}
    if [ -z "$host" ]; then
        # The source address of the default route, i.e. this machine's LAN address.
        host=$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "src") { print $(i + 1); exit }}' || true)
        host=${host:-127.0.0.1}
    fi
    echo "board on http://$host:{{ port }} (open the ?token= URL printed below unless the host is 127.0.0.1)" >&2
    exec {{ board_dir }}/dist/backlog browser --port {{ port }} --host "$host" --no-open

# --- Versioning & Release ---

# Show current version
version:
    @grep '^version' rust-core/Cargo.toml | head -1 | sed 's/version = "\(.*\)"/\1/'

# Bump version, sync, commit, tag and push; the workflow creates the GitHub release
release bump="patch":
    #!/usr/bin/env bash
    set -euo pipefail
    current=$(grep '^version' rust-core/Cargo.toml | head -1 | sed 's/version = "\(.*\)"/\1/')
    IFS='.' read -r major minor patch <<< "$current"
    case "{{bump}}" in
        major) major=$((major + 1)); minor=0; patch=0 ;;
        minor) minor=$((minor + 1)); patch=0 ;;
        patch) patch=$((patch + 1)) ;;
        *) echo "Invalid bump type: {{bump}} (use major, minor, or patch)"; exit 1 ;;
    esac
    version="$major.$minor.$patch"
    just _release "$version"

# Release with an explicit version
release-version version:
    @just _release "{{version}}"

# Re-tag HEAD and re-trigger the release workflow for an existing version
rerun version:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(just _normalize-version "{{version}}")
    git push
    git tag -d "v$version" 2>/dev/null || true
    git push --delete origin "v$version" 2>/dev/null || true
    git tag "v$version"
    git push origin "v$version"
    echo "Re-triggered release workflow for v$version"

# Delete and recreate the GitHub release + retag HEAD
rerelease version:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(just _normalize-version "{{version}}")
    gh release delete "v$version" -y 2>/dev/null || true
    just rerun "$version"

# Internal: sync versions across all files, commit, tag, push
_release version:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(just _normalize-version "{{version}}")
    just _sync-versions "$version"
    (cd rust-core && cargo check 2>/dev/null)  # regenerate Cargo.lock
    git add rust-core/Cargo.toml extension/package.json extension/src/generated/meta.ts docs/conf.py
    git add -f rust-core/Cargo.lock 2>/dev/null || true
    git commit -m "chore(release): v$version"
    git push
    git tag "v$version"
    git push origin "v$version"
    # The workflow makes the GitHub release, once its files are uploaded: the
    # extension downloads its core from the latest one, so a release that is
    # public before it has any breaks every new install until the build ends.
    echo "Release v$version tagged — GitHub Actions will build, publish to crates.io, VS Code Marketplace, Open VSX, and Homebrew"

# Internal: update version in all project files
_sync-versions version:
    #!/usr/bin/env bash
    set -euo pipefail
    version="{{version}}"
    # rust-core/Cargo.toml
    sed -i "0,/^version = .*/s//version = \"$version\"/" rust-core/Cargo.toml
    # extension/package.json
    (cd extension && npm version "$version" --no-git-tag-version --allow-same-version)
    # extension/src/generated/meta.ts carries the version too
    (cd extension && pnpm run gen:meta)
    # docs/conf.py
    sed -i "s/^release = .*/release = \"$version\"/" docs/conf.py
    echo "Synced all versions to v$version"

# Internal: strip an optional leading 'v' and validate X.Y.Z (prints normalized)
_normalize-version version:
    #!/usr/bin/env bash
    set -euo pipefail
    v="{{version}}"
    v="${v#v}"  # tolerate a v-prefixed arg without producing a 'vv' tag
    if [[ ! "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
        echo "error: invalid version '{{version}}' — expected X.Y.Z (a leading 'v' is allowed)" >&2
        exit 1
    fi
    printf '%s' "$v"

# --- Publishing (dry-run) ---

# Dry-run publish of the match_str! macro crate
publish-macro-dry:
    cd rust-core/lang-check-str-match && cargo publish --dry-run

# Publish the match_str! macro crate; needed before a release that uses a new version of it
publish-macro: test-match-str
    cd rust-core/lang-check-str-match && cargo publish

# Dry-run crate publish
publish-crate-dry:
    #!/usr/bin/env bash
    set -euo pipefail
    cd rust-core
    mkdir -p proto && cp ../proto/checker.proto proto/
    cargo publish --dry-run --allow-dirty
    rm -rf proto

# Publish crate to crates.io
publish-crate:
    #!/usr/bin/env bash
    set -euo pipefail
    cd rust-core
    mkdir -p proto && cp ../proto/checker.proto proto/
    cargo publish --allow-dirty
    rm -rf proto

# Dry-run VSIX packaging (lists files)
publish-vsix-dry:
    cd extension && npx @vscode/vsce ls --no-dependencies

# Build, package, and publish VSIX to the VS Code Marketplace and Open VSX.
# Open VSX is what VSCodium and other non-Microsoft builds read; it needs
# OVSX_PAT and a one-time `npx ovsx create-namespace KaiErikNiermann -p $OVSX_PAT`.
publish-vsix: build-ts
    #!/usr/bin/env bash
    set -euo pipefail
    cd extension
    npx @vscode/vsce package --no-dependencies
    vsix=$(ls -t *.vsix | head -1)
    npx @vscode/vsce publish --packagePath "$vsix"
    if [ -n "${OVSX_PAT:-}" ]; then
      npx ovsx publish "$vsix" -p "$OVSX_PAT"
    else
      echo "OVSX_PAT unset — skipping Open VSX; VSCodium users will not see this version." >&2
    fi

# Run all dry-run checks for publishing
release-dry: publish-crate-dry publish-vsix-dry
    @echo "All publish dry-runs passed"

# Wait for the release workflow to finish
wait-release:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "Waiting for Release workflow..."
    run_id=$(gh run list --workflow "Release" --limit 1 --json databaseId -q '.[0].databaseId')
    gh run watch "$run_id" --exit-status && \
        echo "Release workflow succeeded" || \
        { echo "Release workflow failed"; exit 1; }
