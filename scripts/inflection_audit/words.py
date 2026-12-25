"""Read the word lists to inflect and the UniMorph table."""

from __future__ import annotations

import re
from collections.abc import Iterable, Mapping
from dataclasses import dataclass, field
from pathlib import Path


@dataclass
class Lemma:
    """What UniMorph lists for one word."""

    forms: dict[str, set[str]] = field(default_factory=dict[str, set[str]])


def parse_unimorph(lines: Iterable[str], tags: Mapping[str, str]) -> dict[str, Lemma]:
    """``lemma<TAB>form<TAB>tag`` lines; extra columns are ignored, blank lines skipped."""
    table: dict[str, Lemma] = {}
    for number, line in enumerate(lines, 1):
        if not line.strip():
            continue
        fields = line.rstrip("\n").split("\t")
        if len(fields) < 3:
            raise ValueError(f"UniMorph line {number} has {len(fields)} columns, not 3: {line!r}")
        lemma, form, tag = fields[:3]
        entry = table.setdefault(lemma, Lemma())
        if slot := tags.get(tag):
            entry.forms.setdefault(slot, set()).add(form)
    return table


def dictionary_encoding(aff: Path) -> str:
    """The ``SET`` line of a Hunspell affix file; Hunspell's default is Latin-1."""
    with aff.open("rb") as handle:
        for line in handle:
            fields = line.split()
            if len(fields) == 2 and fields[0].lstrip(b"\xef\xbb\xbf") == b"SET":
                return fields[1].decode("ascii")
    return "ISO8859-1"


def dictionary_stems(lines: Iterable[str], pattern: str) -> set[str]:
    """The stems of a ``.dic`` file's lines; the first line is the item count."""
    word = re.compile(pattern)
    stems = (line.split("/")[0].strip() for number, line in enumerate(lines) if number)
    return {stem for stem in stems if word.fullmatch(stem)}


def list_words(lines: Iterable[str]) -> set[str]:
    """The entries of a bundled word list, lower-cased, without comments."""
    stripped = (line.strip() for line in lines)
    return {line.lower() for line in stripped if line and not line.startswith("#")}
