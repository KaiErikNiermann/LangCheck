# CLI Reference

The `language-check` CLI runs the same checks as the editor extension, without an editor.

```bash
language-check <COMMAND>
```

| Command                                         | What it does                                              |
|-------------------------------------------------|-----------------------------------------------------------|
| [`check`](#check)                               | Report the findings in a file or directory                |
| [`fix`](#fix)                                   | Apply the suggestions the engines are confident about     |
| [`list-rules`](#list-rules)                     | List the rules of every engine                            |
| [`dictionary unknown`](#dictionary-unknown)     | List the words no dictionary knows                        |
| [`dictionary add`](#dictionary-add)             | Add words to your dictionary                              |
| [`config show`](#config-show)                   | Print the configuration in effect                         |
| [`config init`](#config-init)                   | Create a configuration file                               |
| [`config schema`](#config-schema)               | Print the JSON Schema of the configuration file           |
| [`config files`](#config-files)                 | List the files the configuration selects                  |
| [`packs list`](#packs-list)                     | Show the installed Hunspell packs                         |
| [`packs available`](#packs-available)           | Show the languages with a pack to download                |
| [`packs install`](#packs-install)               | Download and install a pack                               |
| [`packs verify`](#packs-verify)                 | Check an installed pack                                   |

- `--help` works after every command, and `language-check --version` prints the version.
- The [configuration](config-schema.md) and your dictionary are read from the directory you run the command in. No option names another one.
- A finding ignored in the editor is left out here too. The editor keeps those in `.languagecheck/ignores.json`. An ignored finding stays ignored while the text around it is edited in an editor that runs the checker, or by `language-check fix`. After a change made elsewhere, such as a `git pull`, it is reported again if the words right beside it changed.

## Checking

### `check`

Report the findings in one file, or in every file of a directory that the configuration selects.

```text
language-check check [OPTIONS] <PATH>
```

| Option                      | Description                                                                                     | Default  |
|-----------------------------|-------------------------------------------------------------------------------------------------|----------|
| `-l`, `--lang <LANG>`       | The file format, such as `typst` or `latex`. The language of the text comes from the configuration | From the file extension |
| `-f`, `--format <FORMAT>`   | `pretty` or `json`                                                                              | `pretty` |
| `--fail-on <FAIL_ON>`       | Exit with 1 when there is a finding this severe or worse: `error`, `warning`, `information`, `hint`, or `never` | `never` |

```bash
# One file
language-check check README.md

# Every file under docs/, as JSON
language-check check --format json docs/

# In CI: fail on warnings and errors
language-check check . --fail-on warning
```

`--format json` prints an array with one object per finding.

| Field                    | Meaning                                                     |
|--------------------------|-------------------------------------------------------------|
| `file`                   | Path of the file                                            |
| `line`, `column`         | Where the finding starts, from 1; columns count characters  |
| `end_line`, `end_column` | The position just after its last character                  |
| `text`                   | The text the finding is about                               |
| `rule_id`                | The rule, as its engine names it                            |
| `unified_id`             | The rule's category, such as `spelling.typo`                |
| `message`                | What the engine says                                        |
| `severity`               | `error`, `warning`, `information` or `hint`                 |
| `suggestions`            | Replacements for `text`                                     |

### `fix`

Replace each finding the engine is at least 80% sure about with its first suggestion, in the file itself, after applying the config's [auto-fix rules](../guide/configuration.md#auto-fix-rules). There is no preview, so commit the file first.

A spelling suggestion that is far from the word is left for you to judge: one edit is near for a word of four to seven letters, two for a longer one, and a swap of two letters for any. The file is checked again, up to five times, while a fix waits for the word beside it to be fixed.

```text
language-check fix [OPTIONS] <PATH>
```

| Option                | Description                                                                                        | Default |
|-----------------------|----------------------------------------------------------------------------------------------------|---------|
| `-l`, `--lang <LANG>` | The file format, as for [`check`](#check)                                                          | From the file extension |

It takes one file, not a directory. A file the config excludes is left alone, and so is a config file.

### `list-rules`

List the rules of every engine, each with the category it belongs to.

```text
language-check list-rules [OPTIONS]
```

| Option                        | Description                                                      | Default  |
|-------------------------------|------------------------------------------------------------------|----------|
| `-f`, `--filter <FILTER>`     | Only categories that start with this, such as `grammar.article`  |          |
| `-p`, `--provider <PROVIDER>` | Only this engine, such as `harper` or `languagetool`             |          |
| `--format <FORMAT>`           | `pretty` or `json`                                               | `pretty` |

```bash
language-check list-rules --provider harper --filter spelling
```

## Dictionary

To [set up an existing project](../guide/unknown-words.md), list the words, delete the real mistakes from the list, and add the rest:

```bash
language-check dictionary unknown . --bare > words.txt
# edit words.txt
language-check dictionary add - < words.txt
```

### `dictionary unknown`

List the words no engine or dictionary knows, most frequent first. Only spelling findings count.

```text
language-check dictionary unknown [OPTIONS] <PATH>
```

| Option                    | Description                                            | Default  |
|---------------------------|--------------------------------------------------------|----------|
| `-l`, `--lang <LANG>`     | The file format, as for [`check`](#check)              | From the file extension |
| `--min-count <MIN_COUNT>` | Only words that occur at least this often              | `1`      |
| `-f`, `--format <FORMAT>` | `pretty` or `json` (word, count, files, suggestions)   | `pretty` |
| `--bare`                  | Words only, one per line. Not together with `--format` |          |

### `dictionary add`

Add words to the dictionary this workspace adds to, which is `.languagecheck/dictionary.txt` unless [`dictionaries.add_to`](config-schema.md#dictionaries) says otherwise.

```text
language-check dictionary add <WORDS>...
```

With `-` the words are read from standard input, one per line. Blank lines and lines that start with `#` are passed over. A word that cannot be added is named, the others are added, and the exit code is not 0. That goes for one no text could match as well: one without a letter (`123`), one that ends in punctuation (`foo,`), and one that begins with `*`, which has a meaning only in [`dictionary.<language>.txt`](config-schema.md#word-lists-for-one-language).

## Configuration

### `config show`

Print the configuration in effect, with the default of every key the file leaves out.

```text
language-check config show
```

### `config init`

Create `.languagecheck.yaml` with the default configuration in the current directory. A file that is there already is left as it is.

```text
language-check config init
```

### `config schema`

Print the JSON Schema of `.languagecheck.yaml`, for completion in an editor.

```text
language-check config schema
```

### `config files`

List the files under a path that the configuration selects for checking. Without a path, that is the current directory.

```text
language-check config files [OPTIONS] [PATH]
```

| Option      | Description                                                             | Default |
|-------------|-------------------------------------------------------------------------|---------|
| `--skipped` | Also list the files that were skipped, and the pattern that did it      |         |
| `--bare`    | Paths only, one per line, for piping into another command               |         |

## Hunspell packs

A pack adds spell checking for a language that the built-in engines do not cover. Packs you already have in one of the system's Hunspell folders are found too.

### `packs list`

Show which packs are installed and where they were found, or the folders that were searched when there are none.

```text
language-check packs list
```

### `packs available`

Show which languages have a pack to download.

```text
language-check packs available
```

### `packs install`

Download and install a pack. `<LANGUAGE>` is a language tag such as `he`.

```text
language-check packs install [OPTIONS] <LANGUAGE>
```

| Option        | Description                                       | Default |
|---------------|---------------------------------------------------|---------|
| `--dir <DIR>` | Install here instead of in the user data folder   |         |

### `packs verify`

Check an installed pack, without installing anything.

```text
language-check packs verify <LANGUAGE>
```

## Exit codes

| Code | Meaning                                                                                |
|------|----------------------------------------------------------------------------------------|
| 0    | The run finished. For `check`, that says nothing about findings unless `--fail-on` is given |
| 1    | `check --fail-on` met a finding that severe                                            |
| 2    | The run could not happen: a wrong option, a path that does not exist, an I/O error     |
| 141  | Whatever read the output stopped reading, as in `language-check check docs \| head`    |
