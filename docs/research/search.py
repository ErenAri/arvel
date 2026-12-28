"""Search local paper notes or reproduce descriptive paired round counts."""
import argparse
import csv
import sqlite3
import sys
from collections import defaultdict
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOGS = HERE.parents[1] / "bench/oss-suite/engine-kernels/measurements"


def search(terms):
    db = sqlite3.connect(":memory:")
    db.execute("CREATE VIRTUAL TABLE papers USING fts5(topic, notes)")
    for section in (HERE / "README.md").read_text(encoding="utf-8").split("\n## ")[1:]:
        topic, notes = section.strip().split("\n", 1)
        db.execute("INSERT INTO papers VALUES (?, ?)", (topic, notes.strip()))
    query = " AND ".join('"' + t.replace('"', '""') + '"' for t in terms)
    rows = db.execute("SELECT topic, notes FROM papers WHERE papers MATCH ? ORDER BY rank", (query,))
    for topic, notes in rows:
        print(f"## {topic}\n\n{notes}\n")
    db.close()


def rounds(logs=LOGS):
    totals = defaultdict(lambda: [0, 0, 0])
    for i in range(1, 4):
        groups = defaultdict(dict)
        with (logs / f"run{i}.csv").open(newline="") as f:
            for row in csv.DictReader(f):
                group = groups[row["batch"], int(row["round"])]
                name = row["language"]
                if name in group:
                    raise ValueError("duplicate measurement")
                group[name] = Fraction(int(row["elapsed_ns"]), int(row["reps"]))
        batches = ("Redis", "DuckDB", "llama.cpp", "Zstandard")
        if set(groups) != {(b, r) for b in batches for r in range(1, 22)}:
            raise ValueError("missing or unexpected rounds")
        for (batch, _), times in groups.items():
            if set(times) != {"Stock", "C", "Cpp", "Rust", "Zig", "Arvel"}:
                raise ValueError("incomplete comparison")
            candidate = times.pop("Arvel")
            totals[batch][0] += candidate < times["Stock"]
            totals[batch][1] += candidate < min(times.values())
            totals[batch][2] += 1
    for name, (stock, all_peers, count) in totals.items():
        print(f"{name}  vs stock {stock}/{count}  vs all {all_peers}/{count}")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("terms", nargs="*")
    parser.add_argument("--rounds", action="store_true")
    parser.add_argument("--logs", type=Path, default=LOGS, help="directory with run1.csv through run3.csv")
    args = parser.parse_args()
    if args.rounds:
        rounds(args.logs)
    elif args.terms:
        search(args.terms)
    else:
        parser.print_help()
