# Language Check

A fast, multi-engine prose linter for VS Code and Neovim with a Rust core.

Language Check catches grammar, spelling, and style issues in Markdown, HTML, LaTeX, Typst, reStructuredText, Org mode, BibTeX, Forester, and R Sweave files using [Harper](https://github.com/elijah-potter/harper), optional [LanguageTool](https://languagetool.org/), optional [Vale](https://vale.sh/), and optional [Proselint](https://github.com/amperser/proselint) integration.

::::{grid} 2

:::{grid-item-card} VS Code
![LangCheck in VS Code](/_static/vscode_example.png)
:::

:::{grid-item-card} Neovim
![LangCheck in Neovim](/_static/neovim_example.png)
:::

::::

:::{admonition} Early Development
:class: note

Language Check is in active early development. Core checking is stable and usable, but you may encounter bugs — please [report them](https://github.com/KaiErikNiermann/LangCheck/issues) and they will be fixed promptly. The configuration format may change between minor versions; backwards compatibility is a goal but not yet guaranteed.
:::

:::{admonition} Browser extension (beta)
:class: note

Language Check also has a browser extension that checks prose in Overleaf, Typst, Notion and Gmail with the same core running on your machine. It is in beta and installs as a development build for now. See the [Web (beta)](web/overview.md) section.
:::

---

```{toctree}
:maxdepth: 2
:caption: User Guide

guide/installation
guide/neovim-setup
guide/languagetool-setup
guide/vale-setup
guide/proselint-setup
guide/hunspell-setup
guide/configuration
guide/unknown-words
guide/languages
guide/localization
guide/motivation
```

```{toctree}
:maxdepth: 2
:caption: Web (beta)

web/overview
web/installation
web/usage
web/sites
web/settings
web/privacy
web/troubleshooting
web/architecture
web/development
```

```{toctree}
:maxdepth: 2
:caption: Advanced

advanced/providers
advanced/plugins
advanced/api
```

```{toctree}
:maxdepth: 2
:caption: Extending

guide-config-language
guide-plugin-language
guide-wasm-plugin
tinylang-spec
```

```{toctree}
:maxdepth: 2
:caption: Reference

reference/cli
reference/config-schema
reference/directives
reference/publishing
reference/troubleshooting
reference/benchmarks
```
