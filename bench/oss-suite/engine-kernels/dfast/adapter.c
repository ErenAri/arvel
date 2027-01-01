// Zstandard v1.5.7 private ABI. Single-threaded benchmark libraries only.
#include "zstd_compress_internal.h"
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>

_Static_assert(sizeof(void *) == 8 && sizeof(SeqDef) == 8, "64-bit ABI");
_Static_assert(offsetof(SeqDef, offBase) == 0 && offsetof(SeqDef, litLength) == 4 &&
               offsetof(SeqDef, mlBase) == 6 && MINMATCH == 3 && ZSTD_REP_NUM == 3, "sequence layout");
#if __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error This experiment requires a little-endian CPU
#endif

static uint64_t calls, bytes;
uint64_t df_calls(void) { return calls; }
uint64_t df_bytes(void) { return bytes; }

#ifdef DF_UPSTREAM
extern size_t __real_ZSTD_compressBlock_doubleFast(ZSTD_MatchState_t *, SeqStore_t *,
    U32 *, const void *, size_t);
#else
extern size_t arvel_double_fast(uint64_t *ctx);
#endif

size_t __wrap_ZSTD_compressBlock_doubleFast(ZSTD_MatchState_t *ms, SeqStore_t *s,
        U32 rep[ZSTD_REP_NUM], const void *src, size_t size) {
    ++calls;
    bytes += size;
#ifdef DF_UPSTREAM
    return __real_ZSTD_compressBlock_doubleFast(ms, s, rep, src, size);
#else
    const ZSTD_compressionParameters *c = &ms->cParams;
    const U32 start = (U32)((uintptr_t)src - (uintptr_t)ms->window.base);
    const U32 end = start + (U32)size;
    const U32 low = ZSTD_getLowestPrefixIndex(ms, end, c->windowLog);
    const U32 current = start + (start == low);
    const U32 maxrep = current - ZSTD_getLowestPrefixIndex(ms, current, c->windowLog);
    uint64_t prime;
    switch (c->minMatch) {
        case 5: prime = prime5bytes << 24; break;
        case 6: prime = prime6bytes << 16; break;
        case 7: prime = prime7bytes << 8; break;
        default: prime = (uint64_t)prime4bytes << 32; break;
    }
    // base, start, end, low, maxRep, longTable, shortTable, longBits,
    // shortBits, shiftedPrime, rep1, rep2, literal cursor, sequence cursor,
    // optional long length (relative sequence index in high half).
    uint64_t ctx[] = {(uintptr_t)ms->window.base, start, end, low, maxrep,
        (uintptr_t)ms->hashTable, (uintptr_t)ms->chainTable, c->hashLog, c->chainLog,
        prime, rep[0], rep[1], (uintptr_t)s->lit, (uintptr_t)s->sequences, 0};
    size_t trailing = arvel_double_fast(ctx);
    if (trailing > size || ctx[12] > (uintptr_t)(s->litStart + s->maxNbLit)
            || ctx[13] > (uintptr_t)(s->sequencesStart + s->maxNbSeq)) abort();
    if (ctx[14]) {
        s->longLengthType = (ZSTD_longLengthType_e)(U32)ctx[14];
        s->longLengthPos = (U32)(s->sequences - s->sequencesStart) + (U32)(ctx[14] >> 32);
    }
    rep[0] = (U32)ctx[10];
    rep[1] = (U32)ctx[11];
    s->lit = (BYTE *)(uintptr_t)ctx[12];
    s->sequences = (SeqDef *)(uintptr_t)ctx[13];
    return trailing;
#endif
}
