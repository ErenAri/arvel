"""Link complete DoubleFast block implementations into pinned, otherwise stock Zstd."""
from pathlib import Path
import hashlib
import os
import platform
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from build import ARVEL, ARCH, ROOT, fetch, run

SHA = '37d7284556b20954e56e1ca85b80226768902e2edabd3b649e9e72c0c9012ee3'


SCHEDULES = ('Late', 'TopDown', 'BottomUp', 'Literal32')


def literal_source(work):
    """Copy 17..32 literals with two in-bounds 16-byte transfers."""
    path = work / 'literal32'
    path.mkdir()
    shutil.copyfile(HERE / 'arvel/block.arvel.api', path / 'block.arvel.api')
    source = (HERE / 'arvel/block.arvel.impl').read_text()
    call = 'pal_memcpy(let dst, let src, let literals);'
    if source.count(call) != 1:
        raise ValueError('expected one variable literal copy')
    candidate = """if literals > 16 && literals <= 32 {
                let tail = literals -% 16;
                pal_memcpy(let dst, let src, let 16);
                pal_memcpy(let dst +% tail, let src +% tail, let 16);
            } else {
                pal_memcpy(let dst, let src, let literals);
            }"""
    (path / 'block.arvel.impl').write_text(source.replace(call, candidate))
    return path


def late_source(work):
    """Reconstruct the guarded repeat probe without changing other code."""
    path = work / 'late'
    path.mkdir()
    shutil.copyfile(HERE / 'arvel/block.arvel.api', path / 'block.arvel.api')
    source = (HERE / 'arvel/block.arvel.impl').read_text()
    load = 'rt_load_u32(let ptr +% 1 -% rep1)'
    decl = f'            let probe = {load};\n'
    if source.count(decl) != 1 or source.count('probe ==') != 1:
        raise ValueError('update the late probe comparison for this source')
    source = source[:source.index('            // Issue the repeat probe')] + source[source.index(decl) + len(decl):]
    (path / 'block.arvel.impl').write_text(source.replace('probe ==', load + ' =='))
    return path


def build(work, *, paired=False):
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
    variants = ('Arvel',) + (SCHEDULES if paired else ())
    for name in variants:
        src = late_source(work) if name == 'Late' else HERE / 'arvel'
        if name == "Literal32":
            src = literal_source(work)
        objdir = work / ('obj' if name == 'Arvel' else name + '-obj')
        report = work / (name + '-report')
        options = [] if arm else ['--target-cpu=x86-64-v3']
        if paired and not arm:
            options.extend(['--resource-report', report])
        if name in ('TopDown', 'BottomUp'):
            options.append('--machine-schedule=' + ('top-down' if name == 'TopDown' else 'bottom-up'))
        subprocess.run([ARVEL, 'build', src, '--lib', '--release', '--no-alloc',
                        '--no-block', *options, '--out', work / (name + '-kernel.so')],
                       env=dict(os.environ, ARVEL_BUILD_DIR=str(objdir)), cwd=ROOT, check=True)
        obj, = objdir.glob('*/block.arvel.impl.o')
        shutil.copyfile(obj, work / (name + '.o'))
        if paired:
            print(name, "object", hashlib.sha256(obj.read_bytes()).hexdigest())
        if paired and not arm:
            print(name, (report / 'functions.tsv').read_text().strip())
    if paired:
        # The strategy flag must leave the program entering LLVM unchanged.
        original_ir, = (work / 'obj').glob('*/block.arvel.impl.ll')
        for name in ('TopDown', 'BottomUp'):
            variant_ir, = (work / (name + '-obj')).glob('*/block.arvel.impl.ll')
            if original_ir.read_bytes() != variant_ir.read_bytes():
                raise ValueError(f'{name} changed input IR')
    exports = work / 'exports.map'
    exports.write_text('{ global: ZSTD_*; df_*; local: *; };\n')
    for name in variants + ('C', 'Cpp', 'Rust', 'Zig'):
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
