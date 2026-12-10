# syntax=docker/dockerfile:1
# mn-lint global ignore=final-not-minimal -- a sandbox image is a toolchain on purpose
# Maker's Notebook sandbox image (node): the toolchain AI-written code runs in.
#
# The app builds it once (the tag carries a hash of this file) and runs every
# command in it as nonroot (65532) with no network unless a run asks for it,
# a read-only root filesystem, no capabilities, pids/memory/CPU limits and a
# throwaway copy of the project at /work. Package caches live in per-project
# volumes under /cache, owned by nonroot through these directories.

FROM cgr.dev/chainguard/wolfi-base:latest
RUN apk add --no-cache bash git nodejs-24 npm pnpm \
 && mkdir -p /work /cache/npm /cache/pnpm \
 && chown 65532:65532 /work /cache/npm /cache/pnpm
LABEL org.opencontainers.image.title="mn-sandbox-node" \
      org.opencontainers.image.description="Maker's Notebook sandbox: node toolchain on Wolfi" \
      org.opencontainers.image.base.name="cgr.dev/chainguard/wolfi-base:latest" \
      dev.makersnotebook.sandbox.image="node" \
      dev.makersnotebook.template="sandbox-node"
WORKDIR /work
USER 65532:65532
