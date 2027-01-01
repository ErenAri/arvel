import os
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[3]
src = Path(__file__).resolve().parent
win = os.name == 'nt'
ext = '.dll' if win else '.so'


def build(work):
    def run(*args):
        print(*args, flush=True)
        subprocess.run(args, cwd=work, check=True)

    def native(name, source, cpp=False):
        flags = ['-Xlinker', '/export:' + ('batch' if name == 'driver' else 'f32_argmax')] if win else ['-fPIC']
        run('clang++' if cpp else 'clang', '-x', 'c++' if cpp else 'c',
            '-O3', '-march=x86-64-v3', '-shared', *flags, src / source, '-o', name + ext)

    native('driver', 'driver.c')
    native('C', 'scan.c')
    native('Cpp', 'scan.c', True)
    run('rustc', '--edition=2021', '--crate-type=cdylib', '-Copt-level=3',
        '-Ctarget-cpu=x86-64-v3', src / 'scan.rs', '-o', 'Rust' + ext)
    run(sys.executable, '-m', 'ziglang', 'build-lib', '-dynamic', '-O', 'ReleaseFast',
        '-mcpu=x86_64_v3', src / 'scan.zig', '-femit-bin=Zig' + ext)
    subprocess.run([os.getenv('ARVEL', root / 'target/release/arvel'), 'build', 'std/simd',
                    '--release', '--target-cpu=x86-64-v3', '--lib', '--crate-type=cdylib',
                    '--out', work / ('Arvel' + ext)], cwd=root, check=True)
