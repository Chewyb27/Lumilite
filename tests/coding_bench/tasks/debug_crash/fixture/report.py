"""Summarise web server logs: requests and average response time per status code.

    python report.py logs/
"""
import os
import sys
from collections import defaultdict


def parse_line(line):
    # 2026-12-01T10:00:00 GET /path 200 123ms
    parts = line.split()
    status = int(parts[3])
    ms = int(parts[4][:-2])
    return status, ms


def summarise(folder):
    totals = defaultdict(lambda: [0, 0])
    for name in sorted(os.listdir(folder)):
        with open(os.path.join(folder, name)) as f:
            for line in f:
                status, ms = parse_line(line)
                totals[status][0] += 1
                totals[status][1] += ms
    return totals


def main(folder):
    totals = summarise(folder)
    for status in sorted(totals):
        n, ms = totals[status]
        print(f"{status}: {n} requests, avg {ms / n:.1f} ms")


if __name__ == "__main__":
    main(sys.argv[1])
