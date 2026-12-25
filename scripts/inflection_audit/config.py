"""Which references judge which language, pinned by URL and SHA-256.

Another language is another ``Language`` entry in ``LANGUAGES``; nothing else in the package
names English.
"""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]


@dataclass(frozen=True)
class Download:
    name: str
    url: str
    sha256: str


@dataclass(frozen=True)
class HunspellDictionary:
    """A zip holding ``<stem>.dic`` and ``<stem>.aff``."""

    archive: Download
    stem: str


@dataclass(frozen=True)
class FormSlots:
    """The UniMorph slots a generated form ending in ``suffix`` would fill."""

    suffix: str
    slots: tuple[str, ...]


@dataclass(frozen=True)
class Language:
    unimorph: Download
    dictionaries: tuple[HunspellDictionary, ...]
    # UniMorph tag -> slot name. Tags not listed only show that the lemma is known.
    tags: Mapping[str, str]
    # First matching suffix wins; an empty suffix is the default and comes last.
    form_slots: tuple[FormSlots, ...]
    # What a dictionary stem must look like to be fed to the generator.
    word_pattern: str
    # Word lists shipped with the checker, relative to the repository root.
    bundled_lists: str | None


_SCOWL_VERSION = "2026.02.25"
_SCOWL_URL = f"https://downloads.sourceforge.net/project/wordlist/speller/{_SCOWL_VERSION}"


def _scowl(variant: str, sha256: str) -> HunspellDictionary:
    stem = f"{variant}-large"
    name = f"hunspell-{stem}-{_SCOWL_VERSION}.zip"
    return HunspellDictionary(Download(name, f"{_SCOWL_URL}/{name}", sha256), stem)


_UNIMORPH_ENG = "66e0e9e8e2dcd196da081a25a48e5c1fe3d8b49b"

LANGUAGES: Mapping[str, Language] = {
    "en": Language(
        unimorph=Download(
            f"unimorph-eng-{_UNIMORPH_ENG[:7]}.tsv",
            f"https://raw.githubusercontent.com/unimorph/eng/{_UNIMORPH_ENG}/eng",
            "20a191cefdc7cad6fa74b00f49d6f658684f17b14541aae372e5a3d5a8c15c67",
        ),
        dictionaries=(
            _scowl("en_US", "06ab5a2a12c29033f100988d3b0a5e53dcad40bf2473ccb78270619d1da99321"),
            _scowl("en_GB", "704a49438a3a9d4f11cd76db433a6b230b9ce8770ee13fa28700052c4517ddc1"),
        ),
        tags={
            "N;PL": "pl",
            "V;PRS;3;SG": "3sg",
            "V;PST": "past",
            "V;V.PTCP;PST": "past",
            "V;V.PTCP;PRS": "ing",
        },
        form_slots=(
            FormSlots("ing", ("ing",)),
            FormSlots("ed", ("past",)),
            FormSlots("", ("pl", "3sg")),
        ),
        word_pattern=r"[a-z]{3,}",
        bundled_lists="rust-core/dictionaries/bundled/*.txt",
    ),
}
