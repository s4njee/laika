#!/usr/bin/env python3
"""Fetch the versioned CC0 RAW fixtures and verify each SHA-256."""
import concurrent.futures
import hashlib
import pathlib
import shutil
import socket
import sys
import tempfile
import time
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "tests/fixtures/raw/samples.tsv"


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def fetch(entry, destination):
    name, expected, url, _, _ = entry
    path = destination / name
    if path.is_file() and digest(path) == expected:
        return name
    for attempt in range(3):
        temporary = None
        try:
            with tempfile.NamedTemporaryFile(dir=destination, delete=False) as target:
                temporary = pathlib.Path(target.name)
                request = urllib.request.Request(url, headers={"User-Agent": "Laika RAW fixture tests"})
                with urllib.request.urlopen(request, timeout=90) as source:
                    shutil.copyfileobj(source, target)
            if digest(temporary) != expected:
                raise ValueError(f"SHA-256 mismatch for {name}")
            temporary.replace(path)
            return name
        except (urllib.error.URLError, socket.timeout):
            if attempt == 2:
                raise
            time.sleep(2 ** attempt)
        finally:
            if temporary is not None:
                temporary.unlink(missing_ok=True)


def main():
    destination = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/raw-fixtures"
    destination.mkdir(parents=True, exist_ok=True)
    entries = [line.split("\t") for line in MANIFEST.read_text().splitlines() if line and not line.startswith("#")]
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        for name in pool.map(lambda entry: fetch(entry, destination), entries):
            print(f"Verified {name}")


if __name__ == "__main__":
    main()
