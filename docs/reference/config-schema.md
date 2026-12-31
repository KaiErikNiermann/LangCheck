# Configuration Schema

Complete reference for `.languagecheck.yaml`.

## Editor Completion

The extension ships a JSON Schema for the config file, generated from the same types the
core parses it with. In VS Code, `.languagecheck.json` gets completion and validation out
of the box. `.languagecheck.yaml` needs the
[Red Hat YAML](https://marketplace.visualstudio.com/items?itemName=redhat.vscode-yaml)
extension, which the extension offers to install the first time you open the file.

Other editors running `yaml-language-server` can load the schema with a modeline:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/KaiErikNiermann/LangCheck/main/extension/schemas/languagecheck.schema.json
```

`language-check config schema` prints the schema for the installed version.

## Top-Level Fields

| Field         | Type                        | Default              | Description                    |
|---------------|-----------------------------|-----------------------|-------------------------------|
| `engines`     | [`EngineConfig`](#engines)  | See below             | Checker engine configuration  |
| `rules`       | `map<string, RuleConfig>`   | `{}`                  | Per-rule severity overrides   |
| `include`     | `string[]`                  | `[]`                  | [Patterns](../guide/configuration.md#patterns) of the files to check (empty: every file) |
| `file_types`  | `string[]`                  | `[]`                  | Extensions to check, no leading dot (empty: every type) |
| `exclude`     | `string[]`                  | See below             | [Patterns](../guide/configuration.md#patterns) of the files to skip |
| `auto_fix`    | [`AutoFixRule[]`](#auto-fix)| `[]`                  | Custom find/replace rules     |
| `performance` | [`PerformanceConfig`](#performance)| See below     | Performance tuning            |
| `typst`       | [`TypstConfig`](#typst)     | See below             | How functions of your own are read in Typst |
| `dictionaries`| [`DictionaryConfig`](#dictionaries)| See below     | Bundled and custom wordlists   |
| `morphology`  | [`MorphologyConfig`](#morphology)  | See below     | Affixed forms of known words   |
| `identifiers` | [`IdentifierConfig`](#identifiers) | See below     | Skip `snake_case`/`camelCase`  |
| `names`       | [`NameConfig`](#names)             | See below     | Skip human names               |
| `languages`   | [`LanguageConfig`](#languages)     | See below     | Per-language settings          |
| `workspace`   | [`WorkspaceConfig`](#workspace)    | See below     | The index of the whole workspace |

These patterns are always excluded. The ones in `exclude` are added to them:

```yaml
exclude:
  - "**/node_modules/**"
  - "**/.git/**"
  - "**/target/**"
  - "**/dist/**"
  - "**/build/**"
  - "**/.next/**"
  - "**/.nuxt/**"
  - "**/vendor/**"
  - "**/__pycache__/**"
  - "**/.venv/**"
  - "**/venv/**"
  - "**/.tox/**"
  - "**/.mypy_cache/**"
  - "**/*.min.js"
  - "**/*.min.css"
  - "**/*.bundle.js"
  - "package-lock.json"
  - "yarn.lock"
  - "pnpm-lock.yaml"
```

## Engines

| Field            | Type                                        | Default   | Description                 |
|------------------|---------------------------------------------|-----------|-----------------------------|
| `harper`         | `bool` or [`HarperConfig`](#harperconfig)                    | `true`    | Enable Harper engine        |
| `languagetool`   | `bool` or [`LanguageToolConfig`](#languagetoolconfig)              | `false`   | Enable LanguageTool         |
| `vale`           | `bool` or [`ValeConfig`](#valeconfig)                      | `false`   | Enable Vale                 |
| `proselint`      | `bool` or [`ProselintConfig`](#proselintconfig)                 | `false`   | Enable proselint            |
| `hunspell`       | `bool` or [`HunspellConfig`](#hunspellconfig) | `false`   | Enable Hunspell             |
| `spell_language` | `string`                                    | `"en-US"` | BCP-47 tag to check against |
| `external`       | [`ExternalProvider[]`](#external-providers) | `[]`      | External checker binaries   |
| `wasm_plugins`   | [`WasmPlugin[]`](#wasm-plugins)             | `[]`      | WASM checker plugins        |

Every engine accepts either a bool shorthand (`languagetool: true`) or a nested
table. Engine-specific settings — including the LanguageTool server URL — live
inside that table:

```yaml
engines:
  spell_language: fr
  languagetool:
    enabled: true
    url: "http://10.0.10.3:8003"   # default: http://localhost:8010
    level: "picky"
```

### HarperConfig

| Field     | Type                | Default      | Description                                                    |
|-----------|---------------------|--------------|----------------------------------------------------------------|
| `enabled` | `bool`              | `true`       | Enable the engine                                              |
| `dialect` | `string`            | `"American"` | `American`, `British`, `Canadian`, `Australian` or `Indian`     |
| `linters` | `map<string, bool>` | `{}`         | Harper's rules by name, such as `LongSentences: false`; the others keep Harper's own default |

### LanguageToolConfig

| Field                     | Type       | Default                     | Description                        |
|---------------------------|------------|-----------------------------|------------------------------------|
| `enabled`                 | `bool`     | `false`                     | Enable the engine                  |
| `url`                     | `string`   | `"http://localhost:8010"`   | Server base URL (no `/v2/check`)   |
| `level`                   | `string`   | `"default"`                 | `default` or `picky`               |
| `mother_tongue`           | `string`   | unset                       | BCP-47 tag for false friends       |
| `disabled_rules`          | `string[]` | `[]`                        | Rule IDs to switch off             |
| `enabled_rules`           | `string[]` | `[]`                        | Extra rule IDs to switch on        |
| `disabled_categories`     | `string[]` | `[]`                        | Category IDs to switch off         |
| `enabled_categories`      | `string[]` | `[]`                        | Extra category IDs to switch on    |
| `max_concurrent_requests` | `int`      | `8`                         | In-flight `/v2/check` requests     |
| `max_request_bytes`       | `int`      | `4096`                      | Prose per request; `0` sends one request per range |

```{deprecated} 0.5.1
The flat `engines.languagetool_url` and `engines.vale_config` keys are aliases
for `engines.languagetool.url` and `engines.vale.config`. They are still read,
but they log a warning and will be removed in a future release.
```

### ValeConfig

See [Vale Setup](../guide/vale-setup.md).

| Field     | Type     | Default | Description                                          |
|-----------|----------|---------|------------------------------------------------------|
| `enabled` | `bool`   | `false` | Enable the engine                                    |
| `config`  | `string` | unset   | Path to `.vale.ini`; unset leaves the search to Vale |

### ProselintConfig

See [Proselint Setup](../guide/proselint-setup.md).

| Field     | Type     | Default | Description                                                    |
|-----------|----------|---------|----------------------------------------------------------------|
| `enabled` | `bool`   | `false` | Enable the engine                                              |
| `config`  | `string` | unset   | Path to a proselint config file; unset leaves the search to proselint |

### HunspellConfig

Spelling for the languages the other engines do not read. See
[Hunspell Setup](../guide/hunspell-setup.md).

| Field              | Type                 | Default | Description                                               |
|--------------------|----------------------|---------|-----------------------------------------------------------|
| `enabled`          | `bool`               | `false` | Enable the engine                                          |
| `languages`        | `string[]`           | `[]`    | BCP-47 tags to check; empty means any language with a pack |
| `dictionary_paths` | `map<string,string>` | `{}`    | Per-language override: a directory, a stem, or either file |
| `search_paths`     | `string[]`           | `[]`    | Extra directories, searched before the platform's own      |

A relative path in `dictionary_paths` or `search_paths` is read from the workspace root. A dictionary named for `de` is used for `de-DE` and the other regions too.

```yaml
engines:
  hunspell:
    enabled: true
    languages: ["he", "la"]
    dictionary_paths:
      la: /opt/dictionaries/latin
```

Dictionaries are not bundled — Hspell is AGPL-3.0 and the Latin pack is GPL, so
neither can ship inside an MIT binary. Install one with
`language-check packs install <lang>`, through your package manager, or by
naming an existing pair under `dictionary_paths`.

## External Providers

| Field       | Type       | Required | Description                          |
|-------------|------------|----------|--------------------------------------|
| `name`      | `string`   | Yes      | Display name                         |
| `command`   | `string`   | Yes      | Path to executable                   |
| `args`      | `string[]` | No       | Command-line arguments; the checker runs in the workspace root, so a relative path starts there |
| `extensions`| `string[]` | No       | File extensions to check (empty=all) |
| `languages` | `string[]` | No       | BCP-47 tags to check (empty=all)     |

## WASM Plugins

| Field       | Type       | Required | Description                          |
|-------------|------------|----------|--------------------------------------|
| `name`      | `string`   | Yes      | Display name                         |
| `path`      | `string`   | Yes      | Path to `.wasm` file                 |
| `extensions`| `string[]` | No       | File extensions to check (empty=all) |
| `languages` | `string[]` | No       | BCP-47 tags to check (empty=all)     |

## Rule Config

| Field      | Type     | Description                              |
|-----------|----------|------------------------------------------|
| `severity`| `string` | `"error"`, `"warning"`, `"info"` (or `"information"`), `"hint"`, or `"off"`. Any other name is reported and the rule keeps its own |

What the checker says about itself has rules too, and can be switched off the same way:

| Rule | Said when |
|------|-----------|
| `languagecheck.no-provider` | No enabled engine reads the language of a passage |
| `languagecheck.engine-error` | An engine failed on a passage, and no other found anything in it |
| `languagecheck.bad-directive` | An [inline directive](directives.md) is misspelled, or has an option that cannot be read |
| `languagecheck.file-too-large` | The file is over `performance.max_file_size` |

## Auto-Fix

| Field        | Type     | Required | Description                         |
|-------------|----------|----------|-------------------------------------|
| `find`       | `string` | Yes      | Text pattern to find                |
| `replace`    | `string` | Yes      | Replacement text                    |
| `context`    | `string` | No       | Only apply when context string exists|
| `description`| `string` | No       | Human-readable rule description     |

## Performance

| Field                  | Type     | Default | Description                          |
|-----------------------|----------|---------|--------------------------------------|
| `high_performance_mode`| `bool`  | `false` | Check with Harper alone: no LanguageTool, Vale, proselint, Hunspell, external provider or WASM plugin |
| `debounce_ms`          | `number`| `500`   | Delay after the last keystroke, in milliseconds; `0` checks every change. VS Code and LSP clients follow it; the browser extension always waits 500 ms |
| `max_file_size`        | `number`| `0`     | The largest file that is checked, in bytes (`0` = any). A larger one is not checked, and a `languagecheck.file-too-large` finding on its first line says so |
| `result_cache_entries` | `number`| `131072`| Engine answers kept, keyed by the prose that produced them; `0` disables |
| `max_range_bytes`      | `number`| `2048`  | Longest prose range handed on; longer ones split at sentence bounds. `0` disables |

## Languages

| Field        | Type                                  | Default | Description                          |
|-------------|---------------------------------------|---------|--------------------------------------|
| `extensions`| `map<string, string[]>`               | `{}`    | File extensions to read as a language, by its ID. They win over the built-in ones, and hold on the command line, in VS Code and for LSP clients |
| `latex`     | [`LaTeXConfig`](#languages-latex)     | See below | LaTeX-specific settings            |

(languages-latex)=
### `languages.latex`

| Field               | Type       | Default | Description                                     |
|--------------------|------------|---------|--------------------------------------------------|
| `skip_environments`| `string[]` | `[]`    | Extra environment names to skip during prose extraction |
| `skip_commands`    | `string[]` | `[]`    | Extra command names whose arguments are skipped, besides the built-in ones (`texttt`, `verb`, `url` and others) |
| `prose_environments`| `string[]` | `[]`   | Environment names whose text is prose. They are checked like any other; the editor stops showing its hint to skip them |

Environments listed here are skipped in addition to the built-in set (algorithm,
equation, tikzpicture, tabular, etc.). Use this for custom or niche environments
whose content should not be grammar-checked.

```yaml
languages:
  latex:
    skip_environments:
      - prooftree
      - mycustomenv
```

(typst)=
## Typst

| Field              | Type       | Default | Description                                     |
|--------------------|------------|---------|-------------------------------------------------|
| `inline_functions` | `string[]` | `[]`    | Functions whose result stands in the sentence, wherever the call is written |
| `aside_functions`  | `string[]` | `[]`    | Functions whose content is checked by itself, like that of a footnote, while the sentence goes on after the call |

```yaml
typst:
  inline_functions: [mybold, gls]
  aside_functions: [todo, sidenote]
```

A function that is not Typst's own, and is in neither list, is judged by where its call stands:

| Call | Read as |
|------|---------|
| `We use #gls("OS"), mostly.` | part of the sentence |
| `#gls("x") alone` on the last line of a wrapped paragraph | part of the sentence |
| `#info-box[A note.]` alone on its lines | a block, apart from the text around it |
| `We test #todo[Fix this later.] daily.` | the content is a sentence of its own, so it is checked by itself and `We test daily.` is one sentence |
| `We test #sidenote[see chapter 2] daily.` | `We test see chapter 2 daily.`; list `sidenote` in `aside_functions` to check it apart |

- Text on a line is prose, inline math, inline code, a reference or a link. Another call of your own, a list or heading marker and a comment are not text.
- Content is a sentence of its own when it does not start in lower case, has more than one word and ends in `.`, `!` or `?` (or ends in `。`, `！` or `？`).
- A call with several content blocks, such as `#theorem[Title][Body]`, is kept apart unless it is listed.
- Typst's own functions are known by name. Those that place a block (`figure`, `table`, `grid`, `v` and the like) keep separating; a name in either list overrides that.
- Write a name as the call does, without `#`: `gls`, `theme.term`. A name in both lists is read as an aside, and is reported with any name that can match no call.

## Dictionaries

Words listed in a dictionary are never reported as spelling mistakes. Five
domain wordlists ship with the checker and all of them load by default.

| Field      | Type       | Default | Description                                          |
|------------|------------|---------|------------------------------------------------------|
| `bundled`  | `bool`     | `true`  | Load the bundled domain wordlists                    |
| `disabled` | `string[]` | `[]`    | Names of individual bundled wordlists to skip        |
| `paths`    | `string[]` | `[]`    | Extra wordlist files, one word per line, `#` comments |
| `site`     | `merge` \| `ignore` \| `only` | `"merge"` | The site's own dictionary, in the browser extension |
| `add_to`   | `languagecheck` \| `site` \| a path | `"languagecheck"` | Where "Add to dictionary" puts a word |

```yaml
dictionaries:
  disabled: [companies]
  paths:
    - .languagecheck/project-terms.txt
```

### The site's own dictionary

In the browser extension, the site you write on keeps a dictionary of its own: Typst's personal dictionary, Overleaf's learned words. LangCheck reads it there each time it opens a project and uses it as one more wordlist, so a word you taught the site is not marked by LangCheck either. `site` chooses what becomes of it:

| Value    | Words accepted |
|----------|----------------|
| `merge`  | The site's and LangCheck's own (`dictionary.txt`) |
| `ignore` | LangCheck's own only |
| `only`   | The site's instead of LangCheck's `dictionary.txt` and language files; "Add to dictionary" with the default `add_to` is then refused, since the word would change nothing (use `add_to: site` or a wordlist path) |

Bundled wordlists and `paths` apply in every case. The words are kept in `.languagecheck/site-dictionary.txt` in the workspace, and the config page shows on the `dictionaries` line (or its own status line) whether they arrived, how many there are, and how many entries were left out for not being single words.

### Bundled wordlists

These are the names accepted by `disabled`:

| Name              | Contents                                                          |
|-------------------|-------------------------------------------------------------------|
| `software-terms`  | Development tools, acronyms, and compound technical terms         |
| `typescript`      | TypeScript and JavaScript keywords, builtins, and API names       |
| `companies`       | Well-known company and brand names                                |
| `jargon`          | Computing jargon, hardware terms, and domain vocabulary           |
| `mathematics`     | Mathematics, category theory, type theory, and mathematical physics |

Set `bundled: false` to switch all five off at once; `disabled` turns off only the
ones you name and is ignored when `bundled` is false. An unrecognized name is
warned about in the server log and otherwise ignored, so a typo here never takes
the other wordlists down with it.

See `rust-core/dictionaries/THIRD_PARTY_NOTICES.md` for each list's source and
licensing.

### Where "Add to dictionary" puts a word

`add_to` names the dictionary that "Add to dictionary" writes to:

| Value | Where the word goes |
|-------|---------------------|
| `languagecheck` | LangCheck's own `.languagecheck/dictionary.txt` (the default) |
| `site` | The site's own dictionary, in the browser extension: Typst's personal dictionary or Overleaf's learned words, so the site stops marking the word too |
| a path | That wordlist file in the workspace, created with the first word; it is read as if it were listed in `paths`. Not inside `.git`, `.hg` or `.jj` |

```yaml
dictionaries:
  add_to: .languagecheck/project-terms.txt
```

The word counts at once wherever it goes. Adding is refused, with the reason, where the word would change nothing: `languagecheck` under `site: only`, or `site` under `site: ignore` or where no site dictionary has arrived (VS Code). The config page marks `add_to` with where words go or why they cannot.

Typst keeps at most 100 words in a personal dictionary, and an open Typst tab writes all of its settings back on its next settings change: reload the Typst tab after adding words from LangCheck before you edit the dictionary in Typst itself.

### Hyphenated words

A hyphenated compound is accepted when every one of its parts is known
individually, so `Chern-Simons` resolves from `chern` and `simons`. This matters
because engines disagree about what they report: Harper flags the parts of a
compound separately, while LanguageTool flags the whole span. Requiring *all*
parts to be known keeps genuine typos visible — `Chern-Simmmons` and
`well-knownn` are still reported.

The same rule applies to words you add yourself and to any file listed in
`paths`, not just the bundled wordlists. An entry that is itself hyphenated
accepts that compound and nothing else: `quasi-blorv` does not accept `blorv`.

### Your own words

*Add to dictionary* in the editor writes to `.languagecheck/dictionary.txt` in the
workspace. That file is yours; the bundled wordlists are never written back to it.
Each added word goes on a new line at the end, written as it was typed, and your
comments (lines starting with `#`) and the order of the lines stay as they are.
Matching ignores case.

An accent typed as a character of its own (`o` and then `¨`) is the same letter as `ö`, in the lists and in the text.

In this file and in every wordlist, each word goes on its own line. A line with
several words never matches, and is warned about on the command line and in the
server log.

A `dictionary.txt` that is a link to a file outside the workspace is read, and nothing else: its words are not suggested, and *Add to dictionary* says that it adds nothing there.

### Word lists for one language

`dictionary.txt` guesses: it ignores capitals, and an English word brings its plural. To say exactly which forms are right, put the word in `.languagecheck/dictionary.<language>.txt` instead, such as `dictionary.en.txt`. Each line is one of these, with `#` for comments:

| Line             | Accepts                                                                 |
|------------------|-------------------------------------------------------------------------|
| `Quux`           | The word as written, and no other form of it                            |
| `blorpfer/refer` | The word and the forms it has when it inflects like `refer`: `blorpfers`, `blorpferred`, `blorpferring` |
| `*Quuxs`         | Never this word, whatever another list says                             |

- Capitals count. `quux` also accepts `Quux` and `QUUX`; `Quux` accepts itself and `QUUX`, and `quux` is reported.
- The model word after `/` is any known word that behaves the same way, in its base form. A line whose model word is not in the dictionary, or has no other forms there, is reported: only the word as written is accepted then.
- The language says how a model word inflects, and nothing more. The words are accepted in every passage, whatever its language.
- `*` stops LangCheck from accepting a word. It does not make an engine report a word it knows.
- A line that cannot work is reported with its line number, on the command line and in the server log.
- The words of a file that is a link out of the workspace are accepted, and not suggested.

These are the lines of [Hunspell's personal dictionary](https://github.com/hunspell/hunspell/blob/5c3bd54650936e0546b843f0d99be7fe8033a3a8/man/hunspell.5). *Add to dictionary* never writes to these files.

#### Model words in English

A form is added only when the model has it: `blorpfer/refer` accepts `blorpferred` because `referred` is a word, and still reports `blorpfered`. Irregular forms that no rule builds, such as `wrote`, are not carried over; give them lines of their own.

#### Model words in German and other languages

These need the Hunspell dictionary of the language, which says how the model word inflects. Install it once with `language-check packs install de`, or see [where packs are looked for](../guide/hunspell-setup.md#where-packs-are-looked-for). It is loaded only when a line has a model word, and the Hunspell engine can stay off: it never reports anything because of these lines. Without it, the word is accepted as written, and a warning says what is missing: on the command line, and in VS Code on each line concerned, with a quick fix that installs the dictionary where one can be downloaded.

| Line in `dictionary.de.txt` | Accepts, among others | Still reports |
|-----------------------------|-----------------------|---------------|
| `Zorbhaus/Haus`             | `Zorbhäuser`, `Zorbhäusern`, `Zorbhauses`, `Zorbhaustür`, `Glaszorbhaus` | `Zorbhauser`, `zorbhaus` |
| `Zorbmann/Mann`             | `Zorbmänner`, `Zorbmännern`, `Zorbmanns` | `Zorbmanner` |
| `zorben/leben`              | `zorbt`, `zorbte`, `zorbend`, `Zorben` | `gezorbt` |
| `gezorbt/gelebt`            | `gezorbt`, `gezorbte`, `gezorbten` | |
| `zorbig/billig`             | `zorbige`, `zorbigere`, `zorbigsten` | `zorbigs` |
| `Zorbfrauen/Frauen`         | `Zorbfrauenhaus`      | |

- A compound is accepted where the model word forms one: with the new word first, in the middle or last.
- A German plural with an umlaut is found where the dictionary lists the model's by itself: `Männer`, `Höfe`, `Vögel`. The new word has to end like its model from that vowel on.
- The dictionary has some forms as entries of their own, and each needs its own line: the participle of a verb (`gelebt`, `abgelegt`), the changed stems of a strong one (`fährt`, `fuhr`), and the linked first part of a compound (`Frauen-`, `Kinder-`).

### Forms shown beside each line

In VS Code, a word list can show after each line some of the forms it brings, so that you can see what a model word does: `Zorbhaus/Haus` is followed by `; Zorbhäusern, Zorbhäuser, Zorbhauses, …`. It is off by default.

| Setting | Default | Meaning |
|---------|---------|---------|
| `languageCheck.wordLists.showForms` | `false` | Show the hints |
| `languageCheck.wordLists.maxForms` | `3` | The most forms on one line, from 1 to 10; an ellipsis says there are more |

- The hint is not part of the file, and the `;` belongs to the hint. *Toggle Inlay Hints* hides it too.
- Every form shown is accepted by the checker. The forms that differ most from the word come first.
- A model word of a list for one language brings its forms; so does a plain word of `dictionary.txt` or a list in `paths` when the spelling language is English. A line that brings no forms shows nothing.
- Compounds are not listed, nor the joining forms of a compound such as `Haus-`.
- The forms are those of the saved list: a line you have just written or changed shows them once it is saved.
- VS Code cuts a long hint off at `editor.inlayHints.maximumLength` (43 characters unless changed; `0` shows all of it).

### Suggestions from your words

A misspelling of one of your words is offered that word first, in the case you typed it (with a capital where the misspelling has one, as at the start of a sentence), ahead of the engine's own suggestions: with `Kubernetix` in the dictionary, `Kuberentix` suggests `Kubernetix` before `Kubernetes`.

- The words come from `dictionary.txt`, the [word lists for one language](#word-lists-for-one-language), the wordlists in `paths` and `add_to`, and the site's dictionary, as `site` allows. The bundled wordlists are not searched: they are large, and the engine has words of its own.
- "Close" counts a swap of two neighboring letters as one edit. Words of up to three letters get no suggestion, words of four to seven letters allow one edit, and longer words two; the shorter of the two words sets the limit.
- When the engine has a word closer to the typo than any of yours, that one stays first and yours come after it. `fix` applies the first suggestion.
- At most three of your words are offered, closest first. Words longer than 64 letters are left out.
- Only the word itself is offered, not the forms accepted with it (see [Morphology](#morphology)). A possessive keeps its ending.
- In a hyphenated word of yours the misspelled part is corrected: with `Zorblat-Fizz` listed, the `Fiz` in `Zorblat-Fiz` suggests `Fizz`.
- A word that differs from yours in its capitals alone, which only a list for one language reports, gets your spelling. A word ruled out with `*` is never offered.

## Morphology

One dictionary entry covers the words built on it. Adding `algebra` also accepts
`algebras`, `subalgebra`, `sub-algebra` and `algebraicity`, so the dictionary
stops growing one line per inflection. On by default.

| Field         | Type   | Default | Description                                            |
|---------------|--------|---------|--------------------------------------------------------|
| `enabled`     | `bool` | `true`  | Accept a flagged word that decomposes into a known root |
| `inflections` | `bool` | `true`  | Also accept the plurals, and some verb forms, of listed words |

```yaml
morphology:
  enabled: true
  inflections: true
```

Two switches because the two halves work differently, and can fail
differently.

### Prefixes and derivational suffixes are recognized

A word that is flagged as a misspelling is re-read as a productive prefix
(`sub-`, `semi-`, `non-`, `quasi-`, `counter-`, … — the full list is in
`rust-core/dictionaries/affixes/prefixes.txt`) and/or a derivational suffix
(`-ness`, `-ity`, `-able`, `-ly`, …) over a root. The root has to be a real
word — one of yours, one from a bundled list, or one Harper knows — so
`subalgebra` is accepted and `subxyzzy` is not. The closed and hyphenated
spellings take the same path, because Harper and LanguageTool disagree about
which one they report.

This is done by taking the word apart rather than by listing the results,
because prefixes stack freely: the set of words `algebra` licenses is
unbounded, so there is nothing to list.

### Inflections are generated

When the workspace loads, and when you add a word, LangCheck writes out the
forms of each word in your dictionary, your wordlists, the site's dictionary and
the bundled lists, and accepts them like any other entry:

| Word | Also accepted |
|---|---|
| Most words: `functor`, `class`, `category`, `path` | The plural: `functors`, `classes`, `categories`, `paths` |
| Ending in `-ate`, `-ize`, `-ise` or `-ify`: `quantize` | `quantizes`, `quantized`, `quantizing` |
| Irregular: `child`, `half`, `mouse` | The irregular form only: `children`, `halves`, `mice` |
| With two plurals in use: `index`, `matrix` | Both: `indexes` and `indices` |
| Not counted, or plural already: `software`, `data` | Nothing |

- `childs`, `halfs`, `softwares` and `datas` are reported, also when `child`,
  `half`, `software` or `data` is in your dictionary. `mouses` is accepted,
  because Harper's own dictionary has it.
- Other verbs get no `-ed` or `-ing` form: add `refactored` yourself. The rules
  cannot tell `occured` from `occurred`, so neither is made from `occur`.
- An irregular word LangCheck does not know gets the regular plural. Those it
  knows are in `rust-core/dictionaries/affixes/exceptions.txt` and in Harper's
  own table.
- A noun or adjective in `-ate` or `-ise` that is not in that file is treated
  as a verb.

Forms are generated, not recognized by stripping an ending, because the spelling
rules only run one way: a checker that removed `-ed` from `occured` would find
`occur` and accept a misspelling.

Some words get no forms:

| List | Skipped |
|---|---|
| Yours, your wordlists, the site's | Under three letters, or with anything but letters and hyphens in it (`mp3`, `C++`) |
| Bundled | Under four letters, with anything but `a` to `z`, or ending in `-s`, `-ed`, `-ing` or `-ly`, which mostly marks an entry that is a form already |

The possessive of a known word (`functor's`) is accepted in any case, whatever
`inflections` says.

### Which language

Both halves know English only. They apply when `engines.spell_language` is a
kind of English and do nothing otherwise, for the bundled lists too: with
`de-DE`, a word you add accepts itself, its possessive and hyphenated compounds
of known words. Add its other forms yourself.

### What keeps typos visible

For a word taken apart, the decomposition on its own is weak evidence: `untill`
reads as `un-` + `till`, and `till` really is a word. So the engine's own
correction has the final say. If it can offer something one edit away from what
you typed, the squiggle stays. A word with no plausible correction is what a
genuine coinage looks like.

Generated inflections have no such check. They count as dictionary entries, and
so are accepted whatever the engine suggests.

## Identifiers

Diagnostics inside an identifier-shaped token are dropped: `parse_json_blob`,
`MAX_RETRIES`, `getElementById`, `GitHub`. On by default.

| Field     | Type   | Default | Description                                                  |
|-----------|--------|---------|--------------------------------------------------------------|
| `enabled` | `bool` | `true`  | Drop diagnostics inside `snake_case` and `camelCase` tokens  |

```yaml
identifiers:
  enabled: true
```

Two shapes count. **snake** is an underscore between two letters or digits,
so the underscores of Markdown emphasis (`_teh_`) do not count and a typo
inside them is still reported. **camel** is a lowercase letter followed by an
uppercase one anywhere in the token. Hyphens do not count, because
`well-known` is English.

Every category is skipped, not only spelling. Harper and LanguageTool both
split on underscores, so for `parse_json_blob` they report `json` on its own,
and Harper reports it as a capitalization error. The flagged span is widened
to the whole token before its shape is checked.

A shift-key slip has the camel shape too. It stays visible when the engine
reports it and suggests the same word in another case.

## Names

Opt-in suppression of spelling diagnostics on human names. Off by default.

| Field            | Type     | Default      | Description                                              |
|-----------------|----------|--------------|----------------------------------------------------------|
| `enabled`       | `bool`   | unset      | Drop spelling diagnostics on tokens detected as human names. Unset follows the VS Code setting `languageCheck.names.enabled`, elsewhere `false` |
| `aggressiveness`| `string` | unset | `conservative`, `balanced`, or `aggressive`. Unset follows the VS Code setting `languageCheck.names.aggressiveness`, elsewhere `balanced` |

```yaml
names:
  enabled: true
  aggressiveness: balanced
```

The detector is engine-agnostic — it works the same whether Harper or LanguageTool
produced the diagnostic, because it reads only the flagged token, the surrounding
text, and the engine's own suggestion list.

A word is treated as a name only when **at least two independent signals** agree:

| Signal           | Meaning                                                          |
|-----------------|-------------------------------------------------------------------|
| `gazetteer`     | The word is a known given name or surname                          |
| `orphan`        | No suggestion is within edit distance 3 — not a plausible typo     |
| `no-suggestions`| The engine offered no correction at all                            |
| `repetition`    | The same spelling occurs more than once in the document            |
| `context`       | A title, salutation, possessive or citation pattern surrounds it   |
| `shape`         | Capitalized away from the start of a sentence                      |

Requiring two signals is what keeps real misspellings visible. `Hoare` is suppressed
because it is a known surname *and* capitalized mid-sentence; `thier` is not, because
it is lowercase and sits one edit from `their`. Raising `aggressiveness` lowers that
bar and will eventually cost you real typos.

Capitalization is ignored as a signal for German (`de-*`), where every noun is
capitalized and the shape carries no information.

Use the **Names** tab in the Inspector to see exactly which words were suppressed and
which signals fired for each.

## Workspace

| Field           | Type     | Default | Description                                                          |
|-----------------|----------|---------|----------------------------------------------------------------------|
| `index_on_open` | `bool`   | unset | Check the files `include` and `exclude` select when the workspace is opened. With LanguageTool enabled this only collects statistics, so that it is not sent every file at once. Unset follows the VS Code setting `languageCheck.workspace.indexOnOpen`, elsewhere `false`. LSP clients do not index |
| `db_path`       | `string` | unset   | Where the index is kept; unset puts it in the user's data directory. LSP clients keep no index |
