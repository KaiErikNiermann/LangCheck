"""Judge the forms the shipped inflection rules generate against outside references.

Downloads the pinned references on first use, prints what is attested, rejected or unknown
per rule and word ending, and lists the forms added and removed since the previous run. A
measuring tool, not a gate: the exit status is 0 whatever it finds.
"""

from __future__ import annotations

import argparse
import logging
import shutil
import subprocess
import sys
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

from . import history, report
from .config import LANGUAGES, REPO, Language
from .fetch import FetchError, fetch, unpack
from .judge import Form, judge, parse_forms, unknown_to_all
from .words import (
    Lemma,
    dictionary_encoding,
    dictionary_stems,
    list_words,
    parse_unimorph,
)

log = logging.getLogger("inflection_audit")

CACHE = REPO / ".cache" / "inflection-audit"
MAX_SHOWN = 100_000


@dataclass(frozen=True)
class WordSet:
    """Words to inflect, and what the generator is told about where they come from."""

    name: str
    origin: str
    words: tuple[str, ...]


@dataclass(frozen=True)
class References:
    lemmas: dict[str, Lemma]
    dictionaries: tuple[Path, ...]


def positive(text: str) -> int:
    try:
        value = int(text)
    except ValueError:
        value = 0
    if not 1 <= value <= MAX_SHOWN:
        raise argparse.ArgumentTypeError(f"{text!r} is not a whole number from 1 to {MAX_SHOWN}")
    return value


def arguments(argv: Sequence[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="inflection_audit", description=__doc__)
    parser.add_argument("--language", choices=sorted(LANGUAGES), default="en")
    parser.add_argument(
        "--words",
        choices=("all", "bundled", "reference"),
        default="all",
        help="inflect the bundled lists, the dictionaries' stems, or both (default)",
    )
    parser.add_argument("--endings", type=positive, default=6, help="endings shown per rule")
    parser.add_argument("--examples", type=positive, default=5, help="examples per status")
    parser.add_argument("--changes", type=positive, default=40, help="changed forms listed")
    parser.add_argument(
        "--no-save",
        action="store_true",
        help="keep the previous run as the one to compare with",
    )
    return parser.parse_args(argv)


def references(language: Language) -> References:
    cache = CACHE / "refs"
    table = fetch(language.unimorph, cache)
    with table.open(encoding="utf-8") as handle:
        lemmas = parse_unimorph(handle, language.tags)
    return References(lemmas, tuple(unpack(d, cache) for d in language.dictionaries))


def reference_words(language: Language, refs: References) -> set[str]:
    words: set[str] = set()
    for dictionary in refs.dictionaries:
        encoding = dictionary_encoding(Path(f"{dictionary}.aff"))
        with Path(f"{dictionary}.dic").open(encoding=encoding) as handle:
            words |= dictionary_stems(handle, language.word_pattern)
    return words


def bundled_words(pattern: str) -> set[str]:
    words: set[str] = set()
    for path in sorted(REPO.glob(pattern)):
        words |= list_words(path.read_text(encoding="utf-8").splitlines())
    if not words:
        raise FileNotFoundError(f"no words in {REPO / pattern}")
    return words


def word_sets(choice: str, language: Language, refs: References) -> list[WordSet]:
    sets: list[WordSet] = []
    if choice in ("all", "bundled"):
        if language.bundled_lists:
            words = tuple(sorted(bundled_words(language.bundled_lists)))
            sets.append(WordSet("bundled", "bundled", words))
        elif choice == "bundled":
            raise ValueError("this language has no bundled lists; use --words reference")
    if choice in ("all", "reference"):
        words = tuple(sorted(reference_words(language, refs)))
        sets.append(WordSet("reference", "chosen", words))
    return sets


def generate(words: WordSet) -> list[Form]:
    """Run the shipped rules through the example binary."""
    run = subprocess.run(
        ["cargo", "run", "--release", "--quiet", "--example", "inflect-words", "--", words.origin],
        cwd=REPO / "rust-core",
        input="".join(f"{word}\n" for word in words.words),
        stdout=subprocess.PIPE,
        encoding="utf-8",
        check=True,
    )
    return parse_forms(run.stdout.splitlines())


def audit(words: WordSet, language: Language, refs: References, args: argparse.Namespace) -> None:
    log.info("generating forms of %d %s words", len(words.words), words.name)
    forms = generate(words)
    everything = [f.word for f in forms] + [f.form for f in forms]
    unattested = unknown_to_all(everything, refs.dictionaries)
    rows = judge(forms, refs.lemmas, unattested, language.form_slots)

    stored = CACHE / "runs" / f"{args.language}-{words.name}.tsv"
    before = history.load(stored)
    diff = None if before is None else history.difference(before, rows)
    if not args.no_save:
        history.save(stored, rows)
    out = [
        f"== {words.name} words ({args.language})",
        *report.render(rows, args.endings, args.examples),
        "",
        *history.render(diff, args.changes),
        f"every form and its verdict: {stored}" if not args.no_save else "run not saved",
        "",
    ]
    sys.stdout.write("".join(f"{line}\n" for line in out))
    sys.stdout.flush()


def main(argv: Sequence[str]) -> int:
    args = arguments(argv)
    logging.basicConfig(level=logging.INFO, format="inflection-audit: %(message)s")
    for tool in ("cargo", "hunspell"):
        if shutil.which(tool) is None:
            log.error("%s is not on PATH", tool)
            return 2
    language = LANGUAGES[args.language]
    try:
        refs = references(language)
        for words in word_sets(args.words, language, refs):
            audit(words, language, refs, args)
    except (FetchError, FileNotFoundError, ValueError) as error:
        log.error("%s", error)
        return 1
    except subprocess.CalledProcessError as error:
        log.error(
            "%s failed with status %d\n%s", error.cmd[0], error.returncode, error.stderr or ""
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
