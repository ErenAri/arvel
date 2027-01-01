"""Test a compact FP32 loop without changing the compiler default."""
from pathlib import Path
import subprocess
import sys

from build import ARCH, run


def build(work):
    out = work / 'fusion'
    ir = out / 'ir/kernels.arvel.impl.ll'
    text = ir.read_text()
    start = text.index('define internal i64 @simd_f32_dot32_blocks(')
    stop = text.index('\n}', start)
    loop = text[start:stop]
    edge = '  br label %loop\nreduce:'
    if loop.count(edge) != 1 or '!9000' in text or '!9001' in text:
        raise ValueError('unexpected loop or metadata')
    compact = loop.replace(edge, '  br label %loop, !llvm.loop !9000\nreduce:')
    source = out / 'compact.ll'
    source.write_text(text[:start] + compact + text[stop:] +
                      '\n!9000 = distinct !{!9000, !9001}\n!9001 = !{!"llvm.loop.unroll.disable"}\n')
    run('clang', '-O3', ARCH, '-fPIC', '-shared', '-Wno-override-module',
        source, '-lm', '-o', out / 'compact.so')
    for lib in (work / 'Arvel.so', out / 'compact.so'):
        asm = subprocess.check_output(['objdump', '-d', '--disassemble=engine_dot', lib], text=True)
        print(lib.name, 'static vector FMA instructions', asm.count('vfmadd'))


if __name__ == '__main__':
    build(Path(sys.argv[1]).resolve())
