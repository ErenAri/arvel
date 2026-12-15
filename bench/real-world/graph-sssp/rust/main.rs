const NUM_NODES: usize = 16384;
const INF_DIST: i64 = 1_000_000_000_000;

struct Edge {
    to: usize,
    weight: i64,
    next: usize,
}

struct MinHeap {
    dist: Vec<i64>,
    node: Vec<usize>,
}

impl MinHeap {
    fn new(cap: usize) -> Self {
        Self { dist: Vec::with_capacity(cap), node: Vec::with_capacity(cap) }
    }

    fn push(&mut self, d: i64, n: usize) {
        let mut i = self.dist.len();
        self.dist.push(d);
        self.node.push(n);
        while i > 0 {
            let p = (i - 1) >> 1;
            if self.dist[i] < self.dist[p] {
                self.dist.swap(i, p);
                self.node.swap(i, p);
                i = p;
            } else {
                break;
            }
        }
    }

    fn pop(&mut self) -> Option<(i64, usize)> {
        if self.dist.is_empty() { return None; }
        let top = (self.dist[0], self.node[0]);
        let ld = self.dist.pop().unwrap();
        let ln = self.node.pop().unwrap();
        let len = self.dist.len();
        if len > 0 {
            self.dist[0] = ld;
            self.node[0] = ln;
            let mut i = 0;
            loop {
                let l = (i << 1) + 1;
                let r = l + 1;
                let mut smallest = i;
                if l < len && self.dist[l] < self.dist[smallest] { smallest = l; }
                if r < len && self.dist[r] < self.dist[smallest] { smallest = r; }
                if smallest == i { break; }
                self.dist.swap(i, smallest);
                self.node.swap(i, smallest);
                i = smallest;
            }
        }
        Some(top)
    }
}

fn main() {
    let mut head = vec![0usize; NUM_NODES];
    let mut edges = Vec::with_capacity(NUM_NODES * 8 + 1);
    edges.push(Edge { to: 0, weight: 0, next: 0 }); // sentinel 0

    let mut rng: i64 = 123456789;
    for i in 0..NUM_NODES {
        let mut h = 0usize;
        for k in 0..8 {
            rng = ((rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)) >> 1) & 281474976710655;
            let dst = if k == 0 { (i + 1) & (NUM_NODES - 1) } else { (rng as usize) & (NUM_NODES - 1) };
            let w = (rng & 255) + 1;
            let eid = edges.len();
            edges.push(Edge { to: dst, weight: w, next: h });
            h = eid;
        }
        head[i] = h;
    }

    let mut dists = vec![INF_DIST; NUM_NODES];
    dists[0] = 0;
    let mut heap = MinHeap::new(NUM_NODES * 2);
    heap.push(0, 0);

    while let Some((du, u)) = heap.pop() {
        if du > dists[u] { continue; }
        let mut eh = head[u];
        while eh != 0 {
            let e = &edges[eh];
            let nd = du + e.weight;
            if nd < dists[e.to] {
                dists[e.to] = nd;
                heap.push(nd, e.to);
            }
            eh = e.next;
        }
    }

    let mut checksum: i64 = 0;
    for &d in &dists {
        checksum = (checksum.wrapping_mul(31).wrapping_add(d) ^ (checksum >> 5)) & 281474976710655;
    }
    println!("0x{:016x}", checksum as u64);
}
