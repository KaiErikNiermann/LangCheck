"""Download the pinned references: resumable, verified, and moved into place whole."""

from __future__ import annotations

import hashlib
import http.client
import logging
import os
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

from .config import Download, HunspellDictionary

log = logging.getLogger(__name__)

_TIMEOUT_S = 60
_PARTIAL_CONTENT = 206
_RANGE_NOT_SATISFIABLE = 416


class FetchError(RuntimeError):
    """A reference could not be downloaded or is not what was pinned."""


def sha256_of(path: Path) -> str:
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def _append_from(url: str, part: Path) -> None:
    """Fetch ``url`` into ``part``, continuing where an earlier attempt stopped."""
    have = part.stat().st_size if part.exists() else 0
    headers = {"User-Agent": "inflection-audit"}
    if have:
        headers["Range"] = f"bytes={have}-"
    request = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=_TIMEOUT_S) as response:
            # A server that ignores Range sends the whole file again.
            mode = "ab" if response.status == _PARTIAL_CONTENT else "wb"
            expected = response.headers.get("Content-Length")
            received = 0
            with part.open(mode) as handle:
                while chunk := response.read(1 << 16):
                    received += handle.write(chunk)
            # A dropped connection ends the body without an error; keep what arrived.
            if expected is not None and received < int(expected):
                raise OSError(f"connection closed after {received} of {expected} bytes")
    except urllib.error.HTTPError as error:
        # The partial file is already complete (or longer); the checksum decides.
        if not (have and error.code == _RANGE_NOT_SATISFIABLE):
            raise


def fetch(download: Download, directory: Path) -> Path:
    """The verified file for ``download``, fetched only if not already there."""
    directory.mkdir(parents=True, exist_ok=True)
    target = directory / download.name
    if target.exists():
        if sha256_of(target) == download.sha256:
            return target
        log.warning("%s does not match its checksum, downloading it again", target)
        target.unlink()
    part = target.with_name(f"{target.name}.part")
    log.info("downloading %s", download.url)
    try:
        _append_from(download.url, part)
    except (OSError, http.client.HTTPException) as error:
        raise FetchError(f"{download.url}: {error}; run again to resume") from error
    found = sha256_of(part)
    if found != download.sha256:
        part.unlink()
        raise FetchError(f"{download.url}: SHA-256 is {found}, expected {download.sha256}")
    os.replace(part, target)
    return target


def unpack(dictionary: HunspellDictionary, directory: Path) -> Path:
    """The path of the dictionary without extension, as ``hunspell -d`` takes it."""
    archive = fetch(dictionary.archive, directory)
    out = directory / archive.stem
    out.mkdir(exist_ok=True)
    with zipfile.ZipFile(archive) as bundle:
        for suffix in (".dic", ".aff"):
            member = dictionary.stem + suffix
            # Rewritten from the verified archive each time, so an edited copy cannot linger.
            part = out / f"{member}.part"
            part.write_bytes(bundle.read(member))
            os.replace(part, out / member)
    return out / dictionary.stem
