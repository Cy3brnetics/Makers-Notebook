//! The built-in Dockerfile linter: hard-coded rules in the spirit of
//! hadolint, tuned for hardened Wolfi images. Every template passes it once
//! pinned; on a user's Dockerfile it reports findings with line numbers.
//!
//! Suppress a rule for the next instruction with
//! `# mn-lint ignore=rule-a,rule-b -- why`, or for the whole file with
//! `# mn-lint global ignore=rule -- why`. Suppressed findings are counted in
//! [`LintReport::ignored`].

use crate::dockerfile::{healthcheck_parts, image_name, key_values, parse, split_words, Dockerfile, Instruction};
use crate::util::{secret_kinds, secret_name};
use regex::Regex;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// A security problem or a file that cannot build/run as intended.
    Error,
    /// Hygiene and reproducibility: fix before shipping.
    Warning,
    /// Advice.
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    /// 1-based line of the instruction (the final `FROM` for "missing" findings).
    pub line: usize,
    pub message: String,
    pub help: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LintReport {
    /// Sorted by line, then severity, then rule.
    pub findings: Vec<Finding>,
    /// Findings suppressed by `mn-lint ignore` comments.
    pub ignored: usize,
}

impl LintReport {
    /// No errors and no warnings (advice is allowed).
    pub fn passes(&self) -> bool {
        !self.findings.iter().any(|f| f.severity != Severity::Info)
    }

    pub fn count(&self, s: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == s).count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rule {
    pub id: &'static str,
    pub severity: Severity,
    pub title: &'static str,
    pub help: &'static str,
}

const RULES: &[Rule] = &[
    Rule { id: "root-user", severity: Severity::Error, title: "Final image runs as root", help: "End the final stage with `USER 65532:65532` (Chainguard's nonroot). Root in a container is root on the files it can reach." },
    Rule { id: "unpinned-image", severity: Severity::Warning, title: "Image not pinned to a digest", help: "Tags move. Pin with Containers → Pin, which rewrites `image:tag` to `image:tag@sha256:…`; re-pin when you choose to update." },
    Rule { id: "pipe-to-shell", severity: Severity::Error, title: "Download piped into a shell", help: "`curl … | sh` runs whatever the server sends today. Install from Wolfi packages, or download, verify a checksum, then run." },
    Rule { id: "secret-in-arg-env", severity: Severity::Error, title: "Secret in ARG or ENV", help: "ENV is stored in the image config and ARG in its history. Use a BuildKit secret (`RUN --mount=type=secret,id=…`) at build time and inject secrets at run time." },
    Rule { id: "secret-literal", severity: Severity::Error, title: "Secret written into the Dockerfile", help: "Remove the credential and rotate it; anything in the Dockerfile ends up in image layers or history. Use a BuildKit secret mount." },
    Rule { id: "add-local", severity: Severity::Warning, title: "ADD for local files", help: "Use COPY for local files; ADD also unpacks archives and fetches URLs, which surprises reviewers." },
    Rule { id: "add-remote", severity: Severity::Warning, title: "ADD of a URL without a checksum", help: "Add `--checksum=sha256:…` so a changed download fails the build, or fetch and verify it in a build stage." },
    Rule { id: "final-not-minimal", severity: Severity::Warning, title: "Final image carries build tools", help: "Build in an earlier stage (Wolfi with compilers) and copy only the result into cgr.dev/chainguard/static or glibc-dynamic." },
    Rule { id: "non-wolfi-base", severity: Severity::Info, title: "Final image on a full distribution", help: "A Wolfi/Chainguard runtime (static, glibc-dynamic, or a staged rootfs) usually drops the CVE count to zero or near it. See the Containers templates." },
    Rule { id: "pkg-cache", severity: Severity::Warning, title: "Package manager cache left in the image", help: "Use `apk add --no-cache`, `pip install --no-cache-dir`, clean apt lists, or a BuildKit cache mount (`RUN --mount=type=cache,…`)." },
    Rule { id: "no-workdir", severity: Severity::Warning, title: "Relative path without WORKDIR", help: "Set an absolute `WORKDIR` before relative COPY/ADD destinations; otherwise files land wherever the base image left the working directory." },
    Rule { id: "expose-mismatch", severity: Severity::Warning, title: "EXPOSE does not match the app's port", help: "Make EXPOSE list the port the app listens on (its PORT variable or --port flag)." },
    Rule { id: "expose-invalid", severity: Severity::Error, title: "Malformed EXPOSE", help: "EXPOSE takes ports 1-65535, optionally a range and /tcp, /udp or /sctp." },
    Rule { id: "shell-form", severity: Severity::Warning, title: "Shell form command", help: "Use JSON (exec) form, e.g. `ENTRYPOINT [\"/usr/bin/app\"]`: the process gets signals directly, and distroless images have no /bin/sh to run shell form at all." },
    Rule { id: "no-healthcheck", severity: Severity::Info, title: "No HEALTHCHECK", help: "Add a HEALTHCHECK that uses the runtime itself (node -e fetch, python urllib, or an app `healthcheck` subcommand), not curl." },
    Rule { id: "missing-labels", severity: Severity::Info, title: "No OCI labels", help: "Add `org.opencontainers.image.title`, `.description` and `.source` labels so scanners and registries can tell what the image is." },
    Rule { id: "sudo", severity: Severity::Warning, title: "sudo in RUN", help: "Build steps already run as the stage's user; switch with USER instead of shipping sudo." },
    Rule { id: "chmod-777", severity: Severity::Warning, title: "World-writable permissions", help: "Give ownership to the app user (`COPY --chown=65532:65532`) instead of making files writable by everyone." },
    Rule { id: "maintainer", severity: Severity::Info, title: "MAINTAINER is deprecated", help: "Use `LABEL org.opencontainers.image.authors=…`." },
    Rule { id: "no-dockerignore", severity: Severity::Warning, title: "COPY . without a .dockerignore", help: "Without a .dockerignore, `COPY .` sends .git, .env files, keys and node_modules into the build. Add one (the templates include one)." },
    Rule { id: "parse-error", severity: Severity::Error, title: "Dockerfile does not parse", help: "Fix the reported line; Docker would refuse this file or read it differently than intended." },
];

pub fn rules() -> &'static [Rule] {
    RULES
}

fn rule(id: &str) -> &'static Rule {
    RULES.iter().find(|r| r.id == id).expect("known rule")
}

struct Raw {
    rule: &'static str,
    severity: Severity,
    line: usize,
    message: String,
}

#[derive(Default)]
struct Out(Vec<Raw>);

impl Out {
    fn add(&mut self, id: &'static str, line: usize, message: String) {
        let sev = rule(id).severity;
        self.0.push(Raw { rule: id, severity: sev, line, message });
    }
    fn add_sev(&mut self, id: &'static str, sev: Severity, line: usize, message: String) {
        self.0.push(Raw { rule: id, severity: sev, line, message });
    }
}

pub fn lint(text: &str) -> LintReport {
    let df = parse(text);
    let mut out = Out::default();
    check(&df, &mut out);
    finish(&df, out)
}

fn finish(df: &Dockerfile, out: Out) -> LintReport {
    let mut findings = Vec::new();
    let mut ignored = 0;
    let mut seen = BTreeSet::new();
    for r in out.0 {
        if !seen.insert((r.line, r.rule, r.message.clone())) {
            continue;
        }
        let local = df.instructions.iter().find(|i| i.line == r.line).is_some_and(|i| i.ignores.iter().any(|x| x == r.rule));
        if local || df.global_ignores.iter().any(|x| x == r.rule) {
            ignored += 1;
            continue;
        }
        findings.push(Finding { rule: r.rule.to_string(), severity: r.severity, line: r.line, message: r.message, help: rule(r.rule).help.to_string() });
    }
    findings.sort_by(|a, b| (a.line, a.severity, &a.rule).cmp(&(b.line, b.severity, &b.rule)));
    LintReport { findings, ignored }
}

// ------------------------------------------------------------------ helpers

fn is_scratch(r: &str) -> bool {
    r.eq_ignore_ascii_case("scratch")
}

/// The last path component of a repository, without registry or namespace.
fn short_repo(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

fn is_dev_image(r: &str) -> bool {
    let n = image_name(r);
    let tag = n.tag.unwrap_or("");
    let short = short_repo(n.repository);
    tag.ends_with("-dev") || tag == "dev" || short.ends_with("-dev") || matches!(short, "golang" | "rust" | "maven" | "gradle" | "sdk" | "buildpack-deps") || n.repository.contains("/dotnet/sdk")
}

/// Images whose default user is nonroot.
fn nonroot_by_default(r: &str) -> bool {
    let n = image_name(r);
    let tag = n.tag.unwrap_or("latest");
    if let Some(name) = n.repository.strip_prefix("cgr.dev/chainguard/") {
        return !tag.contains("dev") && matches!(name, "static" | "glibc-dynamic" | "python" | "node" | "jre" | "ruby" | "php" | "nginx" | "dotnet-runtime" | "aspnet-runtime");
    }
    n.repository.starts_with("gcr.io/distroless/") && tag.contains("nonroot")
}

/// Final images with no `/bin/sh`.
fn shell_less(r: &str) -> bool {
    if is_scratch(r) {
        return true;
    }
    let n = image_name(r);
    let tag = n.tag.unwrap_or("latest");
    if let Some(name) = n.repository.strip_prefix("cgr.dev/chainguard/") {
        return !tag.contains("dev") && matches!(name, "static" | "glibc-dynamic" | "python" | "node" | "jre" | "dotnet-runtime" | "aspnet-runtime");
    }
    n.repository.starts_with("gcr.io/distroless/") && !tag.contains("debug")
}

const FULL_DISTROS: &[&str] = &["debian", "ubuntu", "alpine", "centos", "fedora", "rockylinux", "almalinux", "amazonlinux", "oraclelinux", "archlinux", "node", "python", "golang", "rust", "ruby", "php", "openjdk", "eclipse-temurin", "amazoncorretto", "nginx", "httpd", "buildpack-deps"];

fn full_distro(r: &str) -> bool {
    let n = image_name(r);
    let repo = n.repository;
    if repo.contains("/ubi") || repo.starts_with("mcr.microsoft.com/dotnet/") || repo.starts_with("opensuse/") {
        return true;
    }
    // Docker Hub official images: `name` or `library/name` or `docker.io/library/name`.
    let hub = repo.strip_prefix("docker.io/").unwrap_or(repo);
    let hub = hub.strip_prefix("library/").unwrap_or(hub);
    !hub.contains('/') && FULL_DISTROS.contains(&hub)
}

/// Is `r` an external image (not a stage, not scratch, not a stage index)?
fn external(df: &Dockerfile, upto_stage: usize, r: &str) -> bool {
    !r.is_empty() && !is_scratch(r) && !r.chars().all(|c| c.is_ascii_digit()) && !df.stages.iter().take(upto_stage).any(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(r)))
}

fn check_pin(out: &mut Out, line: usize, r: &str) {
    if r.contains('$') {
        return;
    }
    let n = image_name(r);
    if n.digest.is_some_and(|d| d.starts_with("sha256:")) {
        return;
    }
    let msg = match n.tag {
        None | Some("latest") => format!("{r} uses the mutable tag latest; pin it to a digest"),
        Some(t) => format!("{r}: the tag {t} can move; pin it to a digest"),
    };
    out.add("unpinned-image", line, msg);
}

/// Values of `--mount=…,from=X,…`.
fn mount_froms(i: &Instruction) -> Vec<String> {
    i.flag_values("mount").into_iter().flat_map(|m| m.split(',').filter_map(|kv| kv.strip_prefix("from=")).map(str::to_string).collect::<Vec<_>>()).collect()
}

fn mount_targets(i: &Instruction) -> Vec<String> {
    i.flag_values("mount").into_iter().flat_map(|m| m.split(',').filter_map(|kv| kv.strip_prefix("target=").or_else(|| kv.strip_prefix("dst=")).or_else(|| kv.strip_prefix("destination="))).map(str::to_string).collect::<Vec<_>>()).collect()
}

static PIPE_SH: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let sh = r"(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:sh|bash|zsh|ash|dash|ksh|fish|python[0-9.]*|perl|ruby|node)\b";
    vec![
        Regex::new(&format!(r"(?i)\b(?:curl|wget)\b[^|;&\n]*\|\s*(?:sudo\s+(?:-\S+\s+)*)?(?:env\s+(?:\S+=\S+\s+)*)?{sh}")).expect("regex"),
        Regex::new(r"(?i)\b(?:sh|bash|zsh|ash|dash|ksh)\s+(?:-\S+\s+)*<\(\s*(?:curl|wget)\b").expect("regex"),
        Regex::new(r#"(?i)\b(?:sh|bash|zsh|ash|dash|ksh)\s+-c\s+["']?\$\(\s*(?:curl|wget)\b"#).expect("regex"),
    ]
});
static SUDO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[\s;&|(])sudo\s").expect("regex"));
static CHMOD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bchmod\s+(?:-[A-Za-z]+\s+|--[a-z-]+\s+)*(?:0?777|0?666|a\+rwx|ugo\+rwx|a\+w|o\+w|o\+rwx)\b").expect("regex"));
static HOST_PORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[\s/=\[(])(?:0\.0\.0\.0|127\.0\.0\.1|localhost|\[::\]|::|\*)?:(\d{2,5})(?:$|[/\s'\x22)\]])").expect("regex"));
static URL_PORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://(?:127\.0\.0\.1|localhost|0\.0\.0\.0|\[::1?\])(?::(\d{2,5}))?").expect("regex"));
static EXPOSE_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)(?:-(\d+))?(?:/(?:tcp|udp|sctp))?$").expect("regex"));

const ARCHIVES: &[&str] = &[".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tbz", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar.lz", ".tar.lzma"];

fn remote(src: &str) -> bool {
    let s = src.to_ascii_lowercase();
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("ftp://") || s.starts_with("git@") || s.starts_with("ssh://")
}

/// Packages installed by `apk add`, `apt-get install`, `yum/dnf install`.
fn installed_packages(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for seg in cmd.split(['\n', ';', '&', '|']) {
        let words = split_words(seg);
        let mut i = 0;
        while i < words.len() {
            let w = words[i].as_str();
            let next = words.get(i + 1).map(String::as_str);
            let start = match (w, next) {
                ("apk", Some("add")) => Some(i + 2),
                ("apt-get" | "apt" | "yum" | "dnf" | "microdnf" | "zypper", Some("install")) => Some(i + 2),
                _ => None,
            };
            if let Some(s) = start {
                for p in &words[s..] {
                    if p.starts_with('-') || p.starts_with('$') || p.is_empty() {
                        continue;
                    }
                    let name = p.split(['=', '<', '>', '~']).next().unwrap_or(p);
                    out.push(name.to_string());
                }
                break;
            }
            i += 1;
        }
    }
    out
}

fn build_tool(pkg: &str) -> bool {
    const EXACT: &[&str] = &["build-base", "build-essential", "gcc", "g++", "clang", "llvm", "make", "cmake", "autoconf", "automake", "libtool", "pkgconf", "pkg-config", "binutils", "git", "curl", "wget", "go", "golang", "rust", "cargo", "rustup", "npm", "pnpm", "yarn", "py3-pip", "python3-pip", "linux-headers"];
    EXACT.contains(&pkg)
        || pkg.ends_with("-dev")
        || pkg.ends_with("-devel")
        || (pkg.starts_with("go-1.") && pkg[5..].chars().all(|c| c.is_ascii_digit()))
        || (pkg.starts_with("rust-1.") && pkg[7..].chars().all(|c| c.is_ascii_digit()))
        || (pkg.starts_with("py3.") && pkg.ends_with("-pip"))
        || (pkg.starts_with("gcc-") && pkg[4..].chars().all(|c| c.is_ascii_digit()))
}

/// A word that is a shell command boundary-delimited token in `text`.
fn has_cmd(text: &str, cmd: &str) -> bool {
    let re = Regex::new(&format!(r"(?:^|[\s;&|(]){}(?:$|\s)", regex::escape(cmd).replace(r"\ ", r"\s+"))).expect("regex");
    re.is_match(text)
}

// -------------------------------------------------------------------- rules

fn check(df: &Dockerfile, out: &mut Out) {
    for issue in &df.issues {
        out.add("parse-error", issue.line, issue.message.clone());
    }
    let Some(fin) = df.final_stage() else { return };
    let chain = df.chain(fin);
    let chain_ins: Vec<&Instruction> = chain.iter().rev().flat_map(|s| df.stage_instructions(s).iter()).collect();
    let root = df.root_image(fin).to_string();

    // ---- per-instruction rules (all stages)
    for i in &df.instructions {
        let stage_idx = i.stage.unwrap_or(0);
        match i.keyword.as_str() {
            "FROM" => {
                let s = &df.stages[stage_idx];
                if s.from_stage.is_none() && external(df, stage_idx, &s.base_resolved) {
                    check_pin(out, i.line, &s.base_resolved);
                }
            }
            "COPY" | "ADD" => {
                if let Some(f) = i.flag("from") {
                    if external(df, stage_idx, f) {
                        check_pin(out, i.line, f);
                    }
                }
            }
            _ => {}
        }
        if i.keyword == "RUN" {
            for f in mount_froms(i) {
                if external(df, stage_idx, &f) {
                    check_pin(out, i.line, &f);
                }
            }
            let text = i.shell_text();
            if PIPE_SH.iter().any(|r| r.is_match(&text)) {
                out.add("pipe-to-shell", i.line, "a download is piped straight into an interpreter".into());
            }
            if SUDO.is_match(&text) {
                out.add("sudo", i.line, "sudo in a build step".into());
            }
            if CHMOD.is_match(&text) {
                out.add("chmod-777", i.line, "chmod makes files writable by every user".into());
            }
        }
        // Secrets.
        match i.keyword.as_str() {
            "ARG" | "ENV" => {
                for (k, v) in key_values(&i.args) {
                    let by_name = secret_name(&k);
                    let by_value = v.as_deref().map(secret_kinds).unwrap_or_default();
                    if by_name || !by_value.is_empty() {
                        let where_ = if i.keyword == "ENV" { "is stored in the image config" } else { "ends up in the build history" };
                        let why = if by_value.is_empty() { "its name says it holds a secret".to_string() } else { format!("its value looks like a {}", by_value.join(", ")) };
                        out.add("secret-in-arg-env", i.line, format!("{} {k}: {why}; it {where_}", i.keyword));
                    }
                }
            }
            "FROM" | "ONBUILD" => {}
            _ => {
                let kinds = secret_kinds(&i.shell_text());
                if !kinds.is_empty() {
                    out.add("secret-literal", i.line, format!("{} contains a {}", i.keyword, kinds.join(", ")));
                }
            }
        }
        if i.keyword == "ADD" {
            let words = i.words();
            if words.len() >= 2 {
                for src in &words[..words.len() - 1] {
                    if remote(src) {
                        if !i.has_flag("checksum") {
                            out.add("add-remote", i.line, format!("ADD {src} is not verified"));
                        }
                    } else if !ARCHIVES.iter().any(|ext| src.to_ascii_lowercase().ends_with(ext)) && i.heredocs.is_empty() {
                        out.add("add-local", i.line, format!("ADD {src}: use COPY for local files"));
                    }
                }
            }
        }
        if i.keyword == "MAINTAINER" {
            out.add("maintainer", i.line, "MAINTAINER is deprecated".into());
        }
        if i.keyword == "EXPOSE" {
            for tok in split_words(&i.args) {
                if tok.contains('$') {
                    continue;
                }
                let ok = EXPOSE_TOKEN.captures(&tok).is_some_and(|c| {
                    let a: u32 = c[1].parse().unwrap_or(0);
                    let b: u32 = c.get(2).map(|m| m.as_str().parse().unwrap_or(0)).unwrap_or(a);
                    (1..=65535).contains(&a) && (1..=65535).contains(&b) && a <= b
                });
                if !ok {
                    out.add("expose-invalid", i.line, format!("EXPOSE {tok} is not a port"));
                }
            }
        }
    }

    // ---- workdir (per stage)
    for s in &df.stages {
        let mut has_wd = df.chain(s).iter().skip(1).any(|p| df.stage_instructions(p).iter().any(|i| i.keyword == "WORKDIR"));
        for i in df.stage_instructions(s) {
            match i.keyword.as_str() {
                "WORKDIR" => {
                    let a = i.args.trim().trim_matches('"');
                    if !has_wd && !(a.starts_with('/') || a.starts_with('$') || a.chars().nth(1) == Some(':')) {
                        out.add("no-workdir", i.line, format!("WORKDIR {a} is relative"));
                    }
                    has_wd = true;
                }
                "COPY" | "ADD" => {
                    let words = i.words();
                    if let Some(dest) = words.last() {
                        let rel = !(dest.starts_with('/') || dest.starts_with('$') || dest.chars().nth(1) == Some(':'));
                        if rel && !has_wd && words.len() >= 2 {
                            out.add("no-workdir", i.line, format!("{} to {dest} with no WORKDIR set", i.keyword));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // ---- shell form where there is no shell
    for s in &df.stages {
        let shell_less_stage = shell_less(df.root_image(s));
        for i in df.stage_instructions(s) {
            if i.keyword == "RUN" && i.exec.is_none() && shell_less_stage {
                out.add_sev("shell-form", Severity::Error, i.line, format!("RUN in shell form on {}, which has no /bin/sh: the build fails", df.root_image(s)));
            }
        }
    }

    // ---- final stage rules
    let fin_line = fin.line;
    let fin_shell_less = shell_less(&root);

    // root user
    let user = chain_ins.iter().rev().find(|i| i.keyword == "USER");
    match user {
        Some(u) => {
            let name = u.args.trim().split(':').next().unwrap_or("").trim();
            if name == "root" || name == "0" {
                out.add("root-user", u.line, format!("USER {} runs the final image as root", u.args.trim()));
            }
        }
        None if nonroot_by_default(&root) => out.add_sev("root-user", Severity::Warning, fin_line, format!("no USER in the final stage; {root} defaults to nonroot, but say it explicitly")),
        None => out.add("root-user", fin_line, "no USER in the final stage, so it runs as the base image's default user (root)".into()),
    }

    // minimal final image
    if !root.contains('$') && is_dev_image(&root) {
        out.add("final-not-minimal", fin_line, format!("final image is based on {root}, a build image with a shell, a package manager and compilers"));
    }
    if full_distro(&root) {
        out.add("non-wolfi-base", fin_line, format!("final image is based on {root}"));
    }
    let mut env_in_chain: Vec<(String, Option<String>)> = Vec::new();
    for i in &chain_ins {
        if i.keyword == "ENV" {
            env_in_chain.extend(key_values(&i.args));
        }
        if i.keyword != "RUN" {
            continue;
        }
        let text = i.shell_text();
        let tools: Vec<String> = installed_packages(&text).into_iter().filter(|p| build_tool(p)).collect();
        if !tools.is_empty() {
            out.add("final-not-minimal", i.line, format!("the final stage installs build tools ({})", tools.join(", ")));
        }
        // caches
        let targets = mount_targets(i);
        let cache_mount = |needle: &str| targets.iter().any(|t| t.contains(needle));
        let env_set = |k: &str| env_in_chain.iter().any(|(n, v)| n == k && v.as_deref().is_some_and(|v| !v.is_empty() && v != "0" && v != "false"));
        let mut left = Vec::new();
        if (has_cmd(&text, "apk add") || has_cmd(&text, "apk upgrade") || has_cmd(&text, "apk update")) && !text.contains("--no-cache") && !text.contains("/var/cache/apk") && !cache_mount("/var/cache/apk") {
            left.push("apk");
        }
        if (has_cmd(&text, "apt-get install") || has_cmd(&text, "apt install")) && !text.contains("/var/lib/apt/lists") && !cache_mount("/var/lib/apt") && !cache_mount("/var/cache/apt") {
            left.push("apt");
        }
        if (has_cmd(&text, "yum install") || has_cmd(&text, "dnf install") || has_cmd(&text, "microdnf install")) && !text.contains("clean all") && !text.contains("/var/cache/yum") && !text.contains("/var/cache/dnf") {
            left.push("yum/dnf");
        }
        let uv = has_cmd(&text, "uv pip install") || has_cmd(&text, "uv sync");
        if uv && !text.contains("--no-cache") && !env_set("UV_NO_CACHE") && !cache_mount(".cache/uv") && !cache_mount("/cache/uv") {
            left.push("uv");
        }
        let pip_text = text.replace("uv pip install", "");
        if (has_cmd(&pip_text, "pip install") || has_cmd(&pip_text, "pip3 install") || has_cmd(&pip_text, "-m pip install")) && !pip_text.contains("--no-cache-dir") && !env_set("PIP_NO_CACHE_DIR") && !cache_mount(".cache/pip") && !cache_mount("/root/.cache") {
            left.push("pip");
        }
        if (has_cmd(&text, "npm install") || has_cmd(&text, "npm ci") || has_cmd(&text, "npm i")) && !text.contains("npm cache clean") && !cache_mount(".npm") && !env_in_chain.iter().any(|(n, _)| n.eq_ignore_ascii_case("npm_config_cache")) {
            left.push("npm");
        }
        if (has_cmd(&text, "yarn install") || has_cmd(&text, "yarn add")) && !text.contains("yarn cache clean") && !cache_mount("yarn") {
            left.push("yarn");
        }
        if (has_cmd(&text, "pnpm install") || has_cmd(&text, "pnpm add")) && !text.contains("pnpm store prune") && !cache_mount("pnpm") {
            left.push("pnpm");
        }
        if !left.is_empty() {
            out.add("pkg-cache", i.line, format!("{} cache left in the final image", left.join(", ")));
        }
    }

    // shell form commands in the final stage
    for i in df.stage_instructions(fin) {
        let is_cmd = matches!(i.keyword.as_str(), "CMD" | "ENTRYPOINT");
        let is_hc = i.keyword == "HEALTHCHECK" && !healthcheck_parts(&i.args).0;
        if (is_cmd || is_hc) && i.exec.is_none() && !i.args.trim().is_empty() {
            if fin_shell_less {
                out.add_sev("shell-form", Severity::Error, i.line, format!("{} in shell form on {root}, which has no /bin/sh: it cannot start", i.keyword));
            } else {
                out.add("shell-form", i.line, format!("{} in shell form", i.keyword));
            }
        }
    }

    // EXPOSE vs. the port the app uses
    let mut exposed: Vec<(u32, u32)> = Vec::new();
    for i in chain_ins.iter().filter(|i| i.keyword == "EXPOSE") {
        for tok in split_words(&i.args) {
            if let Some(c) = EXPOSE_TOKEN.captures(&tok) {
                let a: u32 = c[1].parse().unwrap_or(0);
                let b: u32 = c.get(2).map(|m| m.as_str().parse().unwrap_or(0)).unwrap_or(a);
                exposed.push((a, b));
            }
        }
    }
    if !exposed.is_empty() {
        let mut hints: Vec<(u32, usize, String)> = Vec::new();
        for i in &chain_ins {
            match i.keyword.as_str() {
                "ENV" => {
                    for (k, v) in key_values(&i.args) {
                        let ku = k.to_ascii_uppercase();
                        let Some(v) = v else { continue };
                        if (ku == "PORT" || ku.ends_with("_PORT")) && v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty() {
                            hints.push((v.parse().unwrap_or(0), i.line, format!("ENV {k}")));
                        } else if ku.contains("LISTEN") || ku.contains("BIND") || ku.ends_with("_ADDR") || ku.ends_with("_ADDRESS") {
                            if let Some(c) = HOST_PORT.captures(&format!(" {v} ")) {
                                hints.push((c[1].parse().unwrap_or(0), i.line, format!("ENV {k}")));
                            }
                        }
                    }
                }
                "CMD" | "ENTRYPOINT" | "HEALTHCHECK" => {
                    let words = if i.keyword == "HEALTHCHECK" { i.exec.clone().unwrap_or_else(|| split_words(healthcheck_parts(&i.args).1)) } else { i.words() };
                    for (n, w) in words.iter().enumerate() {
                        let next = words.get(n + 1);
                        let flag_val = match w.as_str() {
                            "--port" | "-p" | "--http-port" | "--listen-port" => next.cloned(),
                            _ => ["--port=", "--http-port=", "--listen-port="].iter().find_map(|p| w.strip_prefix(p)).map(str::to_string),
                        };
                        if let Some(v) = flag_val.filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit())) {
                            hints.push((v.parse().unwrap_or(0), i.line, format!("{} {w}", i.keyword)));
                            continue;
                        }
                        if matches!(w.as_str(), "--bind" | "-b" | "--listen" | "--addr" | "--address") {
                            if let Some(port) = next.and_then(|n| HOST_PORT.captures(&format!(" {n} ")).and_then(|c| c[1].parse::<u32>().ok())) {
                                hints.push((port, i.line, format!("{} {w}", i.keyword)));
                            }
                        }
                        for c in URL_PORT.captures_iter(w) {
                            if let Some(p) = c.get(1) {
                                hints.push((p.as_str().parse().unwrap_or(0), i.line, format!("{} probe", i.keyword)));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let shown: Vec<String> = exposed.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect();
        for (port, line, src) in hints {
            if port == 0 || exposed.iter().any(|(a, b)| (*a..=*b).contains(&port)) {
                continue;
            }
            out.add("expose-mismatch", line, format!("the app looks like it listens on {port} ({src}) but EXPOSE says {}", shown.join(", ")));
        }
        let has_hc = chain_ins.iter().any(|i| i.keyword == "HEALTHCHECK" && !healthcheck_parts(&i.args).0);
        if !has_hc {
            out.add("no-healthcheck", fin_line, "the image exposes a port but has no HEALTHCHECK".into());
        }
    }

    // OCI labels
    let has_oci = chain_ins.iter().filter(|i| i.keyword == "LABEL").any(|i| key_values(&i.args).iter().any(|(k, _)| k.starts_with("org.opencontainers.image.")));
    if !has_oci {
        out.add("missing-labels", fin_line, "no org.opencontainers.image.* labels".into());
    }
}

// ------------------------------------------------------------------ project

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectFile {
    /// Relative to the project, `/` separators.
    pub path: String,
    pub report: LintReport,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProjectLint {
    pub files: Vec<ProjectFile>,
}

const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".venv", "venv", "__pycache__", ".maker", ".pio", "vendor", ".next", ".svelte-kit", "dist-packages"];

fn is_dockerfile_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    l == "dockerfile" || l == "containerfile" || l.starts_with("dockerfile.") || l.starts_with("containerfile.") || l.ends_with(".dockerfile") || l.ends_with(".containerfile")
}

fn find_dockerfiles(root: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(root.join(rel)) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if ft.is_dir() {
            if depth < 4 && !SKIP_DIRS.contains(&name.as_str()) {
                find_dockerfiles(root, &path, depth + 1, out);
            }
        } else if ft.is_file() && is_dockerfile_name(&name) && !name.ends_with(".dockerignore") {
            out.push(path);
        }
    }
}

/// Lint every Dockerfile/Containerfile in a project (up to four folders
/// deep, skipping dependency and build folders), and flag `COPY .` with no
/// `.dockerignore` next to the file (its usual build context).
pub fn lint_project(root: &Path) -> ProjectLint {
    let mut paths = Vec::new();
    find_dockerfiles(root, "", 0, &mut paths);
    paths.sort();
    let mut files = Vec::new();
    for p in paths {
        let Ok(text) = std::fs::read_to_string(root.join(&p)) else { continue };
        let df = parse(&text);
        let mut out = Out::default();
        check(&df, &mut out);
        let dir = Path::new(&p).parent().map(|d| root.join(d)).unwrap_or_else(|| root.to_path_buf());
        let file_name = Path::new(&p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let has_ignore = dir.join(".dockerignore").is_file() || dir.join(format!("{file_name}.dockerignore")).is_file();
        if !has_ignore {
            if let Some(i) = df.instructions.iter().find(|i| (i.keyword == "COPY" || i.keyword == "ADD") && i.flag("from").is_none() && copies_context(i)) {
                out.add("no-dockerignore", i.line, format!("{} copies the whole context and there is no .dockerignore", i.keyword));
            }
        }
        files.push(ProjectFile { path: p, report: finish(&df, out) });
    }
    ProjectLint { files }
}

fn copies_context(i: &Instruction) -> bool {
    let w = i.words();
    w.len() >= 2 && w[..w.len() - 1].iter().any(|s| s == "." || s == "./" || s == "*")
}
