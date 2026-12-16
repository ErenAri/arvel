/*
 * ARVEL V4-OSS-BENCH-2 Shared Redis RESP2 Load Driver
 * Drives every language's RESP2 server identically over loopback TCP:
 *   Phase A: Single-request (clients x reqs_per_client) mixed PING/SET/GET/INCR/DEL
 *   Phase B: Pipelined batch (depth=16, clients x reqs_per_client) mixed PING/SET/GET/INCR/DEL
 * Verifies 100% of RESP2 responses and computes req/s, p50_us, p99_us.
 * Sends SHUTDOWN at the end for graceful 0-leak server exit.
 */
#define _CRT_SECURE_NO_WARNINGS
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
typedef SOCKET sock_t;
#define INVALID_SOCK INVALID_SOCKET
#define close_sock(s) closesocket(s)
typedef HANDLE thread_t;
#else
#include <arpa/inet.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
typedef int sock_t;
#define INVALID_SOCK (-1)
#define close_sock(s) close(s)
typedef pthread_t thread_t;
#endif

static uint64_t now_ns(void) {
#ifdef _WIN32
    static LARGE_INTEGER freq = {0};
    if (freq.QuadPart == 0) QueryPerformanceFrequency(&freq);
    LARGE_INTEGER c;
    QueryPerformanceCounter(&c);
    return (uint64_t)((c.QuadPart * 1000000000ULL) / (uint64_t)freq.QuadPart);
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
#endif
}

static sock_t connect_loopback(int port) {
    sock_t s = socket(AF_INET, SOCK_STREAM, 0);
    if (s == INVALID_SOCK) return INVALID_SOCK;
    int one = 1;
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char *)&one, sizeof(one));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (connect(s, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        close_sock(s);
        return INVALID_SOCK;
    }
    return s;
}

static int send_all(sock_t s, const char *buf, size_t len) {
    size_t sent = 0;
    while (sent < len) {
        int n = (int)send(s, buf + sent, (int)(len - sent), 0);
        if (n <= 0) return -1;
        sent += (size_t)n;
    }
    return 0;
}

typedef struct {
    sock_t s;
    char buf[65536];
    size_t pos;
    size_t len;
} Reader;

static int reader_fill(Reader *r) {
    if (r->pos > 0 && r->pos < r->len) {
        memmove(r->buf, r->buf + r->pos, r->len - r->pos);
        r->len -= r->pos;
        r->pos = 0;
    } else if (r->pos >= r->len) {
        r->pos = 0;
        r->len = 0;
    }
    int n = (int)recv(r->s, r->buf + r->len, (int)(sizeof(r->buf) - r->len), 0);
    if (n <= 0) return -1;
    r->len += (size_t)n;
    return 0;
}

static int read_line(Reader *r, char *out, size_t cap) {
    for (;;) {
        for (size_t i = r->pos; i + 1 < r->len; i++) {
            if (r->buf[i] == '\r' && r->buf[i + 1] == '\n') {
                size_t n = i - r->pos;
                if (n >= cap) n = cap - 1;
                memcpy(out, r->buf + r->pos, n);
                out[n] = '\0';
                r->pos = i + 2;
                return (int)n;
            }
        }
        if (reader_fill(r) != 0) return -1;
    }
}

static int read_exact(Reader *r, char *out, size_t n) {
    size_t got = 0;
    while (got < n) {
        size_t avail = r->len - r->pos;
        if (avail == 0) {
            if (reader_fill(r) != 0) return -1;
            avail = r->len - r->pos;
        }
        size_t take = (n - got < avail) ? (n - got) : avail;
        memcpy(out + got, r->buf + r->pos, take);
        r->pos += take;
        got += take;
    }
    return 0;
}

static int read_resp_reply(Reader *r, char *out, size_t cap) {
    char line[256];
    if (read_line(r, line, sizeof(line)) < 0) return -1;
    if (line[0] == '+' || line[0] == ':' || line[0] == '-') {
        snprintf(out, cap, "%s", line);
        return 0;
    }
    if (line[0] == '$') {
        int blen = atoi(line + 1);
        if (blen < 0) {
            snprintf(out, cap, "$-1");
            return 0;
        }
        char tmp[256];
        if ((size_t)blen + 2 > sizeof(tmp)) return -1;
        if (read_exact(r, tmp, (size_t)blen + 2) != 0) return -1;
        tmp[blen] = '\0';
        snprintf(out, cap, "$%d:%s", blen, tmp);
        return 0;
    }
    return -1;
}

typedef struct {
    int id;
    int port;
    int reqs;
    int pipe_depth;
    int ok_count;
    int err;
    uint32_t *lat_us;
} WorkerArg;

static int verify_reply(int op_idx, int tid, int seq, const char *rep) {
    int kind = op_idx % 8;
    if (kind == 0) return strcmp(rep, "+PONG") == 0;
    if (kind == 1) return strcmp(rep, "+OK") == 0;
    if (kind == 2) {
        char exp[64];
        snprintf(exp, sizeof(exp), "$%d:val_%d_%d", (int)snprintf(NULL, 0, "val_%d_%d", tid, seq), tid, seq);
        return strcmp(rep, exp) == 0;
    }
    if (kind == 3) {
        char exp[64];
        snprintf(exp, sizeof(exp), ":%d", seq + 1);
        return strcmp(rep, exp) == 0;
    }
    if (kind == 4) return strcmp(rep, ":1") == 0;
    if (kind == 5) return strcmp(rep, "$-1") == 0;
    if (kind == 6) return strcmp(rep, ":0") == 0;
    if (kind == 7) return strcmp(rep, "+PONG") == 0;
    return 0;
}

static size_t format_cmd(char *dst, int op_idx, int tid, int seq) {
    int kind = op_idx % 8;
    char k[32], v[32];
    if (kind == 0 || kind == 7) {
        return (size_t)sprintf(dst, "*1\r\n$4\r\nPING\r\n");
    }
    if (kind == 1) {
        int kl = sprintf(k, "k_%d_%d", tid, seq);
        int vl = sprintf(v, "val_%d_%d", tid, seq);
        return (size_t)sprintf(dst, "*3\r\n$3\r\nSET\r\n$%d\r\n%s\r\n$%d\r\n%s\r\n", kl, k, vl, v);
    }
    if (kind == 2) {
        int kl = sprintf(k, "k_%d_%d", tid, seq);
        return (size_t)sprintf(dst, "*2\r\n$3\r\nGET\r\n$%d\r\n%s\r\n", kl, k);
    }
    if (kind == 3) {
        int kl = sprintf(k, "ctr_%d", tid);
        return (size_t)sprintf(dst, "*2\r\n$4\r\nINCR\r\n$%d\r\n%s\r\n", kl, k);
    }
    if (kind == 4) {
        int kl = sprintf(k, "k_%d_%d", tid, seq);
        return (size_t)sprintf(dst, "*2\r\n$3\r\nDEL\r\n$%d\r\n%s\r\n", kl, k);
    }
    if (kind == 5) {
        int kl = sprintf(k, "k_%d_%d", tid, seq);
        return (size_t)sprintf(dst, "*2\r\n$3\r\nGET\r\n$%d\r\n%s\r\n", kl, k);
    }
    /* kind == 6: DEL missing key -> :0 */
    int kl = sprintf(k, "k_%d_%d", tid, seq);
    return (size_t)sprintf(dst, "*2\r\n$3\r\nDEL\r\n$%d\r\n%s\r\n", kl, k);
}

#ifdef _WIN32
static DWORD WINAPI worker_fn(LPVOID p) {
#else
static void *worker_fn(void *p) {
#endif
    WorkerArg *a = (WorkerArg *)p;
    sock_t s = connect_loopback(a->port);
    if (s == INVALID_SOCK) { a->err = 1; return 0; }
    Reader r;
    r.s = s; r.pos = 0; r.len = 0;

    char sendbuf[8192];
    char rep[256];
    int done = 0;
    int seq_base = 0;
    while (done < a->reqs) {
        int batch = a->pipe_depth;
        if (done + batch > a->reqs) batch = a->reqs - done;
        size_t slen = 0;
        for (int b = 0; b < batch; b++) {
            int idx = done + b;
            int seq = seq_base + (idx / 8);
            slen += format_cmd(sendbuf + slen, idx, a->id, seq);
        }
        uint64_t t0 = now_ns();
        if (send_all(s, sendbuf, slen) != 0) { a->err = 2; break; }
        for (int b = 0; b < batch; b++) {
            int idx = done + b;
            int seq = seq_base + (idx / 8);
            if (read_resp_reply(&r, rep, sizeof(rep)) != 0) { a->err = 3; break; }
            if (!verify_reply(idx, a->id, seq, rep)) {
                fprintf(stderr, "MISMATCH tid=%d idx=%d seq=%d got=%s\n", a->id, idx, seq, rep);
                a->err = 4;
                break;
            }
            a->ok_count++;
        }
        uint64_t dt_us = (now_ns() - t0) / 1000ULL;
        if (a->lat_us && a->pipe_depth == 1) {
            a->lat_us[done] = (uint32_t)dt_us;
        }
        if (a->err) break;
        done += batch;
    }
    close_sock(s);
    return 0;
}

static int cmp_u32(const void *a, const void *b) {
    uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
    return (x > y) - (x < y);
}

static int run_phase(int port, int clients, int reqs_per_client, int pipe_depth,
                     double *out_rps, double *out_p50, double *out_p99, int *out_ok) {
    WorkerArg *args = (WorkerArg *)calloc((size_t)clients, sizeof(WorkerArg));
    thread_t *threads = (thread_t *)calloc((size_t)clients, sizeof(thread_t));
    uint32_t *all_lat = NULL;
    if (pipe_depth == 1) {
        all_lat = (uint32_t *)calloc((size_t)clients * (size_t)reqs_per_client, sizeof(uint32_t));
    }
    uint64_t t0 = now_ns();
    for (int i = 0; i < clients; i++) {
        args[i].id = (pipe_depth == 1) ? i : (i + 1000);
        args[i].port = port;
        args[i].reqs = reqs_per_client;
        args[i].pipe_depth = pipe_depth;
        args[i].lat_us = all_lat ? (all_lat + (size_t)i * (size_t)reqs_per_client) : NULL;
#ifdef _WIN32
        threads[i] = CreateThread(NULL, 0, worker_fn, &args[i], 0, NULL);
#else
        pthread_create(&threads[i], NULL, worker_fn, &args[i]);
#endif
    }
    int total_ok = 0, any_err = 0;
    for (int i = 0; i < clients; i++) {
#ifdef _WIN32
        WaitForSingleObject(threads[i], INFINITE);
        CloseHandle(threads[i]);
#else
        pthread_join(threads[i], NULL);
#endif
        total_ok += args[i].ok_count;
        if (args[i].err) any_err = args[i].err;
    }
    double sec = (double)(now_ns() - t0) * 1e-9;
    *out_rps = (sec > 0.0) ? ((double)total_ok / sec) : 0.0;
    *out_ok = total_ok;
    if (all_lat && total_ok > 0) {
        size_t n = (size_t)clients * (size_t)reqs_per_client;
        qsort(all_lat, n, sizeof(uint32_t), cmp_u32);
        *out_p50 = (double)all_lat[n / 2];
        *out_p99 = (double)all_lat[(n * 99) / 100];
    }
    free(all_lat);
    free(threads);
    free(args);
    return any_err;
}

int main(int argc, char **argv) {
#ifdef _WIN32
    WSADATA wsa;
    WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    if (argc < 2) {
        fprintf(stderr, "usage: bench_driver <port> [clients=16] [reqs_per_client=3200]\n");
        return 1;
    }
    int port = atoi(argv[1]);
    int clients = argc > 2 ? atoi(argv[2]) : 16;
    int reqs_per_client = argc > 3 ? atoi(argv[3]) : 3200;
    reqs_per_client = ((reqs_per_client + 15) / 16) * 16;

    double s_rps = 0, p50 = 0, p99 = 0, p_rps = 0, dp50 = 0, dp99 = 0;
    int s_ok = 0, p_ok = 0;
    int e1 = run_phase(port, clients, reqs_per_client, 1, &s_rps, &p50, &p99, &s_ok);
    int e2 = run_phase(port, clients, reqs_per_client, 16, &p_rps, &dp50, &dp99, &p_ok);

    /* Send graceful SHUTDOWN */
    sock_t sd = connect_loopback(port);
    if (sd != INVALID_SOCK) {
        const char *cmd = "*1\r\n$8\r\nSHUTDOWN\r\n";
        send_all(sd, cmd, strlen(cmd));
        Reader r = {sd, {0}, 0, 0};
        char rep[64];
        read_resp_reply(&r, rep, sizeof(rep));
        close_sock(sd);
    }

    int expected = clients * reqs_per_client * 2;
    printf("RESP2_BENCH: clients=%d single_reqs=%d single_rps=%.1f p50_us=%.1f p99_us=%.1f pipe_reqs=%d pipe_rps=%.1f verified=%d/%d\n",
           clients, s_ok, s_rps, p50, p99, p_ok, p_rps, s_ok + p_ok, expected);
#ifdef _WIN32
    WSACleanup();
#endif
    return (e1 != 0 || e2 != 0 || s_ok + p_ok != expected) ? 2 : 0;
}
