//! OpenSSH SSHSIG signatures (the format of `ssh-keygen -Y sign` and git's
//! SSH signing), `allowed_signers` files, and signed release checksums.
//!
//! Files are hashed while streaming and signed with `sign_prehash`, which
//! gives the same signature `ssh-keygen -Y sign` would for the whole file.

use serde::Serialize;
use sha2::{Digest, Sha256, Sha512};
use ssh_key::{HashAlg, LineEnding, PrivateKey, PublicKey, SshSig};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const NS_GIT: &str = "git";
pub const NS_FILE: &str = "file";
pub const SUMS: &str = "SHA256SUMS";

pub fn fingerprint(pk: &PublicKey) -> String {
    pk.fingerprint(HashAlg::Sha256).to_string()
}

/// `ssh-ed25519 AAAA…` without the comment.
pub fn key_line(pk: &PublicKey) -> String {
    let mut k = pk.clone();
    k.set_comment("");
    k.to_openssh().unwrap_or_default().trim().to_string()
}

pub fn parse_key(text: &str) -> Result<PublicKey, String> {
    let t = text.trim();
    // Accept a bare `type base64` or a full authorized_keys-style line with a comment.
    PublicKey::from_openssh(t).map_err(|e| format!("not an OpenSSH public key ({e}): paste a line that starts with ssh-ed25519 or ssh-rsa"))
}

pub fn sign_bytes(key: &PrivateKey, namespace: &str, data: &[u8]) -> Result<String, String> {
    let sig = key.sign(namespace, HashAlg::Sha512, data).map_err(|e| format!("signing failed: {e}"))?;
    sig.to_pem(LineEnding::LF).map_err(|e| e.to_string())
}

/// SHA-512 of a file, streamed (for `sign_prehash` / `verify_prehash`).
pub fn sha512_file(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha512::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().to_vec())
}

pub fn sha256_file(path: &Path) -> std::io::Result<(u64, String)> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, hex(&h.finalize())))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sign_file(key: &PrivateKey, namespace: &str, path: &Path) -> Result<String, String> {
    let digest = sha512_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sig = key.sign_prehash(namespace, HashAlg::Sha512, &digest).map_err(|e| format!("signing failed: {e}"))?;
    sig.to_pem(LineEnding::LF).map_err(|e| e.to_string())
}

/// Someone whose signatures count as trusted.
#[derive(Debug, Clone)]
pub struct Signer {
    pub name: String,
    pub key: PublicKey,
    /// `None`: every namespace.
    pub namespaces: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Verdict {
    /// Valid, from a key the project or your contacts trust.
    Trusted { name: String, fingerprint: String },
    /// Valid, but from a key nobody here knows.
    Unknown { fingerprint: String },
    /// Not a valid signature for this data.
    Invalid { reason: String },
    Unsigned,
}

impl Verdict {
    pub fn is_valid(&self) -> bool {
        matches!(self, Verdict::Trusted { .. } | Verdict::Unknown { .. })
    }
}

fn judge(sig: &SshSig, namespace: &str, ok: Result<(), ssh_key::Error>, trusted: &[Signer]) -> Verdict {
    if sig.namespace() != namespace {
        return Verdict::Invalid { reason: format!("signed for \"{}\", not \"{namespace}\"", sig.namespace()) };
    }
    if ok.is_err() {
        return Verdict::Invalid { reason: "the signature does not match: the file changed after signing, or it is not the signed file".into() };
    }
    let key = PublicKey::from(sig.public_key().clone());
    let fp = fingerprint(&key);
    match trusted.iter().find(|s| s.key.key_data() == key.key_data() && s.namespaces.as_ref().is_none_or(|n| n.iter().any(|x| x == namespace))) {
        Some(s) => Verdict::Trusted { name: s.name.clone(), fingerprint: fp },
        None => Verdict::Unknown { fingerprint: fp },
    }
}

fn parse_sig(sig_pem: &str) -> Result<SshSig, Verdict> {
    SshSig::from_pem(sig_pem.trim()).map_err(|e| Verdict::Invalid { reason: format!("not an SSH signature: {e}") })
}

pub fn check_bytes(sig_pem: &str, data: &[u8], namespace: &str, trusted: &[Signer]) -> Verdict {
    let sig = match parse_sig(sig_pem) {
        Ok(s) => s,
        Err(v) => return v,
    };
    let key = PublicKey::from(sig.public_key().clone());
    judge(&sig, namespace, key.verify(namespace, data, &sig), trusted)
}

pub fn check_file(sig_pem: &str, path: &Path, namespace: &str, trusted: &[Signer]) -> Verdict {
    let sig = match parse_sig(sig_pem) {
        Ok(s) => s,
        Err(v) => return v,
    };
    if sig.hash_alg() != HashAlg::Sha512 {
        // ssh-keygen also accepts SHA-256 signatures: hash the whole file instead.
        return match std::fs::read(path) {
            Ok(data) => check_bytes(sig_pem, &data, namespace, trusted),
            Err(e) => Verdict::Invalid { reason: e.to_string() },
        };
    }
    let digest = match sha512_file(path) {
        Ok(d) => d,
        Err(e) => return Verdict::Invalid { reason: e.to_string() },
    };
    let key = PublicKey::from(sig.public_key().clone());
    judge(&sig, namespace, key.verify_prehash(namespace, &digest, &sig), trusted)
}

/// `<file>.sig` beside it.
pub fn sig_path(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_os_string();
    s.push(".sig");
    PathBuf::from(s)
}

/// Verify `file` against `file.sig`.
pub fn verify_file(file: &Path, namespace: &str, trusted: &[Signer]) -> Verdict {
    match std::fs::read_to_string(sig_path(file)) {
        Ok(pem) => check_file(&pem, file, namespace, trusted),
        Err(_) => Verdict::Unsigned,
    }
}

// ------------------------------------------------------------------ allowed_signers

fn split_quoted(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_key_type(t: &str) -> bool {
    t.starts_with("ssh-") || t.starts_with("ecdsa-sha2-") || t.starts_with("sk-")
}

/// Parse an OpenSSH `allowed_signers` file. Certificate-authority lines are skipped.
pub fn parse_allowed_signers(text: &str) -> Vec<Signer> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let toks = split_quoted(line);
        let Some(ki) = toks.iter().position(|t| is_key_type(t)) else { continue };
        if ki == 0 || toks.len() < ki + 2 {
            continue;
        }
        let opts = &toks[1..ki];
        if opts.iter().any(|o| o.eq_ignore_ascii_case("cert-authority")) {
            continue;
        }
        let namespaces = opts.iter().find_map(|o| o.strip_prefix("namespaces=")).map(|v| v.trim_matches('"').split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect());
        if let Ok(key) = PublicKey::from_openssh(&format!("{} {}", toks[ki], toks[ki + 1])) {
            out.push(Signer { name: toks[0].clone(), key, namespaces });
        }
    }
    out
}

/// A principal name allowed_signers accepts: no spaces or quotes.
pub fn principal(name: &str) -> String {
    let p: String = name.trim().chars().map(|c| if c.is_whitespace() || c == '"' || c == ',' { '_' } else { c }).collect();
    if p.is_empty() {
        "signer".into()
    } else {
        p
    }
}

/// Add (or replace, matched by key) one signer.
pub fn upsert_allowed_signer(text: &str, name: &str, namespaces: &[&str], key: &PublicKey) -> String {
    let mut out = String::new();
    if text.trim().is_empty() {
        out.push_str("# Who may sign this project (OpenSSH allowed_signers format).\n# Check with: ssh-keygen -Y verify -f .maker/allowed_signers -I <name> -n file -s <file>.sig < <file>\n");
    }
    for line in text.lines() {
        let same = !line.trim_start().starts_with('#') && parse_allowed_signers(line).first().is_some_and(|s| s.key.key_data() == key.key_data());
        if !same {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(&format!("{} namespaces=\"{}\" {}\n", principal(name), namespaces.join(","), key_line(key)));
    out
}

pub fn remove_allowed_signer(text: &str, key: &PublicKey) -> String {
    text.lines()
        .filter(|line| line.trim_start().starts_with('#') || !parse_allowed_signers(line).first().is_some_and(|s| s.key.key_data() == key.key_data()))
        .map(|l| format!("{l}\n"))
        .collect()
}

// ------------------------------------------------------------------ release checksums

/// The deepest folder that holds every file.
pub fn common_parent(files: &[PathBuf]) -> Option<PathBuf> {
    let mut it = files.iter().filter_map(|f| f.parent());
    let mut base = it.next()?.to_path_buf();
    for p in it {
        while !p.starts_with(&base) {
            base = base.parent()?.to_path_buf();
        }
    }
    Some(base)
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseSigned {
    pub sigs: Vec<PathBuf>,
    pub sums: PathBuf,
    pub sums_sig: PathBuf,
}

/// `<file>.sig` for each file, plus `SHA256SUMS` and `SHA256SUMS.sig` in their common folder.
pub fn sign_release(key: &PrivateKey, files: &[PathBuf]) -> Result<ReleaseSigned, String> {
    if files.is_empty() {
        return Err("choose at least one file".into());
    }
    let dir = common_parent(files).ok_or("those files have no common folder")?;
    let mut sums = String::new();
    let mut sigs = Vec::new();
    for f in files {
        if f.is_dir() {
            return Err(format!("{} is a folder: pick files", f.display()));
        }
        let pem = sign_file(key, NS_FILE, f)?;
        let sp = sig_path(f);
        std::fs::write(&sp, pem).map_err(|e| format!("{}: {e}", sp.display()))?;
        sigs.push(sp);
        let (_, sha) = sha256_file(f).map_err(|e| format!("{}: {e}", f.display()))?;
        let rel = f.strip_prefix(&dir).unwrap_or(f).to_string_lossy().replace('\\', "/");
        sums.push_str(&format!("{sha}  {rel}\n"));
    }
    let sums_path = dir.join(SUMS);
    std::fs::write(&sums_path, &sums).map_err(|e| e.to_string())?;
    let sums_sig = sig_path(&sums_path);
    std::fs::write(&sums_sig, sign_bytes(key, NS_FILE, sums.as_bytes())?).map_err(|e| e.to_string())?;
    Ok(ReleaseSigned { sigs, sums: sums_path, sums_sig })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SumCheck {
    pub path: String,
    /// ok | changed | missing
    pub state: String,
}

/// Check a `SHA256SUMS` file: its signature, then every listed file.
pub fn verify_sums(sums_path: &Path, trusted: &[Signer]) -> Result<(Verdict, Vec<SumCheck>), String> {
    let text = std::fs::read_to_string(sums_path).map_err(|e| format!("{}: {e}", sums_path.display()))?;
    let verdict = match std::fs::read_to_string(sig_path(sums_path)) {
        Ok(pem) => check_bytes(&pem, text.as_bytes(), NS_FILE, trusted),
        Err(_) => Verdict::Unsigned,
    };
    let dir = sums_path.parent().unwrap_or(Path::new("."));
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((sha, rel)) = line.split_once("  ").or_else(|| line.split_once(" *")) else { continue };
        let rel = rel.trim();
        if rel.contains("..") {
            out.push(SumCheck { path: rel.into(), state: "missing".into() });
            continue;
        }
        let state = match sha256_file(&dir.join(rel)) {
            Ok((_, got)) if got.eq_ignore_ascii_case(sha.trim()) => "ok",
            Ok(_) => "changed",
            Err(_) => "missing",
        };
        out.push(SumCheck { path: rel.into(), state: state.into() });
    }
    Ok((verdict, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn key() -> PrivateKey {
        PrivateKey::random(&mut rand::rng(), ssh_key::Algorithm::Ed25519).unwrap()
    }

    #[test]
    fn signs_verifies_and_judges_trust() {
        let k = key();
        let pk = k.public_key().clone();
        let pem = sign_bytes(&k, NS_FILE, b"firmware").unwrap();
        assert!(pem.starts_with("-----BEGIN SSH SIGNATURE-----"));
        let me = Signer { name: "gabe".into(), key: pk.clone(), namespaces: Some(vec!["file".into()]) };
        assert!(matches!(check_bytes(&pem, b"firmware", NS_FILE, std::slice::from_ref(&me)), Verdict::Trusted { ref name, .. } if name == "gabe"));
        assert!(matches!(check_bytes(&pem, b"firmware", NS_FILE, &[]), Verdict::Unknown { .. }));
        assert!(matches!(check_bytes(&pem, b"firmwarE", NS_FILE, &[]), Verdict::Invalid { .. }));
        assert!(matches!(check_bytes(&pem, b"firmware", NS_GIT, &[]), Verdict::Invalid { ref reason } if reason.contains("not \"git\"")));
        let git_only = Signer { namespaces: Some(vec!["git".into()]), ..me };
        assert!(matches!(check_bytes(&pem, b"firmware", NS_FILE, &[git_only]), Verdict::Unknown { .. }), "trusted only for git");
    }

    #[test]
    fn streamed_file_signatures_match_whole_file_ones() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("fw.bin");
        let body: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&f, &body).unwrap();
        let k = key();
        let pem = sign_file(&k, NS_FILE, &f).unwrap();
        assert!(check_bytes(&pem, &body, NS_FILE, &[]).is_valid(), "a prehash signature verifies over the whole message");
        let whole = sign_bytes(&k, NS_FILE, &body).unwrap();
        assert!(check_file(&whole, &f, NS_FILE, &[]).is_valid());
    }

    /// Our signatures verify with OpenSSH, and OpenSSH's verify with ours (skipped without ssh-keygen).
    #[test]
    fn interoperates_with_ssh_keygen() {
        use std::process::Command;
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let k = key();
        std::fs::write(p.join("id"), k.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p.join("id"), std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        std::fs::write(p.join("allowed"), upsert_allowed_signer("", "gabe", &["file"], k.public_key())).unwrap();
        let body: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(p.join("fw.bin"), &body).unwrap();
        // ours -> ssh-keygen
        std::fs::write(p.join("fw.bin.sig"), sign_file(&k, NS_FILE, &p.join("fw.bin")).unwrap()).unwrap();
        let out = Command::new("ssh-keygen")
            .args(["-Y", "verify", "-f"]).arg(p.join("allowed")).args(["-I", "gabe", "-n", "file", "-s"]).arg(p.join("fw.bin.sig"))
            .stdin(std::fs::File::open(p.join("fw.bin")).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "ssh-keygen rejected our signature: {}", String::from_utf8_lossy(&out.stderr));
        // ssh-keygen -> ours
        std::fs::remove_file(p.join("fw.bin.sig")).unwrap();
        let out = Command::new("ssh-keygen").args(["-Y", "sign", "-n", "file", "-f"]).arg(p.join("id")).arg(p.join("fw.bin")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let me = Signer { name: "gabe".into(), key: k.public_key().clone(), namespaces: None };
        assert!(matches!(verify_file(&p.join("fw.bin"), NS_FILE, &[me]), Verdict::Trusted { .. }));
    }

    #[test]
    fn allowed_signers_round_trip() {
        let a = key().public_key().clone();
        let b = key().public_key().clone();
        let t = upsert_allowed_signer("", "Gabe Smith", &["git", "file"], &a);
        let t = upsert_allowed_signer(&t, "bench pc", &["file"], &b);
        let t = upsert_allowed_signer(&t, "gabe", &["git", "file"], &a);
        let s = parse_allowed_signers(&t);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].name, "bench_pc");
        assert_eq!(s[1].name, "gabe");
        assert_eq!(s[1].namespaces.as_deref(), Some(&["git".to_string(), "file".to_string()][..]));
        assert!(t.starts_with("# Who may sign"));
        let t2 = remove_allowed_signer(&t, &b);
        assert_eq!(parse_allowed_signers(&t2).len(), 1);
        assert!(parse_allowed_signers("@cert-authority * ssh-ed25519 AAAA\nx cert-authority ssh-ed25519 AAAA").is_empty());
    }

    #[test]
    fn release_signing_and_sums() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("release/stl")).unwrap();
        let fw = d.path().join("release/fw.bin");
        let stl = d.path().join("release/stl/case top.stl");
        std::fs::write(&fw, b"\x7fELF firmware").unwrap();
        std::fs::write(&stl, b"solid case").unwrap();
        let k = key();
        let me = Signer { name: "gabe".into(), key: k.public_key().clone(), namespaces: None };
        let r = sign_release(&k, &[fw.clone(), stl.clone()]).unwrap();
        assert_eq!(r.sums, d.path().join("release/SHA256SUMS"));
        assert!(matches!(verify_file(&stl, NS_FILE, std::slice::from_ref(&me)), Verdict::Trusted { .. }));
        let (v, checks) = verify_sums(&r.sums, std::slice::from_ref(&me)).unwrap();
        assert!(matches!(v, Verdict::Trusted { .. }));
        assert_eq!(checks.iter().map(|c| c.state.as_str()).collect::<Vec<_>>(), ["ok", "ok"]);
        assert!(checks.iter().any(|c| c.path == "stl/case top.stl"));
        std::fs::write(&fw, b"tampered").unwrap();
        assert!(matches!(verify_file(&fw, NS_FILE, std::slice::from_ref(&me)), Verdict::Invalid { .. }));
        let (_, checks) = verify_sums(&r.sums, &[me]).unwrap();
        assert_eq!(checks[0].state, "changed");
        assert_eq!(verify_file(&d.path().join("release/none"), NS_FILE, &[]), Verdict::Unsigned);
    }
}
