#include "limits.hpp"
#include <algorithm>
#include <cstdio>

int main() {
    for (int lo = -12; lo <= 12; ++lo)
        for (int hi = lo; hi <= 12; ++hi)
            for (int x = -32; x <= 32; ++x)
                if (migration::limit(x, lo, hi) != std::clamp(x, lo, hi)) return 1;
    std::puts("C++ host passed");
}
