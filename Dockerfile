# syntax=docker/dockerfile:1
# Everything but the runtime image runs on the build host: the bridge, the Tabby app and the site are
# arch-independent and the server cross-compiles, so an arm64 image never compiles under QEMU.
ARG RUST_VERSION=1.100
ARG DEBIAN_RELEASE=trixie

FROM --platform=$BUILDPLATFORM oven/bun:1 AS bridge
WORKDIR /src/bridge
COPY bridge/package.json bridge/bun.lock ./
RUN bun install --frozen-lockfile
COPY bridge/ ./
RUN mkdir -p ../public/bridge && bun run build

# Only vendor/tabby's manifests, so its dependencies install again only when they change
FROM --platform=$BUILDPLATFORM oven/bun:1 AS webapp-manifests
WORKDIR /src
COPY vendor/tabby/ vendor/tabby/
RUN find vendor/tabby -type f ! -name package.json ! -name bun.lock ! -path 'vendor/tabby/patches/*' -delete \
    && find vendor/tabby -type d -empty -delete

# ----

FROM --platform=$BUILDPLATFORM rust:${RUST_VERSION}-slim-${DEBIAN_RELEASE} AS chef
ARG CARGO_LEPTOS_VERSION=0.3.13
ARG CARGO_CHEF_VERSION=0.1.78
ARG BINARYEN_VERSION=123
ARG BINARYEN_SHA256_X86_64=e959f2170af4c20c552e9de3a0253704d6a9d2766e8fdb88e4d6ac4bae9388fe
ARG BINARYEN_SHA256_AARCH64=4b6bd61ba6cd3b18c993b4657d93426c782f9b91b74be0d38018cd8be1319376
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl pkg-config \
    && rm -rf /var/lib/apt/lists/*
# Pinned and built from crates.io, which checksums every crate, instead of a script piped from a branch
RUN cargo install --locked "cargo-chef@${CARGO_CHEF_VERSION}" "cargo-leptos@${CARGO_LEPTOS_VERSION}" \
    && rm -rf "$CARGO_HOME/registry" \
    && rustup target add wasm32-unknown-unknown
# cargo-leptos takes wasm-opt from PATH before downloading its own
RUN arch="$(uname -m)" \
    && case "$arch" in x86_64) sum="$BINARYEN_SHA256_X86_64" ;; aarch64) sum="$BINARYEN_SHA256_AARCH64" ;; \
        *) echo "no binaryen checksum for $arch" >&2; exit 1 ;; esac \
    && curl -fsSL -o /tmp/binaryen.tar.gz "https://github.com/WebAssembly/binaryen/releases/download/version_${BINARYEN_VERSION}/binaryen-version_${BINARYEN_VERSION}-${arch}-linux.tar.gz" \
    && echo "$sum  /tmp/binaryen.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/binaryen.tar.gz -C /opt && rm /tmp/binaryen.tar.gz \
    && ln -s "/opt/binaryen-version_${BINARYEN_VERSION}/bin/wasm-opt" /usr/local/bin/wasm-opt
# leptos_config reads it at compile time
ENV LEPTOS_OUTPUT_NAME=tabby-web
WORKDIR /src

# The app's SSH client: vendor/tabby's crates/tabby-ssh-web for wasm32 (what webapp/scripts/ssh-wasm.mjs does).
# ring compiles C for wasm32 with clang; wasm-bindgen-cli must match the crate's wasm-bindgen.
FROM chef AS ssh-wasm
ARG WASM_BINDGEN_VERSION=0.2.130
RUN apt-get update && apt-get install -y --no-install-recommends clang && rm -rf /var/lib/apt/lists/* \
    && cargo install --locked "wasm-bindgen-cli@${WASM_BINDGEN_VERSION}" && rm -rf "$CARGO_HOME/registry"
COPY vendor/tabby/crates/ vendor/tabby/crates/
RUN cargo build --release --locked --target wasm32-unknown-unknown --manifest-path vendor/tabby/crates/tabby-ssh-web/Cargo.toml \
    && wasm-bindgen --target web --out-dir /ssh-wasm --out-name tabby_ssh_web \
        vendor/tabby/crates/tabby-ssh-web/target/wasm32-unknown-unknown/release/tabby_ssh_web.wasm \
    && wasm-opt -Os --strip-debug --strip-producers /ssh-wasm/tabby_ssh_web_bg.wasm -o /ssh-wasm/tabby_ssh_web_bg.wasm

# The Tabby app, from the vendor/tabby submodule (`git submodule update --init` before building the image)
FROM --platform=$BUILDPLATFORM oven/bun:1 AS webapp
WORKDIR /src
COPY --from=webapp-manifests /src/vendor/tabby/ vendor/tabby/
RUN cd vendor/tabby && bun install --frozen-lockfile
COPY vendor/tabby/ vendor/tabby/
COPY webapp/ webapp/
COPY --from=ssh-wasm /ssh-wasm /ssh-wasm
RUN cd webapp && TABBY_SSH_WASM=/ssh-wasm bun run build && test -f ../public/tabby-app/version.json

# ----

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
RUN cargo chef prepare --recipe-path recipe.json

# ----

FROM chef AS site
COPY --from=planner /src/recipe.json recipe.json
# The RUSTFLAGS `cargo leptos build --split` sets, or every dependency is built again there
RUN RUSTFLAGS="-Clink-args=--emit-relocs" cargo chef cook --profile wasm-release --target wasm32-unknown-unknown --target-dir target/front \
        -p tabby-app --no-default-features --features hydrate --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY style/ style/
COPY public/ public/
COPY --from=bridge /src/public/bridge public/bridge
COPY --from=webapp /src/public/tabby-app public/tabby-app
# --split: the admin routes are lazy and ship as their own WASM chunks. --precompress writes the .br/.gz
# siblings the server sends to browsers that accept them; already-compressed formats don't need them
RUN cargo leptos build --release --split --precompress --frontend-only --cargo-locked \
    && test -d target/site/pkg \
    && find target/site -regextype egrep -regex '.*\.(woff2?|png|jpe?g|gif|webp|ico)\.(br|gz)' -delete

# ----

FROM chef AS server
ARG TARGETARCH
RUN case "$TARGETARCH" in \
        amd64) triple=x86_64-unknown-linux-gnu; gcc=gcc-x86-64-linux-gnu; libc=libc6-dev-amd64-cross ;; \
        arm64) triple=aarch64-unknown-linux-gnu; gcc=gcc-aarch64-linux-gnu; libc=libc6-dev-arm64-cross ;; \
        *) echo "unsupported TARGETARCH $TARGETARCH" >&2; exit 1 ;; \
    esac \
    && echo "$triple" > /triple \
    && rustup target add "$triple" \
    && if [ "$(rustc -vV | sed -n 's/^host: //p')" != "$triple" ]; then \
        apt-get update && apt-get install -y --no-install-recommends "$gcc" "$libc" && rm -rf /var/lib/apt/lists/*; \
    fi
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --target "$(cat /triple)" -p tabby-server --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
RUN cargo build --release --locked --target "$(cat /triple)" -p tabby-server --bin tabby \
    && cp "target/$(cat /triple)/release/tabby" /tabby

# ----

# The server and its site as plain files, for the release tarballs:
# `docker buildx build --target dist --output type=local,dest=out`
FROM scratch AS dist
COPY --from=server /tabby /tabby
COPY --from=site /src/target/site /site
COPY LICENSE README.md /

# ----

FROM debian:${DEBIAN_RELEASE}-slim AS base
# The server runs as `tabby` (uid/gid 1000); /data is the place for a SQLite database volume
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 1000 tabby \
    && useradd --system --uid 1000 --gid tabby --home-dir /data --no-create-home --shell /usr/sbin/nologin tabby \
    && install -d -o tabby -g tabby -m 0750 /data
COPY --from=server /tabby /usr/local/lib/tabby/tabby
COPY scripts/docker/tabby.sh /usr/local/bin/tabby
COPY scripts/docker/entrypoint.sh /usr/local/bin/docker-entrypoint.sh

FROM base
WORKDIR /app
COPY --from=site /src/target/site /app/site
ENV PORT=8080 \
    LEPTOS_OUTPUT_NAME=tabby-web \
    LEPTOS_SITE_ROOT=/app/site \
    LEPTOS_SITE_PKG_DIR=pkg \
    LEPTOS_SITE_ADDR=0.0.0.0:8080 \
    LEPTOS_ENV=PROD
EXPOSE 8080
# The server shuts down gracefully on SIGINT only
STOPSIGNAL SIGINT
# Starts as root to fix up volumes from older images, then `tabby` runs as the tabby user
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["tabby", "serve"]
