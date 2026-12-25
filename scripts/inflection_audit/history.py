"""Keep each run's forms, and say what changed since the last one."""

from __future__ import annotations

import os
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

from .judge import Judged, Verdict


@dataclass(frozen=True)
class Difference:
    added: tuple[Judged, ...]
    removed: tuple[Judged, ...]


def save(path: Path, rows: Sequence[Judged]) -> None:
    """Replace the stored run, never leaving half a file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    part = path.with_name(f"{path.name}.part")
    lines = sorted(f"{r.word}\t{r.form}\t{int(r.harper_accepts)}\t{r.verdict}\n" for r in rows)
    part.write_text("".join(lines), encoding="utf-8")
    os.replace(part, path)


def load(path: Path) -> list[Judged] | None:
    """The stored run, or ``None`` when there has been none."""
    if not path.exists():
        return None
    rows: list[Judged] = []
    with path.open(encoding="utf-8") as handle:
        for line in handle:
            word, form, harper, verdict = line.rstrip("\n").split("\t")
            rows.append(Judged(word, form, harper == "1", Verdict(verdict)))
    return rows


def difference(before: Sequence[Judged], after: Sequence[Judged]) -> Difference:
    """By (word, form): a changed verdict is not a changed form."""
    old = {(r.word, r.form): r for r in before}
    new = {(r.word, r.form): r for r in after}
    return Difference(
        added=tuple(new[key] for key in sorted(new.keys() - old.keys())),
        removed=tuple(old[key] for key in sorted(old.keys() - new.keys())),
    )


def render(diff: Difference | None, limit: int) -> list[str]:
    if diff is None:
        return ["no previous run: nothing to compare with"]
    if not diff.added and not diff.removed:
        return ["no difference from the previous run"]
    out = [f"since the previous run: {len(diff.added)} added, {len(diff.removed)} removed"]
    for sign, rows in (("+", diff.added), ("-", diff.removed)):
        out += [f"  {sign} {r.word} -> {r.form} ({r.verdict})" for r in rows[:limit]]
        if len(rows) > limit:
            out.append(f"  {sign} ({len(rows) - limit} more)")
    return out
