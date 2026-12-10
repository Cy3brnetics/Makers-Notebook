# syntax=docker/dockerfile:1
# mn-lint global ignore=final-not-minimal -- a sandbox image is a toolchain on purpose
# Maker's Notebook sandbox image ({{stack}}): the toolchain AI-written code runs in.
#
# The app builds it once (the tag carries a hash of this file) and runs every
# command in it as nonroot (65532) with no network unless a run asks for it,
# a read-only root filesystem, no capabilities, pids/memory/CPU limits and a
# throwaway copy of the project at /work. Package caches live in per-project
# volumes under /cache, owned by nonroot through these directories.

FROM {{base_image}}
RUN apk add --no-cache {{packages}} \
 && mkdir -p /work{{cache_dirs}} \
 && chown 65532:65532 /work{{cache_dirs}}
{{labels}}
WORKDIR /work
USER 65532:65532
