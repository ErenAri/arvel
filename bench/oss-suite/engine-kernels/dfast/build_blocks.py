"""Link complete DoubleFast block implementations into pinned, otherwise stock Zstd."""
from pathlib import Path
import os
import platform
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from build import ARVEL, ARCH, ROOT, fetch, run

SHA = '37d7284556b20954e56e1ca85b80226768902e2edabd3b649e9e72c0c9012ee3'


def build(work):
    machine = platform.machine()
    if machine not in ('x86_64', 'aarch64'):
        raise ValueError(f'unsupported target {machine}')
    arm = machine == 'aarch64'
    arch = '-march=armv8-a' if arm else ARCH
    work.mkdir(parents=True, exist_ok=True)
    if (work / 'Arvel.so').exists():
        raise ValueError('choose a fresh output directory')
    tree = work / 'upstream'
    fetch(tree, 'facebook/zstd', 'v1.5.7', SHA)
    lib = tree / 'lib'
    run('make', '-j4', 'libzstd', 'CC=clang', 'CFLAGS=-O3 -fPIC ' + arch, cwd=lib)
    shutil.copyfile(lib / 'libzstd.so', work / 'Stock.so')
    objects, = (lib / 'obj').glob('*/dynamic')
    common = sorted(p for p in objects.glob('*.o') if p.name != 'zstd_double_fast.o')
    original = objects / 'zstd_double_fast.o'
    flags = ['-O3', arch, '-fPIC', '-DZSTD_MULTITHREAD', '-DXXH_NAMESPACE=ZSTD_',
             '-I', lib / 'compress']
    for name, defines in [('adapter', []), ('observer', ['-DDF_UPSTREAM'])]:
        run('clang', *flags, *defines, '-c', HERE / 'adapter.c', '-o', work / (name + '.o'))
    cpp = work / 'upstream.cc'
    cpp.write_text('extern "C" {\n#include "zstd_double_fast.c"\n}\n')
    run('clang++', *flags, '-c', cpp, '-o', work / 'Cpp.o')
    run('rustc', '--edition=2021', '--crate-type=lib', '--emit=obj', '-Copt-level=3',
        '-Ctarget-cpu=generic' if arm else '-Ctarget-cpu=x86-64-v3', '-Cpanic=abort', '-Crelocation-model=pic',
        HERE / 'block.rs', '-o', work / 'Rust.o')
    run(sys.executable, '-m', 'ziglang', 'build-obj', '-O', 'ReleaseFast', '-fPIC',
        '-mcpu=baseline' if arm else '-mcpu=x86_64_v3', HERE / 'block.zig', '-femit-bin=Zig.o', cwd=work)
    subprocess.run([ARVEL, 'build', HERE / 'arvel', '--lib', '--release', '--no-alloc',
                    '--no-block', *([] if arm else ['--target-cpu=x86-64-v3']), '--out', work / 'kernel.so'],
                   env=dict(os.environ, ARVEL_BUILD_DIR=str(work / 'obj')), cwd=ROOT, check=True)
    obj, = (work / 'obj').glob('*/block.arvel.impl.o')
    shutil.copyfile(obj, work / 'Arvel.o')
    exports = work / 'exports.map'
    exports.write_text('{ global: ZSTD_*; df_*; local: *; };\n')
    for name in ('Arvel', 'C', 'Cpp', 'Rust', 'Zig'):
        if name in ('C', 'Cpp'):
            parts = [original if name == 'C' else work / 'Cpp.o', work / 'observer.o']
        else:
            parts = [original, work / 'adapter.o', work / (name + '.o')]
        target = work / (name + '.so')
        run('clang', '-shared', '-pthread', '-Wl,-z,defs,--gc-sections',
            '-Wl,--wrap=ZSTD_compressBlock_doubleFast', '-Wl,--version-script=' + str(exports),
            *common, *parts, '-lm', '-o', target)


if __name__ == '__main__':
    build(Path(sys.argv[1]).resolve())
