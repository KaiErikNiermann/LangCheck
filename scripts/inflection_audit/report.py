"""Group judged forms by the rule that made them and by the word's ending."""

from __future__ import annotations

from collections import Counter, defaultdict
from collections.abc import Sequence
from os.path import commonprefix

from .judge import REJECTED, Judged, Status, status_of

_ENDING = 3


def rule_of(word: str, form: str) -> str:
    """The change from word to form: ``+s``, ``-y +ies``, ``-e +ing``."""
    keep = len(commonprefix((word, form)))
    removed, added = word[keep:], form[keep:]
    return f"-{removed} +{added}" if removed else f"+{added}"


def sample(items: Sequence[str], count: int) -> list[str]:
    """``count`` items spread evenly over ``items``, the same ones every run."""
    if len(items) <= count:
        return list(items)
    return [items[i * len(items) // count] for i in range(count)]


def _counts(rows: Sequence[Judged]) -> str:
    found = Counter(status_of(row.verdict) for row in rows)
    return ", ".join(f"{found[status]} {status}" for status in Status)


def _examples(rows: Sequence[Judged], count: int) -> list[str]:
    out: list[str] = []
    for status in Status:
        forms = sorted(row.form for row in rows if status_of(row.verdict) is status)
        if forms:
            out.append(f"      {status:8} {' '.join(sample(forms, count))}")
    return out


def _totals(rows: Sequence[Judged]) -> list[str]:
    verdicts = Counter(row.verdict for row in rows)
    words = len({row.word for row in rows})
    detail = ", ".join(f"{verdict} {verdicts[verdict]}" for verdict in REJECTED)
    harper = sum(status_of(r.verdict) is Status.REJECTED and not r.harper_accepts for r in rows)
    return [
        f"{len(rows)} forms of {words} words: {_counts(rows)}",
        f"rejected: {detail}; {harper} of them Harper rejects without us",
    ]


def render(rows: Sequence[Judged], endings: int, examples: int) -> list[str]:
    """Totals, then each rule with its ``endings`` most rejected word endings."""
    rules: defaultdict[str, list[Judged]] = defaultdict(list)
    for row in rows:
        rules[rule_of(row.word, row.form)].append(row)
    out = _totals(rows)
    for rule, members in sorted(rules.items(), key=lambda item: (-len(item[1]), item[0])):
        out += ["", f"rule {rule}: {len(members)} forms: {_counts(members)}"]
        by_ending: defaultdict[str, list[Judged]] = defaultdict(list)
        for row in members:
            by_ending[row.word[-_ENDING:]].append(row)
        ranked = sorted(by_ending.items(), key=lambda item: _rank(item[0], item[1]))
        for ending, group in ranked[:endings]:
            out.append(f"  -{ending}: {_counts(group)}")
            out += _examples(group, examples)
        if len(ranked) > endings:
            out.append(f"  (endings not shown: {len(ranked) - endings})")
    return out


def _rank(ending: str, rows: Sequence[Judged]) -> tuple[int, int, str]:
    rejected = sum(status_of(row.verdict) is Status.REJECTED for row in rows)
    return (-rejected, -len(rows), ending)
