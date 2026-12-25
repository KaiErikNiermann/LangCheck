# LangCheck documentation

The pages are built with Sphinx and published at [kaierikniermann.github.io/LangCheck](https://kaierikniermann.github.io/LangCheck/). Their sources are in this folder. `just docs` builds them, and `just docs-serve` rebuilds as you edit.

| You want to | Page |
|---|---|
| Install LangCheck | [Installation](guide/installation.md) |
| Write a `.languagecheck.yaml` | [Configuration](guide/configuration.md), and every key in the [schema](reference/config-schema.md) |
| Know which formats and languages are read | [Languages](guide/languages.md) |
| Turn on another engine | [LanguageTool](guide/languagetool-setup.md), [Vale](guide/vale-setup.md), [proselint](guide/proselint-setup.md), [Hunspell](guide/hunspell-setup.md) |
| Use the command line | [CLI](reference/cli.md) |
| Leave a passage out, or check it in another language | [Directives](reference/directives.md) |
| Teach LangCheck your words | [Unknown words](guide/unknown-words.md) |
| Use it in Neovim | [Neovim](guide/neovim-setup.md) |
| Use it in the browser | [Browser extension](web/overview.md) |
| Add a checker | [External providers](advanced/providers.md), [WASM plugins](guide-wasm-plugin.md) |
| Add a file format | [By config](guide-config-language.md), [with a grammar](guide-plugin-language.md) |
| Fix a problem | [Troubleshooting](reference/troubleshooting.md) |

The settings and commands of the VS Code extension are in [its README](../extension/README.md).
