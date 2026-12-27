# Language Check

A fast, extensible grammar and style checker for Markdown, HTML, LaTeX, and more. Powered by a Rust core with tree-sitter parsing — checks run locally with no external service required.

## Features

- **Instant local checking** — built-in Harper engine gives sub-second feedback with no network dependency
- **Multi-engine support** — optionally add LanguageTool for deep grammar analysis, external tools like Vale, or custom WASM plugins
- **Smart prose extraction** — tree-sitter parsing skips code blocks, math environments, and markup so you only get relevant diagnostics
- **SpeedFix panel** — keyboard-driven batch review (`Alt+F`): press `1`–`9` for suggestions, `a` to add to dictionary, `i` to ignore, `Space` to skip
- **Inline suggestions** — inlay hints, ghost text completions, and quick-fix code actions
- **Prose insights** — word count, sentence count, and readability index in the status bar
- **Inspector** — debug view showing AST structure, extraction ranges, and check latency

### Supported Languages

Markdown, HTML, LaTeX, Typst, reStructuredText, BibTeX, Org-mode, MDX, XHTML, Sweave, and Forester — plus any language with a Schema Language Specification (SLS) file.

## Getting Started

1. Install the extension
2. Open a supported file — checking starts automatically
3. Press `Alt+F` to open SpeedFix for fast batch fixes

No configuration needed for basic usage. The local Harper engine works out of the box.

## Configuration

Create a `.languagecheck.yaml` in your workspace root for advanced settings:

```yaml
engines:
  harper: true
  languagetool:
    enabled: true
    url: "http://localhost:8010"   # your LanguageTool server

rules:
  spelling.typo:
    severity: warning
  grammar.article:
    severity: off

auto_fix:
  - find: "teh"
    replace: "the"
```

Or run `Language Check: Edit Config` from the command palette, which creates the file if there is none.

For completion and validation in `.languagecheck.yaml`, install the [Red Hat YAML](https://marketplace.visualstudio.com/items?itemName=redhat.vscode-yaml) extension. Language Check offers it the first time you open the file. `.languagecheck.json` works without it.

### Extension Settings

<!-- settings: generated from package.json by documentation.test.ts -->

| Setting | Default | Description |
|---------|---------|-------------|
| `languageCheck.core.channel` | `stable` | Which core binary channel to use. |
| `languageCheck.core.binaryPath` | none | Custom path to the language-check-server binary. Overrides the channel setting. |
| `languageCheck.trace.enable` | `false` | Enable Protobuf message tracing to the output channel. |
| `languageCheck.check.trigger` | `onSave` | When to trigger document checks. |
| `languageCheck.check.progressive` | `false` | Run a long document's first check a window at a time, the part in view first, showing findings as each window is checked. Later checks are whole: the core keeps what it found. |
| `languageCheck.check.windowBytes` | `16384` | Size of one window of a progressive check, in bytes of text. |
| `languageCheck.check.maxBytes` | `0` | Check only the first this many bytes of a document (0: all of it). Prose that starts past it is not checked. |
| `languageCheck.performance.highPerformanceMode` | `false` | Simplify the SpeedFix panel: fewer suggestions and plainer rendering. To check with Harper alone, set `performance.high_performance_mode` in `.languagecheck.yaml`. |
| `languageCheck.dictionaries.bundled` | `true` | Load bundled domain-specific dictionaries (software terms, TypeScript, companies, jargon, mathematics). Disable to reduce false-negative spelling suggestions. |
| `languageCheck.dictionaries.disabled` | `[]` | Names of individual bundled dictionaries to skip, for example companies or mathematics. Every bundled dictionary loads unless it is listed here. |
| `languageCheck.dictionaries.paths` | `[]` | Paths to additional wordlist files (one word per line). Relative paths resolve from the workspace root. |
| `languageCheck.names.enabled` | `false` | Suppress spelling diagnostics on words detected as human names. Off by default: the risk is hiding a real misspelling, which is harder to notice than a stray squiggle on a surname. Can be overridden per-project in .languagecheck.yaml. |
| `languageCheck.names.aggressiveness` | `balanced` | How much corroborating evidence a word needs before it is treated as a name. |
| `languageCheck.wordLists.showForms` | `false` | In a word list, show after each line some of the forms it brings, as a hint that is not part of the file. |
| `languageCheck.wordLists.maxForms` | `3` | The most forms a word list hint shows, from 1 to 10. A hint with more ends in an ellipsis. VS Code cuts long hints off at editor.inlayHints.maximumLength. |
| `languageCheck.workspace.indexOnOpen` | `false` | Run a full workspace index when the project is opened. When disabled (default), only the active document is checked on open/change. Can be overridden per-project in .languagecheck.yaml. |
| `languageCheck.workspace.dbPath` | none | Custom path for the workspace database file. When empty (default), databases are stored in the user data directory (~/.local/share/language-check/dbs/ on Linux). |
| `languageCheck.plugins` | `[]` | WASM plugins to load. Each entry needs a `path` to the .wasm file. Optionally set `enabled`, `name`, and `languages`. |

<!-- settings: end -->

## Commands

| Command | Description |
|---------|-------------|
| `Language Check: Check Current Document` | Check the current file |
| `Language Check: Check Workspace` | Check all supported files in the workspace |
| `Language Check: Open SpeedFix` | Open the keyboard-driven fix panel (`Alt+F`) |
| `Language Check: Review Unknown Words` | List every word no dictionary knows, and add the right ones to yours |
| `Language Check: Ignore All Issues in Selection` | Ignore every finding in the selected text |
| `Language Check: Select Language` | Set the language the project is checked in |
| `Language Check: Edit Config` | Open the config file, creating it if there is none |
| `Language Check: Manage Engines` | Turn checking engines on and off |
| `Language Check: Manage Plugins` | Turn WASM plugins on and off |
| `Language Check: Install a Hunspell dictionary pack` | Download the spelling dictionary of a language |
| `Language Check: Exclude Current File from Checking` | Add the current file to `exclude` |
| `Language Check: Skip LaTeX Environment` | Add a LaTeX environment to the skip list |
| `Language Check: Skip LaTeX Command` | Add a LaTeX command to the skip list |
| `Language Check: Toggle Inlay Hints` | Show or hide the suggestions in the text |
| `Language Check: Toggle Check on Save / Check on Change` | Switch when a document is checked |
| `Language Check: Restart Language Server` | Restart the core process |
| `Language Check: Restart LanguageTool Docker` | Restart the LanguageTool container |
| `Language Check: Download Core Binary` | Download the core for this version of the extension |
| `Language Check: Switch Core Binary` | Choose the release core, or a local debug build in a development window |
| `Language Check: Open Inspector` | Show the syntax tree, the prose found and how long each step took |
| `Language Check: Toggle Protobuf Trace` | Log the messages between the extension and the core |
| `Language Check: Show Protobuf Trace` | Open that log |

## CLI

Language Check also ships as a standalone CLI:

```sh
# Install via Homebrew
brew install KaiErikNiermann/lang-check/lang-check

# Or via cargo
cargo install lang-check

# Check files
language-check check README.md
language-check fix README.md
language-check list-rules
```

## License

[MIT](https://github.com/KaiErikNiermann/LangCheck/blob/main/LICENSE)
