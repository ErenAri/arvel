#include <cstdint>
#include <cstdio>
#include <vector>

struct JsonNode {
    int64_t tag;
    int64_t val;
    size_t child;
    size_t next;
};

static void push_int(std::vector<uint8_t>& buf, int64_t x) {
    if (x == 0) { buf.push_back('0'); return; }
    int64_t rev = 0;
    int digits = 0;
    while (x > 0) { rev = rev * 10 + (x % 10); x /= 10; digits++; }
    for (int i = 0; i < digits; i++) { buf.push_back((uint8_t)('0' + (rev % 10))); rev /= 10; }
}

static std::vector<uint8_t> build_json_payload(int64_t records) {
    std::vector<uint8_t> buf;
    buf.reserve((size_t)records * 48 + 16);
    buf.push_back('[');
    for (int64_t i = 0; i < records; i++) {
        if (i > 0) buf.push_back(',');
        const char* p1 = "{\"a\":";
        for (const char* s = p1; *s; s++) buf.push_back((uint8_t)*s);
        push_int(buf, i);
        const char* p2 = ",\"b\":[";
        for (const char* s = p2; *s; s++) buf.push_back((uint8_t)*s);
        push_int(buf, i + 1);
        buf.push_back(',');
        push_int(buf, i * 3 + 7);
        const char* p3 = "],\"s\":\"x\\n\"}";
        for (const char* s = p3; *s; s++) buf.push_back((uint8_t)*s);
    }
    buf.push_back(']');
    return buf;
}

static size_t skip_ws(const std::vector<uint8_t>& buf, size_t p) {
    while (p < buf.size() && (buf[p] == ' ' || buf[p] == '\n' || buf[p] == '\r' || buf[p] == '\t')) p++;
    return p;
}

static size_t parse_value(std::vector<JsonNode>& dom, const std::vector<uint8_t>& buf, size_t& pos) {
    size_t p = skip_ws(buf, pos);
    pos = p;
    if (p >= buf.size()) return 0;
    uint8_t ch = buf[p];
    if (ch == '[') {
        pos = p + 1;
        size_t first = 0, last = 0;
        int64_t count = 0;
        while (true) {
            p = skip_ws(buf, pos);
            if (p >= buf.size() || buf[p] == ']') { pos = p + 1; break; }
            pos = p;
            size_t child = parse_value(dom, buf, pos);
            if (first == 0) first = child; else dom[last].next = child;
            last = child;
            count++;
            p = skip_ws(buf, pos);
            pos = (p < buf.size() && buf[p] == ',') ? p + 1 : p;
        }
        size_t id = dom.size();
        dom.push_back({4, count, first, 0});
        return id;
    } else if (ch == '{') {
        pos = p + 1;
        size_t first = 0, last = 0;
        int64_t count = 0;
        while (true) {
            p = skip_ws(buf, pos);
            if (p >= buf.size() || buf[p] == '}') { pos = p + 1; break; }
            pos = p;
            size_t key_h = parse_value(dom, buf, pos);
            p = skip_ws(buf, pos);
            if (p < buf.size() && buf[p] == ':') p++;
            pos = p;
            size_t val_h = parse_value(dom, buf, pos);
            dom[key_h].child = val_h;
            if (first == 0) first = key_h; else dom[last].next = key_h;
            last = key_h;
            count++;
            p = skip_ws(buf, pos);
            pos = (p < buf.size() && buf[p] == ',') ? p + 1 : p;
        }
        size_t id = dom.size();
        dom.push_back({5, count, first, 0});
        return id;
    } else if (ch == '"') {
        p++;
        int64_t h = 1469598103LL;
        while (p < buf.size()) {
            uint8_t c = buf[p];
            if (c == '"') { p++; break; }
            if (c == '\\' && p + 1 < buf.size()) {
                p++;
                h = (int64_t)(((uint64_t)(h ^ (int64_t)buf[p]) * 16777619ULL) & 281474976710655ULL);
            } else {
                h = (int64_t)(((uint64_t)(h ^ (int64_t)c) * 16777619ULL) & 281474976710655ULL);
            }
            p++;
        }
        pos = p;
        size_t id = dom.size();
        dom.push_back({3, h, 0, 0});
        return id;
    } else {
        int64_t val = 0;
        while (p < buf.size() && buf[p] >= '0' && buf[p] <= '9') {
            val = val * 10 + (buf[p] - '0');
            p++;
        }
        pos = p;
        size_t id = dom.size();
        dom.push_back({2, val, 0, 0});
        return id;
    }
}

int main() {
    const int64_t records = 50000;
    auto buf = build_json_payload(records);
    std::vector<JsonNode> dom;
    dom.reserve((size_t)records * 10 + 1);
    dom.push_back({0, 0, 0, 0});
    size_t pos = 0;
    size_t root = parse_value(dom, buf, pos);

    std::vector<size_t> stack;
    stack.reserve(1024);
    stack.push_back(root);
    int64_t checksum = 0;
    while (!stack.empty()) {
        size_t h = stack.back();
        stack.pop_back();
        const JsonNode& nd = dom[h];
        uint64_t c = (uint64_t)checksum * 31ULL + (uint64_t)nd.tag * 7ULL + (uint64_t)nd.val;
        checksum = (int64_t)((c ^ ((uint64_t)checksum >> 5)) & 281474976710655ULL);
        if (nd.next != 0) stack.push_back(nd.next);
        if (nd.child != 0) stack.push_back(nd.child);
    }
    std::printf("0x%016llx\n", (unsigned long long)checksum);
    return 0;
}
