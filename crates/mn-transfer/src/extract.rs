//! Archive extraction for toolchains and assets (§3.8.4): zip, tar, tar.gz,
//! tar.zst. Entries that would land outside the target (absolute paths,
//! `..`, symlinks pointing out) are refused; the whole extraction fails.

use crate::{Result, TransferError};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Tar,
    TarGz,
    TarZst,
}

pub fn kind_of(name: &str) -> Option<Kind> {
    let n = name.to_lowercase();
    Some(if n.ends_with(".zip") {
        Kind::Zip
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Kind::TarGz
    } else if n.ends_with(".tar.zst") || n.ends_with(".tzst") {
        Kind::TarZst
    } else if n.ends_with(".tar") {
        Kind::Tar
    } else {
        return None;
    })
}

/// Join an archive entry path onto `root`, refusing anything that escapes it.
fn safe_join(root: &Path, entry: &Path) -> Result<PathBuf> {
    let mut out = root.to_path_buf();
    for c in entry.components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return Err(TransferError::Invalid(format!("archive entry '{}' escapes the target directory", entry.display()))),
        }
    }
    Ok(out)
}

/// Extract `archive` into `dest`. Returns the number of files written.
pub fn extract(archive: &Path, dest: &Path) -> Result<usize> {
    let kind = kind_of(&archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        .ok_or_else(|| TransferError::Invalid(format!("{} is not a zip or tar archive", archive.display())))?;
    std::fs::create_dir_all(dest)?;
    let f = std::fs::File::open(archive)?;
    match kind {
        Kind::Zip => {
            let mut z = zip::ZipArchive::new(f).map_err(|e| TransferError::Invalid(e.to_string()))?;
            let mut n = 0;
            for i in 0..z.len() {
                let mut e = z.by_index(i).map_err(|e| TransferError::Invalid(e.to_string()))?;
                let rel = e.enclosed_name().ok_or_else(|| TransferError::Invalid(format!("archive entry '{}' escapes the target directory", e.name())))?;
                let out = safe_join(dest, &rel)?;
                if e.is_dir() {
                    std::fs::create_dir_all(&out)?;
                    continue;
                }
                if let Some(p) = out.parent() {
                    std::fs::create_dir_all(p)?;
                }
                let mut w = std::fs::File::create(&out)?;
                std::io::copy(&mut e, &mut w)?;
                #[cfg(unix)]
                if let Some(mode) = e.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))?;
                }
                n += 1;
            }
            Ok(n)
        }
        Kind::Tar => untar(tar::Archive::new(f), dest),
        Kind::TarGz => untar(tar::Archive::new(flate2::read::GzDecoder::new(f)), dest),
        Kind::TarZst => untar(tar::Archive::new(zstd::Decoder::new(f)?), dest),
    }
}

fn untar<R: std::io::Read>(mut a: tar::Archive<R>, dest: &Path) -> Result<usize> {
    let mut n = 0;
    for e in a.entries()? {
        let mut e = e?;
        let rel = e.path()?.into_owned();
        let out = safe_join(dest, &rel)?;
        let t = e.header().entry_type();
        if t.is_symlink() || t.is_hard_link() {
            let target = e.link_name()?.ok_or_else(|| TransferError::Invalid("link without a target".into()))?;
            // A link may only point inside the extraction (relative to its own directory).
            let base = rel.parent().unwrap_or(Path::new(""));
            let mut depth: i32 = base.components().filter(|c| matches!(c, Component::Normal(_))).count() as i32;
            for c in target.components() {
                match c {
                    Component::ParentDir => depth -= 1,
                    Component::Normal(_) => depth += 1,
                    Component::CurDir => {}
                    _ => depth = -1,
                }
                if depth < 0 {
                    return Err(TransferError::Invalid(format!("link '{}' points outside the target directory", rel.display())));
                }
            }
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        // `unpack_in`, not `unpack`: with plain `unpack` the tar crate passes
        // a hard link's target to `fs::hard_link` as-is, i.e. relative to the
        // process's working directory (often $HOME), so an archive could link
        // e.g. `.ssh/id_ed25519` into the target and write through it.
        // `unpack_in` resolves link targets inside `dest` and re-validates.
        if !e.unpack_in(dest)? {
            return Err(TransferError::Invalid(format!("archive entry '{}' escapes the target directory", rel.display())));
        }
        if t.is_file() {
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (p, d) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(d.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, p, *d).unwrap();
        }
        b.into_inner().unwrap()
    }

    #[test]
    fn extracts_every_format() {
        let d = tempfile::tempdir().unwrap();
        let t = tar_bytes(&[("bin/arduino-cli", b"#!/bin/sh\n"), ("LICENSE.txt", b"x")]);
        std::fs::write(d.path().join("a.tar"), &t).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&t).unwrap();
        std::fs::write(d.path().join("a.tar.gz"), gz.finish().unwrap()).unwrap();
        std::fs::write(d.path().join("a.tar.zst"), zstd::encode_all(&t[..], 3).unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("dir/readme.md", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"# hi").unwrap();
        std::fs::write(d.path().join("a.zip"), z.finish().unwrap().into_inner()).unwrap();
        for (name, file) in [("a.tar", "bin/arduino-cli"), ("a.tar.gz", "bin/arduino-cli"), ("a.tar.zst", "LICENSE.txt"), ("a.zip", "dir/readme.md")] {
            let out = d.path().join(format!("out-{name}"));
            assert!(extract(&d.path().join(name), &out).unwrap() >= 1, "{name}");
            assert!(out.join(file).is_file(), "{name}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(d.path().join("out-a.tar.gz/bin/arduino-cli")).unwrap().permissions().mode() & 0o111, 0o111, "executable bit kept");
        }
        assert!(extract(&d.path().join("a.rar"), &d.path().join("x")).is_err());
    }

    #[test]
    fn refuses_escapes() {
        let d = tempfile::tempdir().unwrap();
        // tar::Builder refuses `..` itself, so write the raw header name.
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..9].copy_from_slice(b"../evil\0\0");
        h.set_size(1);
        h.set_cksum();
        let mut b = tar::Builder::new(Vec::new());
        b.append(&h, &b"x"[..]).unwrap();
        std::fs::write(d.path().join("e.tar"), b.into_inner().unwrap()).unwrap();
        assert!(extract(&d.path().join("e.tar"), &d.path().join("out")).is_err());
        assert!(!d.path().join("evil").exists());

        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        b.append_link(&mut h, "lib/link", "../../etc/passwd").unwrap();
        std::fs::write(d.path().join("l.tar"), b.into_inner().unwrap()).unwrap();
        assert!(extract(&d.path().join("l.tar"), &d.path().join("out2")).unwrap_err().to_string().contains("outside"));
    }

    /// Regression (found reviewing the zip/tar advisories, ADR 0022): a hard
    /// link whose target is relative used to resolve against the process's
    /// working directory. `Cargo.toml` exists in the test's cwd (the crate
    /// dir); it must not be linked into the extraction.
    #[test]
    fn hard_link_cannot_reach_outside_via_the_working_directory() {
        // Same filesystem as the cwd: across filesystems (tmpfs /tmp) the
        // link fails with EXDEV anyway and the test would prove nothing.
        let d = tempfile::Builder::new().prefix(".mn-test-extract").tempdir_in(".").unwrap();
        let tarp = d.path().join("evil.tar");
        {
            let mut b = tar::Builder::new(std::fs::File::create(&tarp).unwrap());
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Link);
            h.set_size(0);
            h.set_mode(0o644);
            b.append_link(&mut h, "stolen", "Cargo.toml").unwrap();
            b.finish().unwrap();
        }
        assert!(std::path::Path::new("Cargo.toml").exists(), "test needs a file in the cwd");
        let out = d.path().join("out");
        let r = extract(&tarp, &out);
        assert!(r.is_err(), "extraction should fail, got {r:?}");
        assert!(!out.join("stolen").exists(), "a hard link to the cwd's Cargo.toml was created");
    }

}
