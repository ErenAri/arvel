#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

static constexpr uint64_t MASK48 = 0xFFFFFFFFFFFFULL;
static constexpr uint64_t MASK47 = 0x7FFFFFFFFFFFULL;
static constexpr uint64_t NEG_XOR = 0x555555555555ULL;

static constexpr int64_t TAG_NULL = 1;
static constexpr int64_t TAG_BOOL = 2;
static constexpr int64_t TAG_NUM = 3;
static constexpr int64_t TAG_STR = 4;
static constexpr int64_t TAG_ARR = 5;
static constexpr int64_t TAG_OBJ = 6;
static constexpr int64_t TAG_MEMBER = 7;

struct JsonNode {
    int64_t tag;
    int64_t payload;
    int64_t first_child;
    int64_t next_sibling;
};

struct Parser {
    const uint8_t* buf;
    size_t len;
    size_t pos;
    bool err;
    std::vector<JsonNode> arena;

    Parser(const uint8_t* b, size_t n) : buf(b), len(n), pos(0), err(false) {
        arena.reserve(n / 6 + 64);
        arena.push_back(JsonNode{0, 0, 0, 0}); // 1-based handles (0 == null)
    }

    inline int64_t alloc_node(int64_t tag, int64_t payload, int64_t fc, int64_t ns) {
        int64_t id = static_cast<int64_t>(arena.size());
        arena.push_back(JsonNode{tag, payload, fc, ns});
        return id;
    }

    inline void skip_ws() {
        while (pos < len) {
            uint8_t c = buf[pos];
            if (c == ' ' || c == '\n' || c == '\r' || c == '\t') {
                pos++;
            } else {
                break;
            }
        }
    }

    static inline bool is_hex(uint8_t c) {
        return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    }

    uint64_t parse_str_hash() {
        if (pos >= len || buf[pos] != '"') {
            err = true;
            return 0;
        }
        pos++;
        uint64_t h = 2166136261ULL;
        uint64_t slen = 0;
        while (pos < len) {
            uint8_t c = buf[pos];
            if (c == '"') {
                pos++;
                return (h ^ ((slen * 1315423911ULL) & MASK48)) & MASK48;
            }
            if (c == '\\') {
                pos++;
                if (pos >= len) { err = true; return 0; }
                uint8_t e = buf[pos++];
                if (e == 'u') {
                    if (pos + 4 > len) { err = true; return 0; }
                    for (int k = 0; k < 4; k++) {
                        uint8_t hx = buf[pos++];
                        if (!is_hex(hx)) { err = true; return 0; }
                        h = ((h ^ hx) * 16777619ULL) & MASK48;
                        slen++;
                    }
                } else if (e == '"' || e == '\\' || e == '/' || e == 'b' || e == 'f' || e == 'n' || e == 'r' || e == 't') {
                    h = ((h ^ e) * 16777619ULL) & MASK48;
                    slen++;
                } else {
                    err = true;
                    return 0;
                }
            } else if (c < 32) {
                err = true;
                return 0;
            } else {
                h = ((h ^ c) * 16777619ULL) & MASK48;
                slen++;
                pos++;
            }
        }
        err = true;
        return 0;
    }

    int64_t parse_value() {
        skip_ws();
        if (pos >= len || err) { err = true; return 0; }
        uint8_t c = buf[pos];
        if (c == '{') {
            pos++;
            skip_ws();
            int64_t first = 0, last = 0;
            if (pos < len && buf[pos] == '}') {
                pos++;
                return alloc_node(TAG_OBJ, 0, 0, 0);
            }
            while (!err) {
                skip_ws();
                uint64_t kh = parse_str_hash();
                if (err) return 0;
                skip_ws();
                if (pos >= len || buf[pos] != ':') { err = true; return 0; }
                pos++;
                int64_t val_h = parse_value();
                if (err) return 0;
                int64_t mem_h = alloc_node(TAG_MEMBER, static_cast<int64_t>(kh), val_h, 0);
                if (first == 0) first = mem_h;
                else arena[static_cast<size_t>(last)].next_sibling = mem_h;
                last = mem_h;
                skip_ws();
                if (pos < len && buf[pos] == ',') { pos++; continue; }
                if (pos < len && buf[pos] == '}') { pos++; break; }
                err = true;
                return 0;
            }
            return alloc_node(TAG_OBJ, 0, first, 0);
        }
        if (c == '[') {
            pos++;
            skip_ws();
            int64_t first = 0, last = 0;
            if (pos < len && buf[pos] == ']') {
                pos++;
                return alloc_node(TAG_ARR, 0, 0, 0);
            }
            while (!err) {
                int64_t el_h = parse_value();
                if (err) return 0;
                if (first == 0) first = el_h;
                else arena[static_cast<size_t>(last)].next_sibling = el_h;
                last = el_h;
                skip_ws();
                if (pos < len && buf[pos] == ',') { pos++; continue; }
                if (pos < len && buf[pos] == ']') { pos++; break; }
                err = true;
                return 0;
            }
            return alloc_node(TAG_ARR, 0, first, 0);
        }
        if (c == '"') {
            uint64_t sh = parse_str_hash();
            if (err) return 0;
            return alloc_node(TAG_STR, static_cast<int64_t>(sh), 0, 0);
        }
        if (c == 't') {
            if (pos + 4 <= len && std::memcmp(buf + pos, "true", 4) == 0) {
                pos += 4;
                return alloc_node(TAG_BOOL, 1, 0, 0);
            }
            err = true;
            return 0;
        }
        if (c == 'f') {
            if (pos + 5 <= len && std::memcmp(buf + pos, "false", 5) == 0) {
                pos += 5;
                return alloc_node(TAG_BOOL, 0, 0, 0);
            }
            err = true;
            return 0;
        }
        if (c == 'n') {
            if (pos + 4 <= len && std::memcmp(buf + pos, "null", 4) == 0) {
                pos += 4;
                return alloc_node(TAG_NULL, 0, 0, 0);
            }
            err = true;
            return 0;
        }
        // Number
        int neg = 0;
        if (c == '-') { neg = 1; pos++; }
        if (pos >= len || buf[pos] < '0' || buf[pos] > '9') { err = true; return 0; }
        uint64_t int_part = 0;
        while (pos < len && buf[pos] >= '0' && buf[pos] <= '9') {
            int_part = ((int_part * 10ULL) + static_cast<uint64_t>(buf[pos] - '0')) & MASK47;
            pos++;
        }
        uint64_t frac4 = 0;
        if (pos < len && buf[pos] == '.') {
            pos++;
            if (pos >= len || buf[pos] < '0' || buf[pos] > '9') { err = true; return 0; }
            int fc = 0;
            while (pos < len && buf[pos] >= '0' && buf[pos] <= '9') {
                if (fc < 4) { frac4 = frac4 * 10ULL + static_cast<uint64_t>(buf[pos] - '0'); fc++; }
                pos++;
            }
            while (fc < 4) { frac4 *= 10ULL; fc++; }
        }
        int has_exp = 0, exp_neg = 0;
        uint64_t exp_val = 0;
        if (pos < len && (buf[pos] == 'e' || buf[pos] == 'E')) {
            has_exp = 1;
            pos++;
            if (pos < len && (buf[pos] == '+' || buf[pos] == '-')) {
                if (buf[pos] == '-') exp_neg = 1;
                pos++;
            }
            if (pos >= len || buf[pos] < '0' || buf[pos] > '9') { err = true; return 0; }
            while (pos < len && buf[pos] >= '0' && buf[pos] <= '9') {
                exp_val = ((exp_val * 10ULL) + static_cast<uint64_t>(buf[pos] - '0')) & 0xFFFFULL;
                pos++;
            }
        }
        uint64_t q = ((int_part * 10000ULL) + frac4) & MASK48;
        if (neg) q = (q ^ NEG_XOR) & MASK48;
        if (has_exp) q = (q ^ (((exp_val * 131ULL) + static_cast<uint64_t>(exp_neg)) & MASK48)) & MASK48;
        return alloc_node(TAG_NUM, static_cast<int64_t>(q), 0, 0);
    }
};

struct Stats {
    int64_t obj = 0, arr = 0, str = 0, num = 0, bl = 0, nl = 0;
    uint64_t chk = 0;
};

static Stats query_dom(const std::vector<JsonNode>& arena, int64_t root) {
    Stats st;
    std::vector<int64_t> stack;
    stack.reserve(1024);
    stack.push_back(root);
    while (!stack.empty()) {
        int64_t h = stack.back();
        stack.pop_back();
        const JsonNode& n = arena[static_cast<size_t>(h)];
        switch (n.tag) {
            case TAG_OBJ: st.obj++; break;
            case TAG_ARR: st.arr++; break;
            case TAG_STR: st.str++; break;
            case TAG_NUM: st.num++; break;
            case TAG_BOOL: st.bl++; break;
            case TAG_NULL: st.nl++; break;
            default: break;
        }
        uint64_t c = st.chk;
        st.chk = (((c * 31ULL) + static_cast<uint64_t>(n.tag) * 7ULL + static_cast<uint64_t>(n.payload)) ^ (c >> 5)) & MASK48;
        if (n.next_sibling != 0) stack.push_back(n.next_sibling);
        if (n.first_child != 0) stack.push_back(n.first_child);
    }
    return st;
}

int main(int argc, char** argv) {
    const char* path = argc > 1 ? argv[1] : std::getenv("OSS_JSON_FILE");
    if (!path) { std::cerr << "missing json path\n"; return 1; }
    int iters = argc > 2 ? std::atoi(argv[2]) : (std::getenv("OSS_JSON_ITERS") ? std::atoi(std::getenv("OSS_JSON_ITERS")) : 5);
    if (iters < 1) iters = 1;

    std::ifstream ifs(path, std::ios::binary | std::ios::ate);
    if (!ifs) { std::cerr << "failed to open " << path << "\n"; return 1; }
    size_t fsize = static_cast<size_t>(ifs.tellg());
    ifs.seekg(0);
    std::vector<uint8_t> data(fsize);
    if (fsize > 0 && !ifs.read(reinterpret_cast<char*>(data.data()), static_cast<std::streamsize>(fsize))) {
        return 1;
    }

    std::vector<double> times;
    Stats last;
    for (int it = 0; it < iters; it++) {
        auto t0 = std::chrono::steady_clock::now();
        Parser p(data.data(), data.size());
        int64_t root = p.parse_value();
        p.skip_ws();
        if (p.err || p.pos != p.len || root == 0) {
            std::cerr << "invalid json\n";
            return 2;
        }
        last = query_dom(p.arena, root);
        auto t1 = std::chrono::steady_clock::now();
        times.push_back(std::chrono::duration<double, std::milli>(t1 - t0).count());
    }
    std::sort(times.begin(), times.end());
    double med = times[times.size() / 2];
    double mb_s = (static_cast<double>(fsize) / (1024.0 * 1024.0)) / (med / 1000.0);
    std::printf(
        "NATIVEJSON: bytes=%zu obj=%lld arr=%lld str=%lld num=%lld bool=%lld null=%lld chk=%012llx ms=%.2f mb_s=%.2f\n",
        fsize, (long long)last.obj, (long long)last.arr, (long long)last.str,
        (long long)last.num, (long long)last.bl, (long long)last.nl,
        (unsigned long long)last.chk, med, mb_s);
    return 0;
}
