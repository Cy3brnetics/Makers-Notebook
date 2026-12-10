# syntax=docker/dockerfile:1
# mn-lint global ignore=final-not-minimal -- a sandbox image is a toolchain on purpose
# Maker's Notebook sandbox image (python): the toolchain AI-written code runs in.
#
# The app builds it once (the tag carries a hash of this file) and runs every
# command in it as nonroot (65532) with no network unless a run asks for it,
# a read-only root filesystem, no capabilities, pids/memory/CPU limits and a
# throwaway copy of the project at /work. Package caches live in per-project
# volumes under /cache, owned by nonroot through these directories.

FROM cgr.dev/chainguard/wolfi-base:latest
RUN apk add --no-cache bash git py3.13-pip python-3.13 uv \
 && mkdir -p /work /cache/pip /cache/uv /cache/venv \
 && chown 65532:65532 /work /cache/pip /cache/uv /cache/venv
LABEL org.opencontainers.image.title="mn-sandbox-python" \
      org.opencontainers.image.description="Maker's Notebook sandbox: python toolchain on Wolfi" \
      org.opencontainers.image.base.name="cgr.dev/chainguard/wolfi-base:latest" \
      dev.makersnotebook.sandbox.image="python" \
      dev.makersnotebook.template="sandbox-python"
WORKDIR /work
USER 65532:65532
