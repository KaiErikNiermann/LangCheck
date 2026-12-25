"""Parsing, judging, reporting and diffing on inline fixtures; no network, cargo or hunspell."""

from __future__ import annotations

import contextlib
import hashlib
import io
import tempfile
import unittest
import urllib.request
import zipfile
from collections.abc import Callable
from pathlib import Path
from unittest import mock

from inflection_audit import history, report
from inflection_audit.__main__ import arguments
from inflection_audit.config import LANGUAGES, Download, HunspellDictionary
from inflection_audit.fetch import FetchError, fetch, unpack
from inflection_audit.judge import Form, Judged, Verdict, judge, parse_forms
from inflection_audit.words import (
    dictionary_encoding,
    dictionary_stems,
    list_words,
    parse_unimorph,
)

ENGLISH = LANGUAGES["en"]
UNIMORPH = [
    "cat\tcats\tN;PL\n",
    "child\tchildren\tN;PL\n",
    "red\treddest\tADJ;SPRL\n",
    "\n",
]


def judged(word: str, form: str, verdict: Verdict = Verdict.ATTESTED) -> Judged:
    return Judged(word, form, False, verdict)


class Parsing(unittest.TestCase):
    def test_unimorph_keeps_listed_slots_and_every_lemma(self) -> None:
        table = parse_unimorph(UNIMORPH, ENGLISH.tags)
        self.assertEqual(table["cat"].forms, {"pl": {"cats"}})
        self.assertEqual(table["red"].forms, {})

    def test_a_short_unimorph_line_is_an_error(self) -> None:
        with self.assertRaisesRegex(ValueError, "line 1"):
            parse_unimorph(["cat\tcats\n"], ENGLISH.tags)

    def test_stems_skip_the_count_flags_and_capitals(self) -> None:
        lines = ["4\n", "cat/SM\n", "Paris\n", "ox\n", "dog\n"]
        self.assertEqual(dictionary_stems(lines, ENGLISH.word_pattern), {"cat", "dog"})

    def test_another_language_brings_its_own_pattern(self) -> None:
        stems = dictionary_stems(["1\n", "Äpfel/N\n"], r"[A-ZÄÖÜ][a-zäöüß]+")
        self.assertEqual(stems, {"Äpfel"})

    def test_the_affix_file_names_the_encoding(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            aff = Path(directory, "x.aff")
            aff.write_bytes(b"# comment\nSET UTF-8\n")
            self.assertEqual(dictionary_encoding(aff), "UTF-8")
            aff.write_bytes(b"TRY abc\n")
            self.assertEqual(dictionary_encoding(aff), "ISO8859-1")

    def test_word_lists_drop_comments_and_case(self) -> None:
        self.assertEqual(list_words(["# x", "", " Rust "]), {"rust"})

    def test_generator_lines(self) -> None:
        self.assertEqual(parse_forms(["cat\tcats\t1\t0\n"]), [Form("cat", "cats", False)])
        with self.assertRaises(ValueError):
            parse_forms(["cat\tcats\n"])


class Judging(unittest.TestCase):
    def verdict(self, word: str, form: str, *unattested: str) -> Verdict:
        table = parse_unimorph(UNIMORPH, ENGLISH.tags)
        forms = [Form(word, form, False)]
        return judge(forms, table, frozenset(unattested), ENGLISH.form_slots)[0].verdict

    def test_each_verdict(self) -> None:
        self.assertEqual(self.verdict("dog", "dogs"), Verdict.ATTESTED)
        # UniMorph alone is enough to attest.
        self.assertEqual(self.verdict("cat", "cats", "cats"), Verdict.ATTESTED)
        self.assertEqual(self.verdict("child", "childs", "childs"), Verdict.CONFLICT)
        self.assertEqual(self.verdict("red", "reds", "reds"), Verdict.NO_SLOT)
        self.assertEqual(self.verdict("dog", "dogs", "dogs"), Verdict.UNLISTED)
        self.assertEqual(self.verdict("orq", "orqs", "orq", "orqs"), Verdict.UNKNOWN)

    def test_the_slot_follows_the_form(self) -> None:
        # `cat` has a plural listed, which says nothing about its past.
        self.assertEqual(self.verdict("cat", "cated", "cated"), Verdict.NO_SLOT)


class Reporting(unittest.TestCase):
    def test_rules(self) -> None:
        self.assertEqual(report.rule_of("cat", "cats"), "+s")
        self.assertEqual(report.rule_of("body", "bodies"), "-y +ies")
        self.assertEqual(report.rule_of("rate", "rating"), "-e +ing")

    def test_samples_are_spread_and_stable(self) -> None:
        self.assertEqual(report.sample("abcdef", 3), ["a", "c", "e"])
        self.assertEqual(report.sample("ab", 3), ["a", "b"])

    def test_classes_count_and_show_each_status(self) -> None:
        rows = [
            judged("cat", "cats"),
            judged("red", "reds", Verdict.NO_SLOT),
            judged("orq", "orqs", Verdict.UNKNOWN),
        ]
        out = "\n".join(report.render(rows, endings=2, examples=1))
        self.assertIn("rule +s: 3 forms: 1 attested, 1 rejected, 1 unknown", out)
        self.assertIn("-red: 0 attested, 1 rejected, 0 unknown", out)
        self.assertIn("(endings not shown: 1)", out)


class History(unittest.TestCase):
    def test_first_run_has_nothing_to_compare_with(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            self.assertIsNone(history.load(Path(directory, "run.tsv")))
        self.assertIn("nothing to compare", history.render(None, 5)[0])

    def test_round_trip_and_difference(self) -> None:
        before = [judged("cat", "cats"), judged("child", "childs", Verdict.CONFLICT)]
        after = [judged("cat", "cats", Verdict.UNKNOWN), judged("child", "children")]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory, "run.tsv")
            history.save(path, before)
            stored = history.load(path)
        assert stored is not None
        diff = history.difference(stored, after)
        self.assertEqual([r.form for r in diff.added], ["children"])
        self.assertEqual([r.form for r in diff.removed], ["childs"])
        self.assertEqual(
            history.render(diff, 5),
            [
                "since the previous run: 1 added, 1 removed",
                "  + child -> children (attested)",
                "  - child -> childs (conflict)",
            ],
        )

    def test_same_forms_are_no_difference(self) -> None:
        rows = [judged("cat", "cats")]
        lines = history.render(history.difference(rows, rows), 5)
        self.assertEqual(lines, ["no difference from the previous run"])


class Response(io.BytesIO):
    def __init__(self, body: bytes, length: int, status: int) -> None:
        super().__init__(body)
        self.headers = {"Content-Length": str(length)}
        self.status = status


class Fetching(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def download(self, content: bytes, digest_of: bytes | None = None) -> Download:
        source = self.root / "source"
        source.write_bytes(content)
        digest = hashlib.sha256(content if digest_of is None else digest_of).hexdigest()
        return Download("file.zip", source.as_uri(), digest)

    def test_a_verified_file_is_not_fetched_again(self) -> None:
        pin = self.download(b"data")
        fetch(pin, self.root / "cache")
        (self.root / "source").unlink()
        self.assertEqual(fetch(pin, self.root / "cache").read_bytes(), b"data")

    def test_a_wrong_checksum_leaves_nothing_behind(self) -> None:
        pin = self.download(b"data", digest_of=b"other")
        with self.assertRaises(FetchError):
            fetch(pin, self.root / "cache")
        self.assertEqual(list((self.root / "cache").iterdir()), [])

    def test_an_interrupted_download_is_resumed(self) -> None:
        pin = Download(
            "file.zip", "https://invalid.test/file.zip", hashlib.sha256(b"data").hexdigest()
        )
        ranges: list[str | None] = []

        def serve(body: bytes, length: int, status: int) -> Callable[..., Response]:
            def urlopen(request: urllib.request.Request, timeout: float) -> Response:
                ranges.append(request.get_header("Range"))
                return Response(body, length, status)

            return urlopen

        dropped = mock.patch("urllib.request.urlopen", serve(b"da", 4, 200))
        with dropped, self.assertRaisesRegex(FetchError, "2 of 4 bytes"):
            fetch(pin, self.root / "cache")
        with mock.patch("urllib.request.urlopen", serve(b"ta", 2, 206)):
            self.assertEqual(fetch(pin, self.root / "cache").read_bytes(), b"data")
        self.assertEqual(ranges, [None, "bytes=2-"])

    def test_a_dictionary_is_unpacked_from_its_archive(self) -> None:
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, "w") as bundle:
            bundle.writestr("xx.dic", "1\ncat\n")
            bundle.writestr("xx.aff", "SET UTF-8\n")
        pin = HunspellDictionary(self.download(archive.getvalue()), "xx")
        stem = unpack(pin, self.root / "cache")
        self.assertEqual(Path(f"{stem}.dic").read_text(), "1\ncat\n")


class Options(unittest.TestCase):
    def test_sensible_values(self) -> None:
        self.assertEqual(arguments(["--examples", "3"]).examples, 3)

    def test_nonsense_is_refused(self) -> None:
        for argv in (
            ["--examples", "0"],
            ["--endings", "-1"],
            ["--changes", "x"],
            ["--words", "?"],
        ):
            quiet = contextlib.redirect_stderr(io.StringIO())
            with self.subTest(argv=argv), quiet, self.assertRaises(SystemExit):
                arguments(argv)


if __name__ == "__main__":
    unittest.main()
