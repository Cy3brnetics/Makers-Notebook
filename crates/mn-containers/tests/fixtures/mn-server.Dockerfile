# syntax=docker/dockerfile:1.7
# Maker's Notebook server: the browser version (PWA), sync hub and serial
# proxy in one sealed image. Multi-arch (linux/amd64, linux/arm64) by
# cross-compiling on the build machine, so no emulation is needed:
#
#   docker buildx build -f docker/Dockerfile --platform linux/amd64,linux/arm64 -t makers-notebook-server .
#
# The final image is `scratch`: a static musl binary, the web client, nothing else.

# ---- web client (platform-independent; built once on the build machine)
FROM --platform=$BUILDPLATFORM node:22-alpine AS web
WORKDIR /src
COPY package.json package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --ignore-scripts --no-audit --no-fund
COPY index.html vite.config.ts svelte.config.js tsconfig.json ./
COPY public public
COPY src src
COPY src-tauri/icons src-tauri/icons
RUN npm run build:web && find dist-web -name '*.map' -delete

# ---- server binary, cross-compiled with zig as the C toolchain (SQLite, zstd, ring)
FROM --platform=$BUILDPLATFORM rust:1-alpine AS server
ARG TARGETARCH
RUN apk add --no-cache musl-dev zig cargo-zigbuild || (apk add --no-cache musl-dev zig && cargo install --locked cargo-zigbuild)
RUN rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    case "$TARGETARCH" in amd64) T=x86_64-unknown-linux-musl ;; arm64) T=aarch64-unknown-linux-musl ;; *) echo "unsupported $TARGETARCH"; exit 1 ;; esac; \
    cargo zigbuild --release --locked -p mn-server --target "$T"; \
    cp "target/$T/release/mn-server" /mn-server; \
    mkdir -p /empty-data

# ---- final image
FROM scratch
COPY --from=server /mn-server /mn-server
COPY --from=web /src/dist-web /web
COPY --from=server --chown=65532:65532 /empty-data /data
ENV MN_DATA=/data MN_WEB=/web MN_LISTEN=0.0.0.0:8080 MN_PUBLIC_URL=http://localhost:8080
USER 65532:65532
EXPOSE 8080
VOLUME ["/data"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD ["/mn-server", "healthcheck"]
ENTRYPOINT ["/mn-server"]
CMD ["serve"]
