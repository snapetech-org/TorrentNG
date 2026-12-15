#!/usr/bin/env python3
"""Attribute ranges of executable pages in --pages snapshots to ELF symbols.

This offline Linux diagnostic requires an exact, unstripped matching binary
and GNU binutils. Resident code is not necessarily executed. Alias bytes are
assigned to the first symbol by address, then by descending size and name.
"""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import subprocess


def executable_segments(headers):
    for line in headers.splitlines():
        fields = line.split()
        if len(fields) >= 8 and fields[0] == "LOAD" and "E" in "".join(fields[6:-1]):
            offset, address, length = (int(fields[i], 16) for i in (1, 2, 4))
            yield address, address + length, offset


def symbol_spans(symbols, segments):
    spans = []
    for line in symbols.splitlines():
        fields = line.split(maxsplit=3)
        if len(fields) != 4 or fields[2] not in ("T", "t"):
            continue
        start, size = int(fields[0], 16), int(fields[1], 16)
        for lo, hi, offset in segments:
            if lo <= start < hi and size > 0:
                spans.append((offset + start - lo, offset + min(start + size, hi) - lo, fields[3]))
                break
    frontier = 0
    for lo, hi, name in sorted(spans, key=lambda item: (item[0], -item[1], item[2])):
        if hi > frontier:
            yield max(lo, frontier), hi, name
            frontier = hi


def coverage(pages, symbols):
    size = pages["page_size"]
    first = {p: labels[0] for start, count, labels in pages["file_page_runs"]
             for p in range(start, start + count)}
    if len(first) != pages["distinct_pages"]:
        raise ValueError("Inconsistent page runs")
    counters = {phase: Counter() for phase in pages["samples"]}
    largest = {phase: Counter() for phase in counters}
    for lo, hi, name in symbols:
        # A generically instantiated function may mention many crates.
        # Use its first concrete crate path as a grouping aid only.
        match = re.search(r"\b([a-z][a-z0-9_]*)::", name)
        component = match[1] if match else "other"
        for page in range(lo // size, (hi - 1) // size + 1):
            if page in first:
                amount = min(hi, (page + 1) * size) - max(lo, page * size)
                counters[first[page]][component] += amount
                largest[first[page]][name] += amount
    return {phase: dict(new_pages=pages["samples"][phase]["new_pages"],
                        symbol_bytes=sum(totals.values()), by_component=totals.most_common(12),
                        largest_symbols=[(name[:240], count) for name, count in largest[phase].most_common(8)])
            for phase, totals in counters.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("trace", type=Path, help="A single JSON result from native_seed_trace.py --pages")
    args = parser.parse_args()
    record = json.loads(args.trace.read_text())
    binary = args.binary.resolve(strict=True)
    with binary.open("rb") as handle:
        digest = hashlib.file_digest(handle, "sha256").hexdigest()
    if not record.get("pages") or digest != record["binary_sha256"]:
        parser.error("Missing page data or mismatch between ELF and trace")
    headers = subprocess.check_output(["readelf", "-lW", binary], text=True)
    names = subprocess.check_output(["nm", "-nS", "--demangle=rust", binary], text=True)
    spans = list(symbol_spans(names, list(executable_segments(headers))))
    if not spans:
        parser.error("No text symbols found")
    print(json.dumps(dict(binary_sha256=digest, coverage=coverage(record["pages"], spans)), sort_keys=True))


if __name__ == "__main__":
    main()
