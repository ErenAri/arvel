"""Build Zstandard variants in a private directory after build.py."""
import os
from pathlib import Path
import shutil
import subprocess
import sys

from build import ARCH, ARVEL, ROOT, SRC, patch, run


def symbols(path):
    return subprocess.check_output(['nm', path], text=True)


def build(work):
    out = work / 'fusion'
    out.mkdir()
    lib = work / 'zstd/lib'
    objects, = (lib / 'obj').glob('*/dynamic')
    common, hot = [], []
    for obj in sorted(objects.glob('*.o')):
        (hot if ' U bench_long_match' in symbols(obj) else common).append(obj)
    if len(hot) != 5:
        raise RuntimeError('expected five patched translation units from Zstandard 1.5.7')
    # Change only the ABI declaration in a private copy. Keep the threshold
    # and all surrounding C identical for direct calls and fused builds.
    tree = out / 'lib'
    shutil.copytree(lib, tree, ignore=shutil.ignore_patterns('obj', '*.so*'))
    header = tree / 'compress/zstd_compress_internal.h'
    patch(header, 'extern size_t bench_long_match(const BYTE*, const BYTE*, size_t);',
          'extern long long engine_prefix(long long, long long, long long);')
    patch(header, 'bench_long_match(pIn, pMatch, (size_t)(pInLimit - pIn))',
          'engine_prefix((size_t)pIn, (size_t)pMatch, pInLimit - pIn)')
    cc = ['clang', '-O3', ARCH, '-fPIC']
    defines = ['-DXXH_NAMESPACE=ZSTD_', '-DDEBUGLEVEL=0', '-DZSTD_LEGACY_SUPPORT=5',
               '-DZSTD_MULTITHREAD']
    direct = []
    for obj in hot:
        src = tree / 'compress' / (obj.stem + '.c')
        bc = out / (obj.stem + '.bc')
        run(*cc, *defines, '-emit-llvm', '-Xclang', '-disable-llvm-passes', '-c', src,
            '-o', bc)
        body = subprocess.check_output(['llvm-dis-18', bc, '-o', '-'], text=True)
        if not any('call ' in line and '@engine_prefix(' in line for line in body.splitlines()):
            raise RuntimeError(f'no input prefix call in {src.name}')
        run(*cc, *defines, '-c', src, '-o', out / obj.name)
        direct.append(out / obj.name)

    # An extracted checked slice can still branch to Arvel's trap handler.
    # Keep the real handler and discard unrelated runtime sections at link time.
    runtime = out / 'runtime.o'
    run(*cc, '-ffunction-sections', '-fdata-sections', '-c', ROOT / 'runtime/arvel_rt.c',
        '-o', runtime)

    def link(name, parts):
        target = out / (name + '.so')
        if name in ('Arvel', 'ArvelInline'):
            parts = [*parts, runtime]
        run(*cc, '-shared', '-pthread', '-Wl,-z,defs,--gc-sections',
            '-Wl,--version-script=' + str(out / 'exports.map'),
            *common, *parts, '-lm', '-o', target)
        if 'bench_long_match' in symbols(target):
            raise RuntimeError('bridge still present')
        if not name.endswith('Inline'):
            asm = subprocess.check_output(['objdump', '-d', target], text=True)
            if not any('call' in line and '<engine_prefix>' in line for line in asm.splitlines()):
                raise RuntimeError(f'missing direct calls in {target.name}')

    (out / 'exports.map').write_text('{ global: ZSTD_*; local: *; };\n')
    subprocess.run([ARVEL, 'build', SRC / 'arvel', '--lib', '--no-alloc', '--release',
                    '--target-cpu=x86-64-v3', '--emit-llvm-dir', out / 'ir', '--out', out / 'kernel.so'],
                   env=dict(os.environ, TMPDIR=str(out)), cwd=ROOT, check=True)
    ir = out / 'ir/kernels.arvel.impl.ll'
    run('rustc', '--edition=2021', '--crate-type=lib', '--emit=obj', '-Copt-level=3',
        '-Ctarget-cpu=x86-64-v3', '-Cpanic=abort', SRC / 'kernels.rs', '-o', out / 'Rust.o')
    run(sys.executable, '-m', 'ziglang', 'build-obj', '-O', 'ReleaseFast', '-fPIC',
        '-mcpu=x86_64_v3', SRC / 'kernels.zig', '-femit-bin=Zig.o', cwd=out)
    for name in ('Rust', 'Zig'):
        link(name, direct + [out / (name + '.o')])
    for name, source in [('Arvel', ir), ('C', SRC / 'kernels.c'), ('Cpp', SRC / 'kernels.c')]:
        lang = {'Arvel': 'ir', 'C': 'c', 'Cpp': 'c++'}[name]
        bc = out / (name + '.bc')
        run(*cc, '-x', lang, '-ffp-contract=off', '-fno-semantic-interposition',
            '-emit-llvm', '-c', source, '-o', bc)
        leaf = out / (name + '.ll')
        run('llvm-extract-18', '-S', '--func=engine_prefix', bc, '-o', leaf)
        run(*cc, '-c', leaf, '-o', out / (name + '.o'))
        link(name, direct + [out / (name + '.o')])
        # Link before optimizing ZSTD_count. Every use must inline, otherwise
        # the missing external definition fails the final -z defs link.
        # A trap declaration may also be local_unnamed_addr. Edit only
        # the extracted definition, whether or not it has an attribute group.
        signature, = (line for line in leaf.read_text().splitlines()
                      if line.startswith('define ') and '@engine_prefix(' in line)
        if ') local_unnamed_addr' not in signature:
            raise ValueError(f'unexpected kernel signature in {leaf}')
        inline = signature.replace('define ', 'define available_externally ', 1)
        patch(leaf, signature, inline.replace(') local_unnamed_addr', ') local_unnamed_addr alwaysinline', 1))
        fused = []
        for obj in hot:
            merged = out / (name + '-' + obj.stem + '.bc')
            run('llvm-link-18', out / (obj.stem + '.bc'), leaf, '-o', merged)
            dest = merged.with_suffix('.o')
            run(*cc, '-c', merged, '-o', dest)
            if 'engine_prefix' in symbols(dest):
                raise RuntimeError(f'failed to inline into {obj.name}')
            fused.append(dest)
        link(name + 'Inline', fused)


if __name__ == '__main__':
    build(Path(sys.argv[1]).resolve())
