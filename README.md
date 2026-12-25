<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/titlecard-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/titlecard-light.png" />
    <img alt="LangCheck" src="assets/titlecard-light.png" height="87" />
  </picture>
</p>

<p align="center">
  <a href="https://github.com/KaiErikNiermann/LangCheck/releases"><img alt="GitHub Release" src="https://img.shields.io/github/v/release/KaiErikNiermann/LangCheck" /></a>
  <a href="https://github.com/KaiErikNiermann/LangCheck/actions/workflows/release.yml"><img alt="Release CI" src="https://img.shields.io/github/actions/workflow/status/KaiErikNiermann/LangCheck/release.yml?label=release" /></a>
  <a href="https://marketplace.visualstudio.com/items?itemName=KaiErikNiermann.language-check"><img alt="VS Code Marketplace" src="https://img.shields.io/visual-studio-marketplace/v/KaiErikNiermann.language-check?label=marketplace" /></a>
  <a href="https://open-vsx.org/extension/KaiErikNiermann/language-check"><img alt="Open VSX" src="https://img.shields.io/open-vsx/v/KaiErikNiermann/language-check?label=open%20vsx" /></a>
  <a href="https://crates.io/crates/lang-check"><img alt="crates.io" src="https://img.shields.io/crates/v/lang-check" /></a>
</p>

A fast, extensible grammar and style checker for Markdown, HTML, LaTeX, Typst, and more. Ships as a VS Code / VSCodium extension and Neovim plugin, backed by a Rust core binary with LSP and Protobuf server modes. 

> [!NOTE]
> Language Check is in **early development**. Core checking works and is usable day-to-day, but expect rough edges; if you hit a bug, please [open an issue](https://github.com/KaiErikNiermann/LangCheck/issues) and it will be addressed promptly. The configuration format may evolve between minor versions; backwards compatibility is a goal but not yet guaranteed.

<table>
<tr>
<td width="47%"><strong>VS Code</strong></td>
<td width="50%"><strong>Neovim</strong></td>
</tr>
<tr>
<td><img src="assets/vscode_example.png" alt="LangCheck in VS Code" /></td>
<td><img src="assets/neovim_example.png" alt="LangCheck in Neovim" /></td>
</tr>
</table>

## Features

In short, this project does not itself do any checking at all, the bulk of what this project does is parse out what is checkable prose and what isn't for various markup formats and then provide a nice interface for any checker to show any kind of diagnostic it wants with a focus obviously on linguistic errors.

- **Multi-engine checking** — local Harper engine for instant feedback, optional LanguageTool for deep grammar analysis, optional [Vale](https://vale.sh/) for style linting with its rich plugin ecosystem, optional Hunspell for spelling in the languages the others do not read, external binaries, and WASM plugins via Extism
- **Tree-sitter parsing** — extracts prose from Markdown, HTML, LaTeX, Typst, and more while skipping code blocks, math, and markup
- **SpeedFix panel** — keyboard-driven batch review: press `1`–`9` for suggestions, `a` to add to dictionary, `i` to ignore, `Space` to skip
- **Inline suggestions** — inlay hints, ghost text completions, and quickfix code actions
- **Standalone CLI** — `language-check check`, `fix`, `list-rules`, `dictionary`, `config`, and `packs` subcommands
- **Workspace indexing** — background indexing with redb-backed caching
- **Rule normalization** — unified rule IDs across providers for consistent severity overrides
- **Prose insights** — word count, sentence count, and Automated Readability Index in the status bar
- **Inspector** — debug webview showing AST structure, prose extraction ranges, and check latency
- **i18n** — extension UI localized in English, German, French, and Spanish

## Quick Start

### VS Code Extension

1. Install the extension (publisher: `KaiErikNiermann`) — from the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=KaiErikNiermann.language-check), or from [Open VSX](https://open-vsx.org/extension/KaiErikNiermann/language-check) on VSCodium and other non-Microsoft builds
2. Open a Markdown, HTML, LaTeX, or Typst file — checking starts automatically on save
3. Press `Alt+F` to open the SpeedFix panel

### Neovim

```lua
-- lazy.nvim
{
  "KaiErikNiermann/lang-check.nvim",
  ft = { "markdown", "html", "latex", "typst", "restructuredtext",
         "org", "bibtex", "sweave" },
  opts = {},
}

-- Or with Neovim 0.11+ native LSP config:
vim.lsp.enable("lang_check")
```

See [editors/nvim/README.md](editors/nvim/README.md) for full setup instructions.

### CLI

```sh
# Build from source
cd rust-core
cargo build --release

# Check a file
./target/release/language-check check README.md

# Auto-fix high-confidence issues
./target/release/language-check fix README.md

# List available rules
./target/release/language-check list-rules
```

## Project Structure

```
lang-check/
├── rust-core/          Rust core binary (server + CLI)
│   ├── src/
│   │   ├── engines/        Harper, LanguageTool, External, WASM engines
│   │   ├── orchestrator.rs  Multi-engine coordinator
│   │   ├── prose/           Tree-sitter prose extraction, one module per language
│   │   │   ├── gap.rs         What a language puts between two prose words
│   │   │   └── shared.rs      Range merging and scanning helpers
│   │   ├── grammars.rs      Bindings to the vendored tree-sitter grammars
│   │   ├── rules.rs         Rule normalization
│   │   ├── config.rs        YAML/JSON configuration loader
│   │   ├── workspace.rs     redb-backed workspace indexing
│   │   └── ...
│   └── src/bin/
│       ├── language-check-server.rs   LSP + Protobuf stdio server
│       ├── language-check-native-host.rs  Bridge for the browser extension
│       └── language-check.rs          Standalone CLI
├── web/                Browser extension (beta)
├── editors/nvim/       Neovim plugin (lang-check.nvim)
│   ├── lua/lang_check/   Plugin core (config, binary, health)
│   ├── lsp/              Neovim 0.11+ native LSP config
│   └── doc/              Vim help file
├── extension/          VS Code extension (TypeScript)
│   ├── src/
│   │   ├── extension.ts    Composition root: builds and wires everything
│   │   ├── services.ts     Shared state created once per activation
│   │   ├── api.ts          Public API for other extensions
│   │   ├── core/           The core process: IPC client, binary download, packs
│   │   ├── checking/       Running checks: triggers, scheduling, response mapping
│   │   ├── diagnostics/    The diagnostics on screen and the actions on them
│   │   ├── providers/      Inlay hints, inline completions, quick fixes
│   │   ├── commands/       Every command, registered from one typed table
│   │   ├── config/         Settings, the config file, its watchers and edits
│   │   ├── ui/             Status bars, SpeedFix and Inspector webviews
│   │   ├── shared/         Logging, tracing, small helpers
│   │   └── generated/      Types generated from package.json (gen:meta)
│   ├── webview/            SpeedFix + Inspector UIs (Svelte 5 + Tailwind)
│   ├── l10n/               Runtime localization bundles
│   └── package.nls.*.json  Command/setting translations
├── examples/           A worked document per format, with its config
├── proto/              Protobuf schema (checker.proto)
├── docs/               Sphinx documentation
├── scripts/            Build utilities
└── docker-compose.yml  Local LanguageTool server
```

## Configuration

[`examples/`](examples/) has a working setup per format — a document, the
`.languagecheck.yaml` it is written against, and a note on what a check reports
and what it deliberately does not.

Create a `.languagecheck.yaml` in your workspace root:

```yaml
engines:
  harper: true
  languagetool:
    enabled: true
    url: "http://localhost:8010"   # your LanguageTool server
  vale: true                       # needs vale installed, and a .vale.ini
  external:
    - name: my-checker             # your program: JSON in, a list of findings out
      command: ./scripts/my-checker
      extensions: [md, rst]
  wasm_plugins:
    - name: custom-checker
      path: .languagecheck/plugins/checker.wasm

rules:
  spelling.typo:
    severity: warning
  grammar.article:
    severity: off

performance:
  high_performance_mode: false
  debounce_ms: 500
  max_file_size: 1048576

auto_fix:
  - find: "teh"
    replace: "the"
```

See `language-check config init` to generate a default configuration.

## Development

### Prerequisites

- Rust 1.97 or later
- Node.js 22.12 or later, and pnpm
- Protobuf compiler (`protoc`)

### Building

```sh
# Rust core
cd rust-core
cargo build

# Extension
cd extension
pnpm install
pnpm run proto:gen
pnpm build
```

### Testing

```sh
# Rust — unit tests + snapshot tests (insta)
cd rust-core
cargo test

# Extension — vitest
cd extension
pnpm test
```

### Linting

```sh
# Rust
cargo clippy -- -D warnings
cargo fmt --check

# TypeScript
cd extension
pnpm lint
```

### Local LanguageTool

```sh
docker compose up -d
# LanguageTool API available at http://localhost:8010
```

### Git Hooks

The project uses [Lefthook](https://github.com/evilmartians/lefthook) for pre-push checks: `rustfmt`, `clippy` and `cargo test`, `tsc` and ESLint, that the generated protocol files are current, and the Lua linters where installed. Each runs only when files it covers changed.

## Plugin System

Language Check supports two extension mechanisms:

| Type | Sandboxed | Config key | Protocol |
|------|-----------|------------|----------|
| External binary | No | `engines.external` | JSON over stdin/stdout |
| WASM plugin | Yes (Extism) | `engines.wasm_plugins` | `check(input) -> output` export |

See `docs/advanced/plugins.md` for the WASM plugin development guide.

## Documentation

Full documentation is built with Sphinx:

```sh
cd docs
pip install -r requirements.txt
make html
# Open _build/html/index.html
```

## License

[MIT](LICENSE)
