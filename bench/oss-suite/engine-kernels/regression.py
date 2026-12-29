"""Screen randomized engine launches against the in-run Control build."""
import argparse
import csv
import math
from pathlib import Path
from statistics import median

from report import NAMES, WORKLOADS, read


def compare(paths, limit, min_rounds=21, double_fast=False):
    if not math.isfinite(limit) or limit < 0 or min_rounds < 1:
        raise ValueError("expected a finite nonnegative tolerance and positive round count")
    if len(paths) < 3:
        raise ValueError("need at least three independent launches")
    changes = {key: [] for key in WORKLOADS}
    launches = set()
    repetitions = {}
    for path in paths:
        # Validate the entire peer matrix, ordering and fallback counters first.
        run = read(path, False, min_rounds, (*NAMES[:-1], "Control", "Arvel"), double_fast)
        with path.open(newline="") as stream:
            rows = list(csv.DictReader(stream))
        signature = tuple(sorted((r["batch"], int(r["round"]), int(r["position"]),
                                  r["language"], int(r["elapsed_ns"])) for r in rows))
        if signature in launches:
            raise ValueError(f"{path}: repeated launch data")
        launches.add(signature)
        for row in rows:
            key, reps = row["batch"], int(row["reps"])
            if repetitions.setdefault(key, reps) != reps:
                raise ValueError(f"{path}: inconsistent repetitions for {key}")
        for key, values in run.items():
            control, current = values[-2:]
            changes[key].append(100 * (current - control) / control)
    return {key: (median(deltas), sum(d > limit for d in deltas))
            for key, deltas in changes.items()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--limit-percent", required=True, type=float)
    parser.add_argument("--double-fast", action="store_true")
    parser.add_argument("--min-rounds", default=21, type=int)
    parser.add_argument("paths", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        results = compare(args.paths, args.limit_percent, args.min_rounds, args.double_fast)
    except (ValueError, OSError, KeyError) as error:
        parser.error(str(error))
    print("engine\tmedian_change_percent\tover_limit\tlaunches")
    for key, (delta, count) in results.items():
        print(f"{key}\t{delta:+.3f}\t{count}\t{len(args.paths)}")
    raise SystemExit(int(any(count * 2 > len(args.paths) for _, count in results.values())))
