"""Build isolated benchmark binaries. Use a new, private work directory."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tarfile

SRC = Path(__file__).resolve().parent
ROOT = SRC.parents[2]
ARCH = '-march=x86-64-v3'
ARVEL = Path(os.environ.get('ARVEL', ROOT / 'target/release/arvel')).resolve()


def run(*cmd, cwd=None):
    subprocess.run(cmd, cwd=cwd, check=True)


def fetch(dest, repo, tag, digest):
    archive = dest.with_suffix('.tar.gz')
    if not archive.exists():
        run('curl', '-fLsS', '--retry', '2',
            f'https://codeload.github.com/{repo}/tar.gz/refs/tags/{tag}', '-o', archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
        raise ValueError(f'Unexpected {archive} checksum')
    if dest.exists():
        raise FileExistsError('use a fresh build directory')
    with tarfile.open(archive) as tar:
        name = tar.getmembers()[0].name
        tar.extractall(dest.parent, filter='data')
    (dest.parent / name).rename(dest)


def patch(path, before, after):
    source = path.read_text()
    if source.count(before) != 1:
        raise ValueError(f'Unexpected upstream source in {path}')
    path.write_text(source.replace(before, after))


def redis(work, stock=True):
    root = work / 'redis72'
    flags = ['make', '-j2', 'redis-server', 'MALLOC=libc', 'CC=clang',
             'OPTIMIZATION=-O3 ' + ARCH]
    if stock:
        fetch(root, 'redis/redis', '7.2.4',
              '0a62b9ae89b4be4e8d40c0035c83a72cb6776f4b62fe53553981a57f0f4ff73d')
        run(*flags, cwd=root)
        run('cp', root / 'src/redis-server', work / 'stock-redis')
    signature = 'long long redisPopcount(void *s, long count) {'
    patch(root / 'src/bitops.c', signature, r"""
#include <dlfcn.h>
long long redisPopcount(void *s, long count) {
    static int64_t (*bits)(int64_t, int64_t);
    if (!bits) {
        const char *path = getenv("BENCH_KERNEL");
        if (!path) abort();
        void *lib = dlopen(path, RTLD_LOCAL | RTLD_NOW);
        const char *symbol = getenv("BENCH_LOOP") ? "engine_bits_loop" : "engine_bits";
        if (!lib || !(bits = dlsym(lib, symbol))) abort();
        fprintf(stderr, "redisPopcount: %s %s\n", path, symbol);
    }
    return bits((intptr_t)s, count);
}

long long bench_unused_popcount(void *s, long count) {""")
    run(*flags, cwd=root)
    run('cp', root / 'src/redis-server', work / 'hook-redis')


def zstd(work, download=True):
    root = work / 'zstd'
    if download:
        fetch(root, 'facebook/zstd', 'v1.5.7',
              '37d7284556b20954e56e1ca85b80226768902e2edabd3b649e9e72c0c9012ee3')
    lib = root / 'lib'
    flags = ['make', '-j2', 'libzstd', 'CC=clang', 'CFLAGS=-O3 -fPIC ' + ARCH]
    run(*flags, cwd=lib)
    run('cp', '-L', lib / 'libzstd.so', work / 'stock-zstd.so')
    # Keep the inline first-word rejection. Cross the ABI only for real matches.
    first = '        pIn+=sizeof(size_t); pMatch+=sizeof(size_t);'
    patch(lib / 'compress/zstd_compress_internal.h', first + '\n        while (pIn < pInLoopLimit)',
          first + """
        if (pInLimit - pIn >= 32) {
            extern size_t bench_long_match(const BYTE*, const BYTE*, size_t);
            return sizeof(size_t) + bench_long_match(pIn, pMatch, (size_t)(pInLimit - pIn));
        }
        while (pIn < pInLoopLimit)""")
    run(*flags, cwd=lib)
    run('cp', '-L', lib / 'libzstd.so', work / 'hook-zstd.so')
    if b'bench_long_match' not in subprocess.check_output(['nm', '-D', work / 'hook-zstd.so']):
        raise RuntimeError('Zstd did not rebuild with the match hook')


def kernels(work):
    run('clang', '-O3', ARCH, '-fPIC', '-shared', SRC / 'harley.c', '-o', work / 'Harley.so')
    for name, compiler, lang in [('C', 'clang', 'c'), ('Cpp', 'clang++', 'c++')]:
        run(compiler, '-x', lang, '-O3', ARCH, '-ffp-contract=off', '-fPIC', '-shared', '-fno-semantic-interposition',
            SRC / 'kernels.c', '-o', work / (name + '.so'))
    run('rustc', '--edition=2021', '--crate-type=cdylib', '-Copt-level=3',
        '-Ctarget-cpu=x86-64-v3', SRC / 'kernels.rs', '-o', work / 'Rust.so')
    run(sys.executable, '-m', 'ziglang', 'build-lib', '-dynamic', '-O', 'ReleaseFast',
        '-mcpu=x86_64_v3', SRC / 'kernels.zig', '-femit-bin=Zig.so', cwd=work)
    run(ARVEL, 'build', SRC / 'arvel', '--release', '--target-cpu=x86-64-v3',
        '--lib', '--no-alloc', '--no-block', '--crate-type=cdylib', '--out', work / 'Arvel.so', cwd=ROOT)
    run('clang', '-O3', ARCH, '-fPIC', '-shared', SRC / 'bridge.c', '-o', work / 'bridge.so')


if __name__ == '__main__':
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    kernels(work)
    redis(work)
    zstd(work)
