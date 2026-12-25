# CLI Reference

The `language-check` CLI provides standalone access to the checking engine.

## Usage

```bash
language-check [OPTIONS] <COMMAND>
```

## Commands

### `check`

Check files for prose issues.

```bash
language-check check [OPTIONS] <FILE>...
```

**Options:**

| Flag              | Description                               | Default |
|-------------------|-------------------------------------------|---------|
| `--config <PATH>` | Path to config file                      | Auto-detect |
| `--language <ID>` | Checking language (e.g., `en-US`)         | Auto-detect |
| `--format <FMT>`  | Output format: `text`, `json`, `sarif`   | `text`  |
| `--severity <LVL>`| Minimum severity: `error`, `warning`, `info`, `hint` | `hint` |

**Examples:**

```bash
# Check a single file
language-check check README.md

# Check with JSON output
language-check check --format json docs/*.md

# Check with specific language
language-check check --language de-DE brief.md
```

### `fix`

Auto-fix issues in files (applies suggestions with high confidence).

```bash
language-check fix [OPTIONS] <FILE>...
```

**Options:**

| Flag               | Description                              | Default |
|--------------------|------------------------------------------|---------|
| `--config <PATH>`  | Path to config file                     | Auto-detect |
| `--dry-run`        | Show changes without applying them      | `false` |
| `--min-confidence` | Minimum confidence for auto-fix (0.0-1.0)| `0.9`  |

### `workspace`

Check all supported files in a directory.

```bash
language-check workspace [OPTIONS] [PATH]
```

**Options:**

| Flag              | Description                               | Default |
|-------------------|-------------------------------------------|---------|
| `--config <PATH>` | Path to config file                      | Auto-detect |
| `--format <FMT>`  | Output format                            | `text`  |
| `--jobs <N>`      | Number of parallel workers               | CPU count |

### `dictionary unknown`

List the words no engine or dictionary knows, most frequent first. Only spelling findings count.

```bash
language-check dictionary unknown [OPTIONS] <PATH>
```

| Flag                | Description                                            | Default  |
|---------------------|--------------------------------------------------------|----------|
| `--lang <LANG>`     | Language ID, such as `typst`                           | From the file extension |
| `--min-count <N>`   | Only words that occur at least this often              | `1`      |
| `--format <FORMAT>` | `pretty` or `json` (word, count, files, suggestions)   | `pretty` |
| `--bare`            | Words only, one per line                               |          |

### `dictionary add`

Add words to the dictionary this workspace adds to, which is `.languagecheck/dictionary.txt` unless [`dictionaries.add_to`](config-schema.md#dictionaries) says otherwise.

```bash
language-check dictionary add <WORDS>...
```

With `-` the words are read from standard input, one per line. Blank lines and lines that start with `#` are passed over. A word that cannot be added is named, the others are added, and the exit code is not 0.

To set up an existing project, list the words, delete the real mistakes from the list, and add the rest:

```bash
language-check dictionary unknown . --bare > words.txt
# edit words.txt
language-check dictionary add - < words.txt
```

## JSON output of `check`

`check --format json` prints an array with one object per finding.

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

## Exit Codes

| Code | Meaning                    |
|------|----------------------------|
| 0    | No issues found            |
| 1    | Issues found               |
| 2    | Configuration or I/O error |
