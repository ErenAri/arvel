"""One-token llama.cpp evaluation and an optional second Arvel build."""
import argparse
from contextlib import closing
import csv
import ctypes as ct
import hashlib
from pathlib import Path
import random
from statistics import median
import time

from run import Engines, I, NAMES


def decode(work, model_path, output, seed, rounds, alternate):
    engines = Engines(work)
    import llama_cpp
    names = list(NAMES)
    if alternate:
        candidate = ct.CDLL(str(alternate.resolve()))
        candidate.engine_dot.argtypes = [I, I, I]
        candidate.engine_dot.restype = I
        # Only ggml_vec_dot_f32 is used in this experiment.
        candidate.engine_prefix = candidate.engine_find = None
        engines.libs['Alternate'] = candidate
        names.append('Alternate')
    rng = random.Random(seed)
    samples = {k: [] for k in names}
    rows = []
    with closing(llama_cpp.Llama(model_path=str(model_path), n_ctx=128, n_batch=1,
                                 n_threads=1, n_threads_batch=1, logits_all=True,
                                 verbose=False)) as model:
        tokens = model.tokenize(b'Once upon a time, there was a very small bird. '*4)[:16]
        for r in range(rounds + 1):
            if r:
                rng.shuffle(names)
            for pos, name in enumerate(names):
                engines.choose(name)
                model.reset()
                start = time.perf_counter_ns()
                model.eval(tokens)
                elapsed = time.perf_counter_ns() - start
                logits = model.scores[:len(tokens)].tobytes()
                hits, skips = engines.bridge.kernel_calls(), engines.bridge.kernel_skips()
                if not r and name == 'Stock':
                    reference = logits
                    count = skips
                    if not count or len(reference) != len(tokens)*model.n_vocab()*4:
                        raise ValueError('missing stock dots or incomplete logits')
                if logits != reference:
                    raise ValueError(f'logits differ for {name}')
                if (hits, skips) != ((0, count) if name == 'Stock' else (count, 0)):
                    raise ValueError((name, hits, skips, count))
                if r:
                    samples[name].append(elapsed / len(tokens) / 1e6)
                    rows.append((seed, r, pos, name, elapsed, len(tokens), hits, skips,
                                 hashlib.sha256(logits).hexdigest()))
    print(model_path.name, count, {k: round(median(v), 4) for k,v in samples.items()})
    with output.open('x', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('seed','round','position','name','elapsed_ns','tokens','calls','fallbacks','logits_sha256'))
        writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('work', type=Path)
    parser.add_argument('model', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--seed', type=int, default=701)
    parser.add_argument('--rounds', type=int, default=21)
    parser.add_argument('--alternate', type=Path)
    args = parser.parse_args()
    if args.output.exists() or args.rounds < 1:
        parser.error('use a new output path and positive rounds')
    decode(args.work.resolve(), args.model, args.output, args.seed, args.rounds, args.alternate)
