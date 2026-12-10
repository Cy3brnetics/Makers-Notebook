//! Acceptance tests for the Dockerfile parser and the built-in linter.

use mn_containers::dockerfile::parse;
use mn_containers::lint::{lint, lint_project, rules, Severity};

const D1: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const D2: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";

fn good() -> String {
    format!(
        r#"# syntax=docker/dockerfile:1
FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS build
RUN apk add --no-cache go-1.26
WORKDIR /src
COPY . .
RUN CGO_ENABLED=0 go build -o /out/app .

FROM cgr.dev/chainguard/static:latest@{D2}
LABEL org.opencontainers.image.title="app" org.opencontainers.image.description="demo"
COPY --from=build /out/app /usr/local/bin/app
USER 65532:65532
ENV PORT=8080
EXPOSE 8080
HEALTHCHECK CMD ["/usr/local/bin/app", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/app"]
"#
    )
}

/// A minimal pinned, labelled, non-root final stage to append to bad snippets
/// so each case only trips the rule under test.
fn tail() -> String {
    format!(
        "FROM cgr.dev/chainguard/static:latest@{D2}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532:65532\nENTRYPOINT [\"/app\"]\n"
    )
}

fn rule_ids(text: &str) -> Vec<String> {
    lint(text).findings.iter().map(|f| f.rule.clone()).collect()
}

fn has(text: &str, rule: &str) -> bool {
    rule_ids(text).iter().any(|r| r == rule)
}

#[test]
fn a_hardened_multi_stage_file_has_no_findings() {
    let report = lint(&good());
    assert!(report.findings.is_empty(), "unexpected findings: {:#?}", report.findings);
    assert!(report.passes());
}

#[test]
fn every_rule_is_documented() {
    let all = rules();
    for id in [
        "root-user",
        "unpinned-image",
        "pipe-to-shell",
        "secret-in-arg-env",
        "secret-literal",
        "add-local",
        "add-remote",
        "final-not-minimal",
        "non-wolfi-base",
        "pkg-cache",
        "no-workdir",
        "expose-mismatch",
        "expose-invalid",
        "shell-form",
        "no-healthcheck",
        "missing-labels",
        "sudo",
        "chmod-777",
        "maintainer",
        "no-dockerignore",
        "parse-error",
    ] {
        let r = all.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("rule {id} missing from rules()"));
        assert!(!r.title.is_empty() && !r.help.is_empty(), "{id} needs a title and help");
    }
}

#[test]
fn root_user_in_the_final_stage_is_an_error() {
    let no_user = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nLABEL org.opencontainers.image.title=\"t\"\nENTRYPOINT [\"/bin/true\"]\n");
    let f = lint(&no_user);
    let hit = f.findings.iter().find(|f| f.rule == "root-user").expect("no USER is flagged");
    assert_eq!(hit.severity, Severity::Error);
    assert_eq!(hit.line, 1, "absence findings point at the final FROM");

    for user in ["root", "0", "0:0", "root:root"] {
        let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nLABEL org.opencontainers.image.title=\"t\"\nUSER {user}\nENTRYPOINT [\"/bin/true\"]\n");
        assert!(has(&t, "root-user"), "USER {user} must be flagged");
    }
    // A builder stage may run as root; only the final stage counts.
    let builder_root = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nUSER root\nRUN true\n{}", tail());
    assert!(!has(&builder_root, "root-user"));
    // The last USER wins.
    let back_to_root = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nUSER root\nENTRYPOINT [\"/bin/true\"]\n");
    assert!(has(&back_to_root, "root-user"));
    // USER inherited from a previous stage counts.
    let inherited = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS base\nUSER 65532:65532\nFROM base\nLABEL org.opencontainers.image.title=\"t\"\nENTRYPOINT [\"/bin/true\"]\n");
    assert!(!has(&inherited, "root-user"), "{:#?}", lint(&inherited).findings);
}

#[test]
fn unpinned_images_warn_and_latest_is_called_out() {
    let t = "FROM node:22-alpine AS web\nRUN true\nFROM node\nUSER 1000\nLABEL org.opencontainers.image.title=\"t\"\nCMD [\"node\"]\n";
    let r = lint(t);
    let pins: Vec<_> = r.findings.iter().filter(|f| f.rule == "unpinned-image").collect();
    assert_eq!(pins.len(), 2, "{pins:#?}");
    assert!(pins.iter().all(|f| f.severity == Severity::Warning));
    assert!(pins.iter().any(|f| f.line == 3 && f.message.contains("latest")), "implicit latest is named: {pins:#?}");
    // COPY --from=<external image> is an image reference too.
    let copy_from = format!("{}COPY --from=cgr.dev/chainguard/static:latest /etc/passwd /etc/passwd\n", tail());
    assert!(has(&copy_from, "unpinned-image"));
    // Stage names and scratch are not images.
    let stages = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS build\nRUN true\nFROM scratch\nCOPY --from=build /x /x\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/x\"]\n");
    assert!(!has(&stages, "unpinned-image"), "{:#?}", lint(&stages).findings);
}

#[test]
fn piping_downloads_into_a_shell_is_an_error() {
    for run in [
        "RUN curl -fsSL https://example.com/install.sh | sh",
        "RUN wget -qO- https://example.com/i | bash -s -- --yes",
        "RUN curl -s https://example.com/x | sudo bash",
        "RUN bash <(curl -s https://example.com/x)",
        "RUN sh -c \"$(curl -fsSL https://example.com/x)\"",
        "RUN curl https://example.com/get.py | python3",
    ] {
        let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\n{run}\n{}", tail());
        let r = lint(&t);
        let hit = r.findings.iter().find(|f| f.rule == "pipe-to-shell").unwrap_or_else(|| panic!("missed: {run}"));
        assert_eq!(hit.severity, Severity::Error);
        assert_eq!(hit.line, 2);
    }
    let verified = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nRUN curl -fsSLo /tmp/x.tgz https://example.com/x.tgz && echo \"abc  /tmp/x.tgz\" | sha256sum -c -\n{}", tail());
    assert!(!has(&verified, "pipe-to-shell"));
}

#[test]
fn secrets_in_arg_and_env_are_errors_by_name_or_value() {
    for line in [
        "ENV API_KEY=abc123",
        "ARG NPM_TOKEN",
        "ENV AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI",
        "ENV DB_PASSWORD changeme",
        "ARG GITHUB_TOKEN=x",
        "ENV NOTHING_TO_SEE=ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "ENV A=1 JWT_SECRET=hunter2",
    ] {
        let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\n{line}\n{}", tail());
        let r = lint(&t);
        let hit = r.findings.iter().find(|f| f.rule == "secret-in-arg-env").unwrap_or_else(|| panic!("missed: {line}"));
        assert_eq!(hit.severity, Severity::Error);
        assert!(!hit.message.contains("hunter2") && !hit.message.contains("ghp_"), "findings never echo the secret: {}", hit.message);
    }
    for ok in ["ENV TOKENIZERS_PARALLELISM=false", "ENV POSTGRES_PASSWORD_FILE=/run/secrets/pg", "ENV PORT=8080", "ARG TARGETARCH", "ENV KEYBOARD=us"] {
        let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\n{ok}\n{}", tail());
        assert!(!has(&t, "secret-in-arg-env"), "false positive: {ok}: {:#?}", lint(&t).findings);
    }
}

#[test]
fn known_secret_formats_elsewhere_are_errors() {
    let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nRUN git clone https://ghp_abcdefghijklmnopqrstuvwxyz0123456789@github.com/acme/app\n{}", tail());
    let r = lint(&t);
    let hit = r.findings.iter().find(|f| f.rule == "secret-literal").expect("token in RUN");
    assert_eq!(hit.severity, Severity::Error);
    assert!(!hit.message.contains("ghp_"));
}

#[test]
fn add_is_for_archives_and_verified_urls_only() {
    let local = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nWORKDIR /app\nADD . /app\n{}", tail());
    assert!(has(&local, "add-local"));
    let archive = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nADD rootfs.tar.gz /\n{}", tail());
    assert!(!has(&archive, "add-local"));
    let remote = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nADD https://example.com/x.tgz /x.tgz\n{}", tail());
    assert!(has(&remote, "add-remote"));
    let checked = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nADD --checksum=sha256:24454f830cdb571e2c4ad15481119c43b3cafd48dd869a9b2945d1036d1dc68d https://example.com/x.tgz /x.tgz\n{}", tail());
    assert!(!has(&checked, "add-remote") && !has(&checked, "add-local"));
}

#[test]
fn the_final_image_must_be_minimal() {
    let dev = "FROM cgr.dev/chainguard/python:latest-dev\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"python\"]\n";
    assert!(has(dev, "final-not-minimal"));
    let tools = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nRUN apk add --no-cache build-base git\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/bin/true\"]\n");
    let r = lint(&tools);
    let hit = r.findings.iter().find(|f| f.rule == "final-not-minimal").expect("compilers in the final stage");
    assert_eq!(hit.line, 2);
    let apt = "FROM debian:trixie\nRUN apt-get update && apt-get install -y --no-install-recommends gcc && rm -rf /var/lib/apt/lists/*\nLABEL org.opencontainers.image.title=\"t\"\nUSER 1000\nENTRYPOINT [\"/bin/true\"]\n";
    assert!(has(apt, "final-not-minimal"));
    assert!(has(apt, "non-wolfi-base"));
    assert_eq!(lint(apt).findings.iter().find(|f| f.rule == "non-wolfi-base").unwrap().severity, Severity::Info);
    // Build tools in a builder stage are the point of multi-stage builds.
    let builder = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nRUN apk add --no-cache build-base\n{}", tail());
    assert!(!has(&builder, "final-not-minimal"));
}

#[test]
fn package_manager_caches_left_in_the_final_stage_warn() {
    for run in [
        "RUN apk add ca-certificates-bundle",
        "RUN apk update && apk add --upgrade tzdata",
        "RUN apt-get update && apt-get install -y tzdata",
        "RUN pip install flask",
        "RUN npm install -g serve",
    ] {
        let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\n{run}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/bin/true\"]\n");
        assert!(has(&t, "pkg-cache"), "missed: {run}: {:#?}", lint(&t).findings);
    }
    for run in [
        "RUN apk add --no-cache tzdata",
        "RUN apt-get update && apt-get install -y tzdata && rm -rf /var/lib/apt/lists/*",
        "RUN pip install --no-cache-dir flask",
        "RUN --mount=type=cache,target=/root/.cache/pip pip install flask",
        "RUN npm install -g serve && npm cache clean --force",
    ] {
        let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\n{run}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/bin/true\"]\n");
        assert!(!has(&t, "pkg-cache"), "false positive: {run}: {:#?}", lint(&t).findings);
    }
    // Caches in a builder stage never reach the final image.
    let builder = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nRUN apk add go\n{}", tail());
    assert!(!has(&builder, "pkg-cache"));
}

#[test]
fn relative_paths_need_an_explicit_workdir() {
    let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nCOPY . .\n{}", tail());
    assert!(has(&t, "no-workdir"));
    let rel = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nWORKDIR app\n{}", tail());
    assert!(has(&rel, "no-workdir"));
    let ok = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nWORKDIR /app\nCOPY . .\n{}", tail());
    assert!(!has(&ok, "no-workdir"));
}

#[test]
fn exposed_ports_must_match_what_the_app_listens_on() {
    let env = format!("FROM cgr.dev/chainguard/static:latest@{D2}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENV PORT=3000\nEXPOSE 8080\nHEALTHCHECK CMD [\"/app\",\"health\"]\nENTRYPOINT [\"/app\"]\n");
    assert!(has(&env, "expose-mismatch"));
    let flag = format!("FROM cgr.dev/chainguard/static:latest@{D2}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nEXPOSE 8000\nHEALTHCHECK CMD [\"/app\",\"health\"]\nENTRYPOINT [\"/venv/bin/uvicorn\", \"app:app\", \"--host\", \"0.0.0.0\", \"--port\", \"9000\"]\n");
    assert!(has(&flag, "expose-mismatch"));
    let ok = format!("FROM cgr.dev/chainguard/static:latest@{D2}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nEXPOSE 9000/tcp\nHEALTHCHECK CMD [\"/app\",\"health\"]\nENTRYPOINT [\"/venv/bin/uvicorn\", \"app:app\", \"--port=9000\"]\n");
    assert!(!has(&ok, "expose-mismatch"), "{:#?}", lint(&ok).findings);
    for bad in ["EXPOSE 70000", "EXPOSE http", "EXPOSE 0"] {
        let t = format!("{}{bad}\n", tail());
        let r = lint(&t);
        let hit = r.findings.iter().find(|f| f.rule == "expose-invalid").unwrap_or_else(|| panic!("missed {bad}"));
        assert_eq!(hit.severity, Severity::Error);
    }
}

#[test]
fn shell_form_warns_and_fails_without_a_shell() {
    let wolfi = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nCMD node server.js\n");
    let r = lint(&wolfi);
    assert_eq!(r.findings.iter().find(|f| f.rule == "shell-form").expect("shell form").severity, Severity::Warning);
    let distroless = format!("FROM cgr.dev/chainguard/static:latest@{D2}\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT /app --serve\n");
    let r = lint(&distroless);
    assert_eq!(r.findings.iter().find(|f| f.rule == "shell-form").expect("shell form").severity, Severity::Error);
    let run_in_static = format!("FROM cgr.dev/chainguard/static:latest@{D2}\nRUN mkdir /data\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/app\"]\n");
    let r = lint(&run_in_static);
    let hit = r.findings.iter().find(|f| f.rule == "shell-form").expect("RUN in a shell-less stage");
    assert_eq!((hit.severity, hit.line), (Severity::Error, 2));
}

#[test]
fn advisory_rules_are_info() {
    let t = format!("FROM cgr.dev/chainguard/static:latest@{D2}\nMAINTAINER someone\nUSER 65532\nEXPOSE 8080\nENTRYPOINT [\"/app\"]\n");
    let r = lint(&t);
    for id in ["no-healthcheck", "missing-labels", "maintainer"] {
        let hit = r.findings.iter().find(|f| f.rule == id).unwrap_or_else(|| panic!("missing {id}: {:#?}", r.findings));
        assert_eq!(hit.severity, Severity::Info);
    }
    assert!(r.passes(), "info findings alone still pass");
    assert_eq!(r.count(Severity::Info), 3);
}

#[test]
fn sudo_and_world_writable_permissions_warn() {
    let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1} AS b\nRUN sudo apk add --no-cache go\nRUN chmod -R 777 /app\n{}", tail());
    assert!(has(&t, "sudo"));
    assert!(has(&t, "chmod-777"));
}

#[test]
fn ignore_comments_apply_to_the_next_instruction_or_the_file() {
    let next = "# mn-lint ignore=unpinned-image -- our CI base, pinned upstream\nFROM registry.example.com/base:1\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/app\"]\n";
    assert!(!has(next, "unpinned-image"), "{:#?}", lint(next).findings);
    let global = format!("# mn-lint global ignore=missing-labels,no-healthcheck -- internal tool\nFROM cgr.dev/chainguard/static:latest@{D2}\nUSER 65532\nEXPOSE 80\nENTRYPOINT [\"/app\"]\n");
    let r = lint(&global);
    assert!(!has(&global, "missing-labels") && !has(&global, "no-healthcheck"), "{:#?}", r.findings);
    assert_eq!(r.ignored, 2, "suppressed findings are counted");
    // An ignore only covers the instruction right after it.
    let only_next = "# mn-lint ignore=unpinned-image\nFROM a/b:1 AS x\nRUN true\nFROM c/d:2\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/app\"]\n";
    let r = lint(only_next);
    let lines: Vec<usize> = r.findings.iter().filter(|f| f.rule == "unpinned-image").map(|f| f.line).collect();
    assert_eq!(lines, vec![4]);
}

#[test]
fn parse_errors_are_reported() {
    let no_from = "RUN echo hi\n";
    assert!(has(no_from, "parse-error"));
    let heredoc = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nRUN <<EOF\necho never closed\n");
    assert!(has(&heredoc, "parse-error"));
    let unknown = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nFROBNICATE yes\n{}", tail());
    assert!(has(&unknown, "parse-error"));
}

#[test]
fn parser_joins_continuations_skips_comments_and_reads_heredocs() {
    let t = "# syntax=docker/dockerfile:1\nFROM cgr.dev/chainguard/wolfi-base:latest AS build\nRUN apk add --no-cache \\\n    # the compiler\n    build-base \\\n    go-1.26\nRUN <<EOF\napk add curl\nFROM not-an-instruction\nEOF\nCOPY [\"a b\", \"/dst/\"]\nENTRYPOINT [\"/bin/app\", \"--flag\"]\n";
    let df = parse(t);
    let kw: Vec<&str> = df.instructions.iter().map(|i| i.keyword.as_str()).collect();
    assert_eq!(kw, vec!["FROM", "RUN", "RUN", "COPY", "ENTRYPOINT"]);
    let run = &df.instructions[1];
    assert_eq!((run.line, run.end_line), (3, 6));
    assert!(run.args.contains("build-base") && run.args.contains("go-1.26") && !run.args.contains("compiler"), "{}", run.args);
    let here = &df.instructions[2];
    assert_eq!(here.line, 7);
    assert_eq!(here.heredocs.len(), 1);
    assert_eq!(here.heredocs[0].name, "EOF");
    assert!(here.heredocs[0].body.contains("apk add curl"));
    assert_eq!(df.instructions[3].line, 11);
    assert_eq!(df.instructions[3].exec.as_deref(), Some(&["a b".to_string(), "/dst/".to_string()][..]));
    assert_eq!(df.instructions[4].exec.as_ref().map(|v| v.len()), Some(2));
    assert_eq!(df.stages.len(), 1);
    assert_eq!(df.stages[0].name.as_deref(), Some("build"));
    assert_eq!(df.stages[0].base, "cgr.dev/chainguard/wolfi-base:latest");
    assert_eq!(df.directives, vec![("syntax".to_string(), "docker/dockerfile:1".to_string())]);
}

#[test]
fn parser_honours_the_escape_directive_and_global_args() {
    let t = "# escape=`\nARG BASE=cgr.dev/chainguard/static:latest\nFROM ${BASE}\nRUN echo a `\n    b\n";
    let df = parse(t);
    assert_eq!(df.escape, '`');
    assert_eq!(df.instructions.iter().find(|i| i.keyword == "RUN").unwrap().args.trim(), "echo a     b");
    assert_eq!(df.stages[0].base_resolved, "cgr.dev/chainguard/static:latest");
    // The resolved reference is what the pin rule checks.
    let r = lint(t);
    assert!(r.findings.iter().any(|f| f.rule == "unpinned-image" && f.line == 3), "{:#?}", r.findings);
}

#[test]
fn heredoc_bodies_are_checked_like_run_lines() {
    let t = format!("FROM cgr.dev/chainguard/wolfi-base:latest@{D1}\nRUN <<EOF\nset -e\napk add tzdata\nEOF\nLABEL org.opencontainers.image.title=\"t\"\nUSER 65532\nENTRYPOINT [\"/bin/true\"]\n");
    assert!(has(&t, "pkg-cache"), "{:#?}", lint(&t).findings);
}

#[test]
fn findings_are_sorted_and_have_line_numbers() {
    let t = "FROM node:22\nRUN curl -s https://x.example | sh\nCMD node .\n";
    let r = lint(t);
    let lines: Vec<usize> = r.findings.iter().map(|f| f.line).collect();
    let mut sorted = lines.clone();
    sorted.sort();
    assert_eq!(lines, sorted);
    assert!(r.findings.iter().all(|f| f.line >= 1 && f.line <= 3));
    assert!(!r.passes());
    assert!(r.count(Severity::Error) >= 2, "pipe-to-shell and root-user: {:#?}", r.findings);
}

#[test]
fn the_repo_server_dockerfile_gets_the_expected_findings() {
    // A copy of docker/Dockerfile (Maker's Notebook server) as of this crate's creation.
    let t = include_str!("fixtures/mn-server.Dockerfile");
    let r = lint(t);
    let mut got: Vec<(String, usize)> = r.findings.iter().map(|f| (f.rule.clone(), f.line)).collect();
    got.sort();
    let unpinned: Vec<_> = got.iter().filter(|(r, _)| r == "unpinned-image").collect();
    assert_eq!(unpinned.len(), 2, "node:22-alpine and rust:1-alpine: {got:?}");
    assert!(got.iter().any(|(r, _)| r == "missing-labels"));
    assert!(!got.iter().any(|(r, _)| r == "root-user" || r == "shell-form" || r == "expose-mismatch" || r == "pipe-to-shell"), "{got:?}");
    assert_eq!(r.count(Severity::Error), 0, "{:#?}", r.findings);
}

#[test]
fn project_lint_finds_dockerfiles_and_a_missing_dockerignore() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Dockerfile"), good()).unwrap();
    std::fs::create_dir_all(dir.path().join("server")).unwrap();
    std::fs::write(dir.path().join("server/Containerfile"), "FROM node:22\nCMD node .\n").unwrap();
    std::fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
    std::fs::write(dir.path().join("node_modules/pkg/Dockerfile"), "FROM x\n").unwrap();
    let p = lint_project(dir.path());
    let files: Vec<&str> = p.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(files, vec!["Dockerfile", "server/Containerfile"], "node_modules is skipped");
    let missing: Vec<_> = p.files.iter().flat_map(|f| f.report.findings.iter().map(move |x| (f.path.as_str(), x))).filter(|(_, f)| f.rule == "no-dockerignore").collect();
    assert_eq!(missing.len(), 1, "only the Dockerfile with COPY . needs one: {missing:?}");
    assert_eq!(missing[0].0, "Dockerfile");
    std::fs::write(dir.path().join(".dockerignore"), ".git\n.env\n").unwrap();
    let p = lint_project(dir.path());
    assert!(!p.files.iter().any(|f| f.report.findings.iter().any(|x| x.rule == "no-dockerignore")));
}
