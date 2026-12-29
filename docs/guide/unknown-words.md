# Set Up a Dictionary for a Project

A project with its own vocabulary starts out with many words no dictionary knows. Instead of adding them one squiggle at a time, list them all, look for the real mistakes, and add the rest in one go.

Both ways below write to `.languagecheck/dictionary.txt`, unless [`dictionaries.add_to`](../reference/config-schema.md#dictionaries) says otherwise.

## In VS Code

1. Run **Language Check: Review Unknown Words** from the command palette. The panel lists the words of every document checked so far.
2. Press **Check whole workspace** to take in all files the [configuration](configuration.md) selects.
3. Tick the words that are right. Nothing is ticked at first.
4. Press **Add to dictionary**. It adds every ticked word, those the filter hides included.

The list has two groups. *Possible typos* are words used once or twice that are close to a known word; everything else is under *Probably real words*. The split is a guess, so read both.

Click a word to see where it is used. Another click goes to its next use.

### Ticking many words

| Action                       | What it does                                                    |
|------------------------------|-----------------------------------------------------------------|
| Click a box, Shift+click another | Ticks everything between them, across both groups           |
| Shift+click again            | Moves the end of that range                                     |
| Click further down, then Shift+click | Adds a second range to the first                        |
| Shift+Up, Shift+Down         | Extends the range from the keyboard                             |
| Ctrl+A (Cmd+A on macOS)      | Ticks all the words shown, or clears them when all are ticked  |
| Click a group's own box      | Ticks or clears the group                                       |

A range that starts by clearing a box clears the others too.

### Filtering

| Filter                      | Shows                                               |
|-----------------------------|-----------------------------------------------------|
| `autonomie`                 | Words that contain this                             |
| `count:>=3`                 | Words used at least three times                     |
| `file:drafts`               | Words in files with `drafts` in their path          |
| `file:docs/**`              | Words in files this [pattern](configuration.md#patterns) selects |
| `lang:de-DE`                | Words in text checked as German                     |
| `is:typo`                   | The possible typos                                  |
| `count:>=3 -file:drafts`    | Both conditions at once; `-` turns one around       |

Ticks stay when the filter changes, so you can filter, tick with Ctrl+A, and go on to the next filter.

`file:` looks for text in the path, and `files:` is the same filter. With a `*`, `?` or `{` in it, it is a pattern that means what it means in [`include`](configuration.md#patterns): `file:./chapters/**.typ` is every Typst file in `chapters` and below. A pattern with braces needs quotes, since a comma separates choices: `file:"**/*.{md,typ}"`.

The panel knows only the words of files that were checked. Under a `file:` filter it says how many files match and how many of those were not checked yet:

| Line under the filter | What it means |
|---|---|
| Files matching: 50, not checked yet: 48 | The words of 48 files are missing. **Check files: 48** checks just those; **Choose files...** lets you leave some out first. |
| Files matching: 3, all left out by the config: exclude | The files are there, but [`exclude`](configuration.md#exclude-patterns) turns them away. |
| No file that can be checked matches this filter. | The pattern has a typo, or the files are of a type that is not checked. |

### Leaving files out

**Choose files...** lists the files of the filter in their folders, all ticked. Clear the box of a file or a whole folder, then press **Check files**. That holds for this one check, unless you say otherwise with the two boxes:

| Box | What it does |
|---|---|
| **Use the config's exclude** (on) | Files your [`exclude`](configuration.md#exclude-patterns) turns away are listed with the pattern that does it, and cannot be ticked. Clear the box to check them this once; the configuration stays as it is. |
| **Save to config** (off) | Adds the files you cleared to the end of `exclude`, a whole folder as one pattern. What the list already has stays. Those files are then not checked in the editor either. |

- Some folders, such as `node_modules`, are left out whatever the boxes say. The dialog gives the number of files in them.
- With your `exclude` set aside, a check of more than 100 files gets a warning with the number.
- A file your `exclude` turns away and you tick is checked now and left out again next time. To check it always, remove its pattern with **Edit config**.

From the keyboard, Up and Down move through the list, Right and Left open and close a folder, and Space ticks.

### Checking only some files

The filter hides words; the files are still checked. To check only the files of a `file:` filter, press **Only check these files**. It writes them to `include` in the configuration, asks first if that would replace patterns you have there, and checks the files again.

While `include` or `exclude` limits the check, the panel says so above the list. **Edit config** opens the file, where you can change or remove the patterns.

## On the command line

List the words, delete the real mistakes from the list, and add the rest:

```bash
language-check dictionary unknown . --bare > words.txt
# edit words.txt
language-check dictionary add - < words.txt
```

Without `--bare` the list also has counts, files and suggestions. See [`dictionary unknown`](../reference/cli.md#dictionary-unknown) and [`dictionary add`](../reference/cli.md#dictionary-add).

## Words that inflect

An English word in `dictionary.txt` brings its plural, and that is a guess. When the guess is wrong, or for a German word, put it in the file of its language with a word that inflects the same way: `Zorbhaus/Haus` in `.languagecheck/dictionary.de.txt`. See [word lists for one language](../reference/config-schema.md#word-lists-for-one-language).
