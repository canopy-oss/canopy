# Canopy server production image with embedded web UI and shipped first-party plugins.
#
# Customizing default plugins in a derived image:
#   FROM ghcr.io/canopy-oss/canopy-server:latest
#   COPY ./my-plugins/*.tgz /etc/canopy/plugins/
#
# Shipped plugins live in /usr/local/share/canopy/plugins and are discovered
# automatically. Drop-in .tgz archives in /etc/canopy/plugins are layered on top
# and override shipped plugins with the same npm package name.

ARG RUST_IMAGE=rust:1-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim
ARG WASM_BINDGEN_VERSION=0.2.128
ARG CARGO_CHEF_VERSION=0.1.73

FROM ${RUST_IMAGE} AS chef

ARG WASM_BINDGEN_VERSION
ARG CARGO_CHEF_VERSION

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        clang \
        cmake \
        lld \
        libdbus-1-dev \
        libssl-dev \
        nodejs \
        npm \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

RUN rustup target add wasm32-unknown-unknown \
    && cargo install --locked wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}" \
    && cargo install --locked cargo-chef --version "${CARGO_CHEF_VERSION}"

ENV CARGO_INCREMENTAL=0 \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=lld" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=lld"

WORKDIR /src

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder

# 1. Pre-build the standalone LTO WASM runtime so unrelated workspace changes reuse this layer.
COPY canopy-app-web/runtime canopy-app-web/runtime
RUN cargo build \
    --manifest-path canopy-app-web/runtime/Cargo.toml \
    --target wasm32-unknown-unknown \
    --config 'target.wasm32-unknown-unknown.rustflags=["-C", "link-arg=-zstack-size=8388608", "--cfg", "getrandom_backend=\"custom\""]' \
    --release

# 2. Pre-compile workspace dependencies (cached across source-only edits via cargo-chef).
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json \
        -p canopy-server --bin canopy-server \
    && cargo chef cook --release --locked --no-default-features --recipe-path recipe.json \
        -p canopy-cli --bin canopy \
    && cargo chef cook --release --locked --recipe-path recipe.json \
        -p canopy-app-web-bridge --target wasm32-unknown-unknown --target-dir canopy-app-web/bridge/target

# 3. Compile workspace crates and pack shipped first-party plugins.
COPY . .

RUN cargo build --release --locked -p canopy-server --bin canopy-server \
    && cargo build --release --locked --no-default-features -p canopy-cli --bin canopy

RUN mkdir -p /out/share/canopy/plugins \
    && for plugin in workspace chat todo document; do \
        ./target/release/canopy plugin build --manifest-path "plugins/${plugin}" \
        && npm pack --ignore-scripts --silent \
            --pack-destination /out/share/canopy/plugins \
            "/src/plugins/${plugin}" >/dev/null; \
    done

FROM ${RUNTIME_IMAGE} AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 --system canopy \
    && useradd --uid 10001 --gid 10001 --system --home-dir /var/lib/canopy --shell /usr/sbin/nologin canopy \
    && mkdir -p \
        /usr/local/share/canopy/plugins \
        /etc/canopy/plugins \
        /var/lib/canopy \
        /var/cache/canopy/plugins \
    && chown -R 10001:10001 /var/lib/canopy /var/cache/canopy

COPY --from=builder /src/target/release/canopy-server /usr/local/bin/canopy-server
COPY --from=builder /out/share/canopy/plugins/*.tgz /usr/local/share/canopy/plugins/

ENV CANOPY_SERVER_LISTEN=0.0.0.0:3000 \
    CANOPY_SERVER_DATA_DIR=/var/lib/canopy \
    CANOPY_SERVER_PLUGIN_CACHE__DIRECTORY=/var/cache/canopy/plugins \
    CANOPY_SERVER_DEFAULT_PLUGINS__DIRECTORY=/etc/canopy/plugins

USER 10001:10001

EXPOSE 3000

ENTRYPOINT ["/usr/local/bin/canopy-server"]
