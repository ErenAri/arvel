# PR-ready Dockerfile snippet for hanabi1224/Programming-Language-Benchmarks (ARVEL)
FROM ubuntu:24.04

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git build-essential clang-22 llvm-22-dev mold \
    && rm -rf /var/lib/apt/lists/*

# Install Rust toolchain to build the ARVEL compiler CLI from source
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
ENV PATH="/root/.cargo/bin:${PATH}"

WORKDIR /opt/arvel
RUN git clone --depth 1 https://github.com/ErenAri/arvel.git . \
    && cargo build --release --bin arvel \
    && cp target/release/arvel /usr/local/bin/arvel

# Example build command used by hanabi1224 runner:
# arvel build /src/app --release --out /app/bin
ENTRYPOINT ["arvel"]
