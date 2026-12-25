# Contributing to Language Check

Thanks for your interest in contributing! This guide covers the development workflow, code standards, and how to submit changes.

## Getting Started

1. Fork and clone the repository
2. Install prerequisites:
   - Rust 1.97 or later
   - Node.js 22.12 or later, and pnpm
   - Protobuf compiler (`protoc`)
   - [Lefthook](https://github.com/evilmartians/lefthook) for git hooks: `lefthook install`
3. Build both components:
   ```sh
   cd rust-core && cargo build
   cd ../extension && pnpm install && pnpm run proto:gen && pnpm build
   ```

## Development Workflow

### Branching

- Create a feature branch from `main`
- Use descriptive branch names: `feat/wasm-plugins`, `fix/spelling-false-positive`, `docs/cli-reference`

### Making Changes

**Rust core** (`rust-core/`):
- Run `cargo check` frequently during development
- Add tests for new functionality — unit tests alongside the code, snapshot tests with [insta](https://insta.rs/)
- Run `cargo clippy -- -D warnings` before committing (the project uses strict clippy settings)
- Format with `cargo fmt`

**VS Code extension** (`extension/`):
- Run `pnpm build` to check for TypeScript errors
- Add tests in `src/test/` using [Vitest](https://vitest.dev/)
- Run `pnpm lint` for ESLint checks

**Protobuf changes** (`proto/`):
- Edit `proto/checker.proto`
- Regenerate Rust types: `cd rust-core && cargo build` (prost-build runs automatically)
- Regenerate TypeScript types: `cd extension && pnpm run proto:gen`

### Testing

Run the full test suite before submitting:

```sh
# Rust
cd rust-core
cargo test

# Extension
cd extension
pnpm test
```

The Lefthook pre-push hooks run `cargo test`, the type check and the linters. They do not run `pnpm test`; `just check` does.

The end-to-end suites (`pnpm run test:e2e`, `pnpm run test:ui`, `pnpm run bench:e2e`) launch real VS Code windows. On Linux they run on a virtual X display through `xvfb-run`, so nothing opens on your desktop; install Xvfb (`xorg-server-xvfb` on Arch, `xvfb` on Debian/Ubuntu) first. Set `LANGCHECK_E2E_HEADED=1` to watch the windows instead.

Before a release, also run `just explore-vscode`. It lets [Bombadil](https://github.com/antithesishq/bombadil) act at random in two real VS Code windows for ten minutes and checks what must always hold:

- The misspellings it types are marked soon after the text stops changing, the correct words are not, and the marks stay that way.
- The text changes only when the user acts, a quick fix replaces only the marked text, and undo gives that text back.
- No error is shown, and checking ends.
- At the end, each file is marked as `language-check check` reports it.

It is not part of CI. `just explore-vscode 60` is a quick look. Turn what it finds into an ordinary regression test.

### Commit Messages

Use [Conventional Commits](https://www.conventionalcommits.org/):

```
feat: add WASM plugin discovery from config directory
fix: prevent false positive on contractions in Harper
docs: document external provider JSON protocol
refactor: extract prose ranges into shared utility
test: add snapshot tests for LaTeX prose extraction
chore: update tree-sitter-markdown to 0.8.0
```

## Code Standards

### Rust

- Edition 2024, strict clippy (pedantic + nursery)
- Use `anyhow::Result` for fallible functions
- Prefix rule IDs with the engine name: `harper.`, `languagetool.`, `external.<name>.`, `wasm.<name>.`
- Keep engine implementations behind the `Engine` trait in `engines/`
- Configuration structs live in `config.rs` and derive `Serialize`/`Deserialize`

### TypeScript

- Strict mode with `exactOptionalPropertyTypes`
- Use `vscode.l10n.t()` for all user-facing strings
- Message types between the extension and its panels go in `src/ui/webviews/protocol.ts`
- Webview components use Svelte 5 with Tailwind utility classes

### General

- No unnecessary dependencies — justify new crates/packages in the PR description
- Keep functions focused; avoid over-abstraction
- Write tests for bug fixes (regression tests) and new features

### Pattern lint

`just lint-patterns` runs semgrep over the tree with the rules in `.semgrep/`, plus a small set of
upstream packs. It answers a question clippy and eslint cannot: *is this the second copy of
something we already wrote?*

```sh
just lint-patterns                  # everything, including the upstream packs (needs network)
just lint-patterns-local            # local rules only, offline
just lint-patterns rust-core/src    # a subset
```

It is **advisory** — deliberately not part of `just check` — and it needs no install: semgrep runs
through `uvx` at a pinned version.

The rules encode repo facts, not general style:

| Rule | What it protects |
|---|---|
| `use-safe-slice` | `text_util` owns char-boundary snapping — don't snap inline |
| `unchecked-engine-offset-slice` | engine byte offsets are untrusted; slicing them raw panics |
| `silent-config-load-fallback` | a rejected `.languagecheck.yaml` must not look like an absent one |
| `no-println-in-library` | stdout belongs to the JSON-RPC framing; use `tracing` |
| `use-logger-not-console` | `console.*` never reaches the output channel a user can open |
| `localize-user-facing-message` | unlocalized strings stay English for de/es/fr users |
| `use-shared-prose-skip-helpers` | `prose::shared` owns delimiter scanning |

Each rule's message states the count it found when it was written, and `.semgrep/*.yml` records
which conventions were **deliberately left out** and why. If a finding is wrong, suppress it at the
line with a reason — `// nosemgrep: rule-id — why` — rather than deleting the rule; an unreasoned
suppression is a hole, a reasoned one is a decision.

### Inflection audit

`just inflection-audit` judges the word forms the checker generates (`rust-core/src/morphology/inflection.rs`) against outside references. Run it before and after changing an inflection rule, an exception or a bundled word list. It is a measuring tool, not a gate: nothing in CI runs it, and it exits 0 whatever it finds.

- Needs `hunspell` on `PATH`, Python 3.11 or newer, and network access on the first run. The references are pinned by commit or version and checked by SHA-256, then cached in `.cache/inflection-audit/refs/`.
- Two word sets: the bundled lists, and the lower-case stems of the reference dictionaries. `--words bundled` or `--words reference` picks one.
- Each form is `attested` (a reference lists it), `rejected` (a reference knows the word, not the form) or `unknown` (no reference knows either). Rejected does not mean wrong: many are correct plurals the references lack.
- The report groups forms by rule (`+s`, `-y +ies`, ...) and then by the word's last three letters. `--endings` and `--examples` set how much is shown; the full table is in `.cache/inflection-audit/runs/`.
- It ends with the forms added and removed since the previous run. `--no-save` keeps that previous run as the baseline, so a change can be tried repeatedly against the same starting point.
- Forms are generated one word at a time, so a form that the same list already holds is still counted.
- Another language is another entry in `scripts/inflection_audit/config.py`. The rules that generate the forms are English only.
- `just check-inflection-audit` lints, type-checks and tests the tool itself (needs `uv`).

The references are downloaded, never committed:

| Reference | Pinned in `config.py` | License |
|---|---|---|
| [UniMorph English](https://github.com/unimorph/eng) | commit | [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/) |
| [SCOWL Hunspell dictionaries](https://wordlist.aspell.net/dicts/), `en_US-large` and `en_GB-large` | release | SCOWL's permissive license; the affix files are under Geoff Kuenning's BSD license. Both texts are in the README inside each downloaded zip |

## Architecture Overview

```
┌────────────────────────┐     protobuf/stdio     ┌─────────────────────┐
│   VS Code Extension    │◄──────────────────────►│    Rust Core        │
│                        │                         │                     │
│  extension.ts          │                         │  orchestrator.rs    │
│  client.ts (IPC)       │                         │  ├─ HarperEngine    │
│  api.ts (public API)   │                         │  ├─ LangToolEngine  │
│  webview/ (Svelte)     │                         │  ├─ ExternalEngine  │
│                        │                         │  └─ WasmEngine      │
└────────────────────────┘                         │                     │
                                                   │  prose/ (tree-sitter)
                                                   │  rules.rs (normalizer)
                                                   │  workspace.rs (redb)
                                                   └─────────────────────┘
```

The extension spawns the core binary as a child process. They communicate via length-prefixed Protobuf messages on stdin/stdout. The core runs checking engines, normalizes rule IDs, applies severity overrides, deduplicates results, and returns diagnostics.

## Browser extension

The browser extension in `web/` (Overleaf, Typst, Notion and Gmail) reuses the VS Code client's checking code behind a `vscode` shim and reaches the core through the `language-check-native-host` binary in `rust-core/`. Build and check it from `web/` with `pnpm run build` and `pnpm run check`, or build it and register the host with `just install-local-web`. `just check` runs its type check, linter and unit tests, and not its end-to-end tests. How the pieces fit, how to add a site and how the tests are laid out are in [docs/web/architecture.md](docs/web/architecture.md) and [docs/web/development.md](docs/web/development.md), and `web/README.md` is the short version.

## Adding a New Engine

1. Implement the `Engine` trait in `rust-core/src/engines/mod.rs`
2. Add configuration fields to `EngineConfig` in `config.rs`
3. Wire it into `initialize_engines()` in `orchestrator.rs`
4. Add rule ID mappings to `data/` if applicable
5. Write tests and update documentation

## Adding a New Supported Language (File Type)

There are three routes, in increasing order of effort. Take the cheapest one
that fits:

1. **Map the extension onto a built-in language** -- config only, no code. A
   `.mdx` file that is really Markdown needs nothing but a config entry.
2. **Write a Simplified Language Schema** -- a YAML description of where prose
   lives in the file, for a format with no tree-sitter grammar. See
   [Adding Language Support via Config](docs/guide-config-language.md).
3. **Write a prose extractor** -- a tree-sitter grammar plus a Rust module, for
   a format that needs real AST awareness. See
   [Adding Language Support via the Plugin Path](docs/guide-plugin-language.md),
   which walks through it with TinyLang, the project's reference language.

For route 3 the shape is: an AST walk that collects the nodes carrying prose,
and one `gap::Syntax` function describing the markup that can appear between
two of them. Both the "do these words join into one block" test and the
exclusion zones the checker must not see are derived from that one function, so
there is no second scanner to keep in step. `rust-core/src/prose/gap.rs`
documents the contract and `rust-core/src/prose/tinylang.rs` is the worked
example.

Whichever route, add snapshot tests for the extraction and a bank of fragments
to `rust-core/tests/prose_composition_fuzz.rs`, which shuffles prose and
non-prose fragments into documents and checks that every prose fragment reaches
the checker and no non-prose fragment does.

## Translating

Translations are contributed by pull request. The VS Code extension UI uses flat JSON files under `extension/`, and the documentation uses gettext `.po` catalogs under `docs/locale/`. See the [localization guide](https://kaierikniermann.github.io/LangCheck/guide/localization.html) for the file layout, how to add a new language, and how to preview translated docs locally.

Run `just check-l10n` to verify translation files are in sync before submitting.

## Submitting a Pull Request

1. Ensure all tests pass locally
2. Write a clear PR description explaining **what** and **why**
3. Reference any related issues
4. Keep PRs focused — one feature or fix per PR

## Reporting Issues

- Use GitHub Issues
- Include: OS, VS Code version, extension version, and steps to reproduce
- For false positives, include the text that triggered the issue and the rule ID shown in the diagnostic

## License

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
