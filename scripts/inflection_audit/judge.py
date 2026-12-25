"""Decide what the references say about each generated form."""

from __future__ import annotations

import subprocess
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path

from .config import FormSlots
from .words import Lemma


class Verdict(StrEnum):
    ATTESTED = "attested"
    # Rejected: a reference knows the word, but not this form of it.
    CONFLICT = "conflict"  # UniMorph lists another form for the slot
    NO_SLOT = "noslot"  # UniMorph knows the word, but no form of this kind
    UNLISTED = "unlisted"  # only the dictionaries know the word
    # No reference knows the word or the form.
    UNKNOWN = "unknown"


class Status(StrEnum):
    ATTESTED = "attested"
    REJECTED = "rejected"
    UNKNOWN = "unknown"


REJECTED = (Verdict.CONFLICT, Verdict.NO_SLOT, Verdict.UNLISTED)


def status_of(verdict: Verdict) -> Status:
    if verdict in REJECTED:
        return Status.REJECTED
    return Status.ATTESTED if verdict is Verdict.ATTESTED else Status.UNKNOWN


@dataclass(frozen=True)
class Form:
    """One line of the generator's output."""

    word: str
    form: str
    harper_accepts: bool


@dataclass(frozen=True)
class Judged:
    word: str
    form: str
    harper_accepts: bool
    verdict: Verdict


def parse_forms(lines: Iterable[str]) -> list[Form]:
    """``word<TAB>form<TAB>Harper has word<TAB>Harper has form``."""
    forms: list[Form] = []
    for line in lines:
        fields = line.rstrip("\n").split("\t")
        if len(fields) != 4 or fields[3] not in ("0", "1"):
            raise ValueError(f"not a line of inflect-words: {line!r}")
        forms.append(Form(fields[0], fields[1], fields[3] == "1"))
    return forms


def slots_for(form: str, form_slots: Sequence[FormSlots]) -> tuple[str, ...]:
    return next(rule.slots for rule in form_slots if form.endswith(rule.suffix))


def judge(
    forms: Iterable[Form],
    lemmas: Mapping[str, Lemma],
    unattested: frozenset[str],
    form_slots: Sequence[FormSlots],
) -> list[Judged]:
    """``unattested`` holds the words and forms no dictionary accepts."""

    def verdict(item: Form) -> Verdict:
        lemma = lemmas.get(item.word)
        listed: set[str] = set()
        if lemma:
            for slot in slots_for(item.form, form_slots):
                listed |= lemma.forms.get(slot, set())
        if item.form not in unattested or item.form in listed:
            return Verdict.ATTESTED
        if listed:
            return Verdict.CONFLICT
        if lemma:
            return Verdict.NO_SLOT
        return Verdict.UNKNOWN if item.word in unattested else Verdict.UNLISTED

    return [Judged(f.word, f.form, f.harper_accepts, verdict(f)) for f in forms]


def unknown_to_all(words: Iterable[str], dictionaries: Sequence[Path]) -> frozenset[str]:
    """The words that every one of the Hunspell ``dictionaries`` rejects."""
    text = "".join(f"{word}\n" for word in sorted(set(words)))
    unknown: frozenset[str] | None = None
    for dictionary in dictionaries:
        run = subprocess.run(
            ["hunspell", "-i", "utf-8", "-d", str(dictionary), "-l"],
            input=text,
            capture_output=True,
            encoding="utf-8",
            check=True,
        )
        rejected = frozenset(run.stdout.splitlines())
        unknown = rejected if unknown is None else unknown & rejected
    if unknown is None:
        raise ValueError("no dictionary to check against")
    return unknown
