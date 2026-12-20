#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

typedef struct {
    uint8_t op;
    int32_t arg;
} Instr;

int main(int argc, char **argv) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    const char *path = (argc > 1) ? argv[1] : getenv("GLOBAL_BF_FILE");
    if (!path || !*path) {
        fprintf(stderr, "usage: bf <file.b>\n");
        return 1;
    }
    FILE *f = fopen(path, "rb");
    if (!f) return 1;
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *src = (char *)malloc((size_t)sz + 1);
    size_t nread = fread(src, 1, (size_t)sz, f);
    fclose(f);

    Instr *code = (Instr *)malloc((nread + 1) * sizeof(Instr));
    int32_t *stack = (int32_t *)malloc((nread + 1) * sizeof(int32_t));
    int32_t clen = 0, sp = 0;

    for (size_t i = 0; i < nread; i++) {
        char c = src[i];
        if (c == '+' || c == '-' || c == '>' || c == '<' || c == '.' || c == ',') {
            code[clen++] = (Instr){ (uint8_t)c, 0 };
        } else if (c == '[') {
            stack[sp++] = clen;
            code[clen++] = (Instr){ '[', 0 };
        } else if (c == ']') {
            int32_t open = stack[--sp];
            code[open].arg = clen;
            code[clen++] = (Instr){ ']', open };
        }
    }

    uint8_t *tape = (uint8_t *)calloc(65536, 1);
    int32_t ptr = 0;
    int32_t pc = 0;
    while (pc < clen) {
        Instr ins = code[pc];
        switch (ins.op) {
            case '+': tape[ptr]++; break;
            case '-': tape[ptr]--; break;
            case '>': ptr++; break;
            case '<': ptr--; break;
            case '.': putchar(tape[ptr]); break;
            case ',': { int ch = getchar(); tape[ptr] = (ch == EOF) ? 0 : (uint8_t)ch; break; }
            case '[': if (tape[ptr] == 0) pc = ins.arg; break;
            case ']': if (tape[ptr] != 0) pc = ins.arg; break;
        }
        pc++;
    }
    fflush(stdout);
    free(tape);
    free(stack);
    free(code);
    free(src);
    return 0;
}
