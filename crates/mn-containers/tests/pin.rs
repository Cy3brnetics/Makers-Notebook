//! Acceptance tests for digest pinning (the pure part: finding image
//! references and rewriting them). Resolving digests needs a runtime and is
//! covered in tests/docker.rs. Pinning only ever happens when the user asks.

use mn_containers::pin::{apply_pins, image_refs, is_digest, PinMode, RefKind};
use std::collections::BTreeMap;

const A: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

const FILE: &str = "# syntax=docker/dockerfile:1
# build stage
FROM --platform=$BUILDPLATFORM cgr.dev/chainguard/wolfi-base:latest AS build
RUN --mount=type=bind,from=cgr.dev/chainguard/go:latest-dev,source=/usr/bin/go,target=/go true
FROM build AS test
FROM scratch AS empty
FROM cgr.dev/chainguard/static:latest@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
COPY --from=build /out/app /app
COPY --from=cgr.dev/chainguard/static:latest /etc/passwd /etc/passwd
USER 65532:65532
";

#[test]
fn finds_every_external_image_reference() {
    let refs = image_refs(FILE);
    let got: Vec<(usize, RefKind, &str, bool)> = refs.iter().map(|r| (r.line, r.kind, r.name.as_str(), r.digest.is_some())).collect();
    assert_eq!(
        got,
        vec![
            (3, RefKind::From, "cgr.dev/chainguard/wolfi-base:latest", false),
            (4, RefKind::MountFrom, "cgr.dev/chainguard/go:latest-dev", false),
            (7, RefKind::From, "cgr.dev/chainguard/static:latest", true),
            (9, RefKind::CopyFrom, "cgr.dev/chainguard/static:latest", false),
        ]
    );
}

#[test]
fn missing_only_pins_unpinned_refs_and_touches_nothing_else() {
    let pins = BTreeMap::from([
        ("cgr.dev/chainguard/wolfi-base:latest".to_string(), A.to_string()),
        ("cgr.dev/chainguard/static:latest".to_string(), B.to_string()),
    ]);
    let out = apply_pins(FILE, &pins, PinMode::MissingOnly);
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(lines[2], format!("FROM --platform=$BUILDPLATFORM cgr.dev/chainguard/wolfi-base:latest@{A} AS build"));
    assert_eq!(lines[6], "FROM cgr.dev/chainguard/static:latest@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc", "already pinned: left alone");
    assert_eq!(lines[8], format!("COPY --from=cgr.dev/chainguard/static:latest@{B} /etc/passwd /etc/passwd"));
    assert_eq!(lines[3], "RUN --mount=type=bind,from=cgr.dev/chainguard/go:latest-dev,source=/usr/bin/go,target=/go true", "no pin given: unchanged");
    assert_eq!(out.missing, vec!["cgr.dev/chainguard/go:latest-dev".to_string()]);
    assert_eq!(out.changes.len(), 2);
    // Every other line is byte-for-byte the same, including the trailing newline.
    for (i, (a, b)) in FILE.lines().zip(out.text.lines()).enumerate() {
        if ![2, 8].contains(&i) {
            assert_eq!(a, b, "line {}", i + 1);
        }
    }
    assert!(out.text.ends_with('\n'));
    // Running it again changes nothing.
    let again = apply_pins(&out.text, &pins, PinMode::MissingOnly);
    assert!(again.changes.is_empty());
    assert_eq!(again.text, out.text);
}

#[test]
fn refresh_replaces_existing_digests_only_when_asked() {
    let pins = BTreeMap::from([("cgr.dev/chainguard/static:latest".to_string(), B.to_string())]);
    let out = apply_pins(FILE, &pins, PinMode::Refresh);
    assert!(out.text.contains(&format!("FROM cgr.dev/chainguard/static:latest@{B}\n")), "{}", out.text);
    assert!(!out.text.contains("cccc"));
    let change = out.changes.iter().find(|c| c.line == 7).unwrap();
    assert_eq!(change.from, "cgr.dev/chainguard/static:latest@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc");
    assert_eq!(change.to, format!("cgr.dev/chainguard/static:latest@{B}"));
}

#[test]
fn bad_digests_are_never_written() {
    let pins = BTreeMap::from([("cgr.dev/chainguard/wolfi-base:latest".to_string(), "sha256:xyz".to_string())]);
    let out = apply_pins(FILE, &pins, PinMode::MissingOnly);
    assert_eq!(out.text, FILE);
    assert!(out.missing.contains(&"cgr.dev/chainguard/wolfi-base:latest".to_string()));
    assert!(is_digest(A));
    assert!(!is_digest("sha256:ABC"));
    assert!(!is_digest("md5:aaaa"));
}

#[test]
fn variable_and_stage_refs_are_skipped() {
    let t = "ARG BASE=cgr.dev/chainguard/static:latest\nFROM ${BASE} AS base\nFROM base AS x\n";
    let refs = image_refs(t);
    assert!(refs.is_empty(), "variables can't be pinned in place: {refs:?}");
}
