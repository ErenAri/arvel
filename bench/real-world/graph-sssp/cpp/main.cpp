#include <cstdint>
#include <cstdio>
#include <utility>
#include <vector>

static constexpr size_t NUM_NODES = 16384;
static constexpr int64_t INF_DIST = 1000000000000LL;

struct Edge {
    size_t to;
    int64_t weight;
    size_t next;
};

struct MinHeap {
    std::vector<int64_t> dist;
    std::vector<size_t> node;
    MinHeap(size_t cap) { dist.reserve(cap); node.reserve(cap); }

    void push(int64_t d, size_t n) {
        size_t i = dist.size();
        dist.push_back(d);
        node.push_back(n);
        while (i > 0) {
            size_t p = (i - 1) >> 1;
            if (dist[i] < dist[p]) {
                std::swap(dist[i], dist[p]);
                std::swap(node[i], node[p]);
                i = p;
            } else break;
        }
    }

    bool pop(int64_t& out_d, size_t& out_n) {
        if (dist.empty()) return false;
        out_d = dist[0]; out_n = node[0];
        int64_t ld = dist.back(); dist.pop_back();
        size_t ln = node.back(); node.pop_back();
        size_t len = dist.size();
        if (len > 0) {
            dist[0] = ld; node[0] = ln;
            size_t i = 0;
            while (true) {
                size_t l = (i << 1) + 1, r = l + 1, s = i;
                if (l < len && dist[l] < dist[s]) s = l;
                if (r < len && dist[r] < dist[s]) s = r;
                if (s == i) break;
                std::swap(dist[i], dist[s]);
                std::swap(node[i], node[s]);
                i = s;
            }
        }
        return true;
    }
};

int main() {
    std::vector<size_t> head(NUM_NODES, 0);
    std::vector<Edge> edges;
    edges.reserve(NUM_NODES * 8 + 1);
    edges.push_back({0, 0, 0});

    int64_t rng = 123456789;
    for (size_t i = 0; i < NUM_NODES; i++) {
        size_t h = 0;
        for (int k = 0; k < 8; k++) {
            uint64_t u = (uint64_t)rng * 6364136223846793005ULL + 1442695040888963407ULL;
            rng = (int64_t)(((int64_t)u >> 1) & 281474976710655LL);
            size_t dst = (k == 0) ? ((i + 1) & (NUM_NODES - 1)) : ((size_t)rng & (NUM_NODES - 1));
            int64_t w = (rng & 255) + 1;
            size_t eid = edges.size();
            edges.push_back({dst, w, h});
            h = eid;
        }
        head[i] = h;
    }

    std::vector<int64_t> dists(NUM_NODES, INF_DIST);
    dists[0] = 0;
    MinHeap heap(NUM_NODES * 2);
    heap.push(0, 0);

    int64_t du; size_t u;
    while (heap.pop(du, u)) {
        if (du > dists[u]) continue;
        size_t eh = head[u];
        while (eh != 0) {
            const Edge& e = edges[eh];
            int64_t nd = du + e.weight;
            if (nd < dists[e.to]) {
                dists[e.to] = nd;
                heap.push(nd, e.to);
            }
            eh = e.next;
        }
    }

    int64_t checksum = 0;
    for (int64_t d : dists) {
        uint64_t c = (uint64_t)checksum * 31ULL + (uint64_t)d;
        checksum = (int64_t)((c ^ ((uint64_t)checksum >> 5)) & 281474976710655ULL);
    }
    std::printf("0x%016llx\n", (unsigned long long)checksum);
    return 0;
}
