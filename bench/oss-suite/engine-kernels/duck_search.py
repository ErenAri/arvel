"""Test whether the original DuckDB instr result holds across search strings."""
import argparse
import csv
from pathlib import Path
import random
from statistics import median
import time

from run import Engines, NAMES, source_data


NEEDLES = ('return ', 'if', 'redis', 'server.', 'typedef', 'unsigned long',
           'aaaaaaaa', 'no_such_identifier_7841')


def trial(work, output, seed, rounds):
    engines = Engines(work)
    import duckdb
    raw = source_data(work)
    pieces = [raw[i:i+1024].decode('utf8', 'replace') for i in range(0, len(raw), 1024)]
    expected = {s: [(piece.find(s) + 1,) for piece in pieces] for s in NEEDLES}
    hits = {s: sum(p > 0 for p, in positions) for s, positions in expected.items()}
    rng = random.Random(seed)
    rows = []
    with duckdb.connect(config={'threads': 1}) as db:
        db.execute('CREATE TABLE files(pos INTEGER, code VARCHAR)')
        db.executemany('INSERT INTO files VALUES (?,?)', list(enumerate(pieces)))
        query = 'SELECT instr(code, ?) FROM files ORDER BY pos'
        for r in range(rounds + 1):
            for needle in rng.sample(NEEDLES, len(NEEDLES)):
                for pos, name in enumerate(rng.sample(NAMES, len(NAMES))):
                    engines.choose(name)
                    start = time.perf_counter_ns()
                    result = db.execute(query, [needle]).fetchall()
                    elapsed = time.perf_counter_ns() - start
                    calls = engines.bridge.kernel_calls()
                    if result != expected[needle]:
                        raise ValueError((needle, name, 'wrong positions'))
                    if name != 'Stock' and (calls <= 0 or engines.bridge.kernel_skips()):
                        raise ValueError((needle, name, 'missing kernel calls'))
                    if r:
                        rows.append((seed, r, needle, hits[needle], pos, name, elapsed, calls))
    with output.open('x', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('seed','round','needle','matches','order','name','elapsed_ns','calls'))
        writer.writerows(rows)
    for s in NEEDLES:
        print(repr(s), hits[s], {name: round(median(row[6] for row in rows
              if row[2] == s and row[5] == name) / 1e6, 3) for name in NAMES})


def report(folder):
    for needle in NEEDLES:
        runs = []
        matches = set()
        for seed in (711, 712, 713):
            times = {}
            order = set()
            with (folder / f'{seed}.csv').open(newline='') as f:
                for row in csv.DictReader(f):
                    if row['needle'] != needle:
                        continue
                    r, pos, name = int(row['round']), int(row['order']), row['name']
                    if (int(row['seed']) != seed or (r,name) in times or (r,pos) in order
                            or pos not in range(len(NAMES)) or int(row['elapsed_ns']) <= 0
                            or int(row['calls']) != (0 if name == 'Stock' else 5049)):
                        raise ValueError(row)
                    times[r,name] = int(row['elapsed_ns'])
                    order.add((r,pos))
                    matches.add(int(row['matches']))
            if set(times) != {(r,k) for r in range(1,22) for k in NAMES} or len(matches) != 1:
                raise ValueError((needle,seed))
            runs.append({k: median(times[r,k] for r in range(1,22)) for k in NAMES})
        summary = {k: median(v[k] for v in runs)/1e6 for k in NAMES}
        peers = [k for k in NAMES if k != 'Arvel']
        best = min(peers, key=summary.get)
        wins = sum(v['Arvel'] < min(v[k] for k in peers) for v in runs)
        stock = sum(v['Arvel'] < v['Stock'] for v in runs)
        print(repr(needle), matches.pop(), *(round(summary[k],3) for k in ('Stock','Arvel',best)),
              best, wins, stock)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('output', type=Path, nargs='?')
    parser.add_argument('--report', action='store_true', help='read archived runs from the given directory')
    parser.add_argument('--seed', type=int, default=711)
    parser.add_argument('--rounds', type=int, default=21)
    args = parser.parse_args()
    if args.report:
        report(args.work)
    elif not args.output or args.rounds < 1 or args.output.exists():
        parser.error('use positive rounds and a new CSV filename')
    else:
        trial(args.work.resolve(), args.output, args.seed, args.rounds)
