#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <string>
#include <thread>
#include <vector>

struct Slot {
    uint64_t hash = 0;
    uint32_t name_off = 0;
    uint32_t name_len = 0;
    int64_t min_v = 10000;
    int64_t max_v = -10000;
    int64_t sum = 0;
    int64_t count = 0;
};

static constexpr uint32_t TABLE_CAP = 2048;
static constexpr uint32_t TABLE_MASK = TABLE_CAP - 1;

struct Table {
    std::vector<Slot> slots;
    std::vector<char> names;
    Table() : slots(TABLE_CAP) { names.reserve(16384); }

    void record(const char* name, uint32_t len, uint64_t h, int64_t temp) {
        uint32_t idx = (uint32_t)h & TABLE_MASK;
        while (true) {
            Slot& s = slots[idx];
            if (s.count == 0) {
                s.hash = h;
                s.name_off = (uint32_t)names.size();
                s.name_len = len;
                names.insert(names.end(), name, name + len);
                s.min_v = temp;
                s.max_v = temp;
                s.sum = temp;
                s.count = 1;
                return;
            }
            if (s.hash == h && s.name_len == len &&
                std::memcmp(names.data() + s.name_off, name, len) == 0) {
                if (temp < s.min_v) s.min_v = temp;
                if (temp > s.max_v) s.max_v = temp;
                s.sum += temp;
                s.count += 1;
                return;
            }
            idx = (idx + 1) & TABLE_MASK;
        }
    }

    void merge_from(const Table& other) {
        for (const auto& os : other.slots) {
            if (os.count == 0) continue;
            const char* name = other.names.data() + os.name_off;
            uint32_t idx = (uint32_t)os.hash & TABLE_MASK;
            while (true) {
                Slot& s = slots[idx];
                if (s.count == 0) {
                    s = os;
                    s.name_off = (uint32_t)names.size();
                    names.insert(names.end(), name, name + os.name_len);
                    break;
                }
                if (s.hash == os.hash && s.name_len == os.name_len &&
                    std::memcmp(names.data() + s.name_off, name, os.name_len) == 0) {
                    if (os.min_v < s.min_v) s.min_v = os.min_v;
                    if (os.max_v > s.max_v) s.max_v = os.max_v;
                    s.sum += os.sum;
                    s.count += os.count;
                    break;
                }
                idx = (idx + 1) & TABLE_MASK;
            }
        }
    }
};

static inline void parse_chunk(const char* data, size_t start, size_t end, Table& tbl) {
    size_t i = start;
    while (i < end) {
        size_t name_start = i;
        uint64_t h = 1469598103934665603ULL;
        while (i < end && data[i] != ';') {
            h = (h ^ (uint8_t)data[i]) * 1099511628211ULL;
            i++;
        }
        uint32_t nlen = (uint32_t)(i - name_start);
        if (i >= end) break;
        i++; /* skip ';' */
        int64_t neg = 1;
        if (data[i] == '-') { neg = -1; i++; }
        int64_t val = 0;
        if (data[i + 1] == '.') {
            val = (data[i] - '0') * 10 + (data[i + 2] - '0');
            i += 3;
        } else {
            val = (data[i] - '0') * 100 + (data[i + 1] - '0') * 10 + (data[i + 3] - '0');
            i += 4;
        }
        if (i < end && data[i] == '\r') i++;
        if (i < end && data[i] == '\n') i++;
        tbl.record(data + name_start, nlen, h, val * neg);
    }
}

static inline int64_t round_mean(int64_t sum, int64_t count) {
    if (sum >= 0) return (sum * 2 + count) / (2 * count);
    return -(((-sum) * 2 + count - 1) / (2 * count));
}

static void fmt_tenths(std::string& out, int64_t v) {
    if (v < 0) { out.push_back('-'); v = -v; }
    out += std::to_string(v / 10);
    out.push_back('.');
    out.push_back((char)('0' + (v % 10)));
}

int main(int argc, char** argv) {
    const char* path = argc > 1 ? argv[1] : std::getenv("OSS_1BRC_FILE");
    if (!path) { std::fprintf(stderr, "missing input file\n"); return 1; }
    std::ifstream ifs(path, std::ios::binary | std::ios::ate);
    if (!ifs) { std::fprintf(stderr, "cannot open %s\n", path); return 1; }
    size_t sz = (size_t)ifs.tellg();
    ifs.seekg(0);
    std::vector<char> buf(sz + 8, 0);
    ifs.read(buf.data(), (std::streamsize)sz);

    unsigned nthreads = std::thread::hardware_concurrency();
    if (nthreads == 0) nthreads = 4;
    if (nthreads > 8) nthreads = 8;
    if (sz < 65536) nthreads = 1;

    std::vector<size_t> bounds(nthreads + 1);
    bounds[0] = 0;
    bounds[nthreads] = sz;
    for (unsigned t = 1; t < nthreads; t++) {
        size_t pos = (sz * t) / nthreads;
        while (pos < sz && buf[pos] != '\n') pos++;
        if (pos < sz) pos++;
        bounds[t] = pos;
    }

    std::vector<Table> tables(nthreads);
    std::vector<std::thread> threads;
    for (unsigned t = 0; t < nthreads; t++) {
        threads.emplace_back([&, t]() {
            parse_chunk(buf.data(), bounds[t], bounds[t + 1], tables[t]);
        });
    }
    for (auto& th : threads) th.join();

    Table merged;
    for (const auto& t : tables) merged.merge_from(t);

    struct OutRow { std::string name; int64_t mn, mean, mx; };
    std::vector<OutRow> rows;
    for (const auto& s : merged.slots) {
        if (s.count == 0) continue;
        rows.push_back({
            std::string(merged.names.data() + s.name_off, s.name_len),
            s.min_v, round_mean(s.sum, s.count), s.max_v
        });
    }
    std::sort(rows.begin(), rows.end(), [](const OutRow& a, const OutRow& b) {
        return a.name < b.name;
    });

    std::string out;
    out.reserve(rows.size() * 32);
    out.push_back('{');
    for (size_t i = 0; i < rows.size(); i++) {
        if (i > 0) out += ", ";
        out += rows[i].name;
        out.push_back('=');
        fmt_tenths(out, rows[i].mn);
        out.push_back('/');
        fmt_tenths(out, rows[i].mean);
        out.push_back('/');
        fmt_tenths(out, rows[i].mx);
    }
    out += "}\n";
    std::fwrite(out.data(), 1, out.size(), stdout);
    return 0;
}
