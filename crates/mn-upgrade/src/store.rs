//! The saved build: copies of the app binary and the bridge binary in
//! `.maker/cache/upgrade/previous/`, with their hashes in `meta.json`.
//!
//! A restore never writes into a file that may be running (that fails with
//! "text file busy" on Linux): it writes a new file next to the target and
//! renames it over the target.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Everything self-upgrade keeps, relative to the project root (git-ignored with the rest of `.maker/cache`).
pub const STORE_DIR: &str = ".maker/cache/upgrade";
pub const PREVIOUS: &str = "previous";
pub const META: &str = "meta.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFile {
    /// File name inside the saved folder.
    pub name: String,
    /// BLAKE3 of the contents, hex.
    pub hash: String,
    pub len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    /// Unix time in milliseconds.
    pub saved_ms: u64,
    pub files: Vec<SavedFile>,
}

impl Saved {
    pub fn hash_of(&self, name: &str) -> Option<&str> {
        self.files.iter().find(|f| f.name == name).map(|f| f.hash.as_str())
    }
}

/// Where a saved file belongs on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub path: PathBuf,
}

pub fn hash_file(path: &Path) -> io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf)? {
            0 => break,
            n => hasher.update(&buf[..n]),
        };
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut name = dir.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    dir.with_file_name(name)
}

/// Put folder `new` where `dir` is, removing what was there.
fn replace_dir(dir: &Path, new: &Path) -> io::Result<()> {
    let old = sibling(dir, ".old");
    let _ = fs::remove_dir_all(&old);
    if dir.exists() {
        fs::rename(dir, &old)?;
    }
    if let Err(e) = fs::rename(new, dir) {
        // Put the old one back rather than leave nothing.
        let _ = fs::rename(&old, dir);
        return Err(e);
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

fn copy_into(tmp: &Path, sources: &[(String, PathBuf)]) -> io::Result<Saved> {
    let _ = fs::remove_dir_all(tmp);
    fs::create_dir_all(tmp)?;
    let mut files = Vec::new();
    for (name, source) in sources {
        // `is_file` follows links, so `/proc/self/exe` works even after the file was replaced.
        if !source.is_file() {
            continue;
        }
        let to = tmp.join(name);
        let len = fs::copy(source, &to)?;
        files.push(SavedFile { name: name.clone(), hash: hash_file(&to)?, len });
    }
    let saved = Saved { saved_ms: crate::now_ms(), files };
    fs::write(tmp.join(META), serde_json::to_vec_pretty(&saved).map_err(io::Error::other)?)?;
    Ok(saved)
}

/// Save `sources` (`(name, file)`; files that do not exist are left out) as
/// the contents of `dir`, replacing what it held. The old contents stay
/// until the new copy is complete.
pub fn save(dir: &Path, sources: &[(String, PathBuf)]) -> io::Result<Saved> {
    let tmp = sibling(dir, ".tmp");
    let saved = copy_into(&tmp, sources).inspect_err(|_| {
        let _ = fs::remove_dir_all(&tmp);
    })?;
    replace_dir(dir, &tmp)?;
    Ok(saved)
}

/// Move the save in `dir` out of the way before a new one is written there,
/// so it can come back with [`reinstate`] when the run does not end in a
/// switch. An attempt that fails (or builds nothing new) then does not cost
/// the user the older build they could roll back to. False when `dir` held no save.
pub fn set_aside(dir: &Path) -> io::Result<bool> {
    let kept = sibling(dir, ".kept");
    let _ = fs::remove_dir_all(&kept);
    if load(dir).is_none() {
        return Ok(false);
    }
    fs::rename(dir, &kept)?;
    Ok(true)
}

/// Bring back what [`set_aside`] moved away, replacing what `dir` holds now.
/// False when nothing was set aside.
pub fn reinstate(dir: &Path) -> io::Result<bool> {
    let kept = sibling(dir, ".kept");
    if load(&kept).is_none() {
        let _ = fs::remove_dir_all(&kept);
        return Ok(false);
    }
    replace_dir(dir, &kept)?;
    Ok(true)
}

/// Forget what [`set_aside`] moved away.
pub fn drop_aside(dir: &Path) {
    let _ = fs::remove_dir_all(sibling(dir, ".kept"));
}

/// What `dir` holds, if it holds a complete save.
pub fn load(dir: &Path) -> Option<Saved> {
    let saved: Saved = serde_json::from_slice(&fs::read(dir.join(META)).ok()?).ok()?;
    saved.files.iter().all(|f| dir.join(&f.name).is_file()).then_some(saved)
}

/// True when the file at `target` has exactly the saved contents.
fn same(target: &Path, f: &SavedFile) -> bool {
    fs::metadata(target).is_ok_and(|m| m.is_file() && m.len() == f.len) && hash_file(target).is_ok_and(|h| h == f.hash)
}

/// True when every saved file that has a target is on disk unchanged.
pub fn matches_disk(saved: &Saved, targets: &[Target]) -> bool {
    saved.files.iter().all(|f| targets.iter().find(|t| t.name == f.name).is_none_or(|t| same(&t.path, f)))
}

/// Put the saved files back at their targets. Files that already have the
/// saved contents are left alone. Returns the names that were rewritten.
pub fn restore(dir: &Path, targets: &[Target]) -> io::Result<Vec<String>> {
    let saved = load(dir).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no saved build in {}", dir.display())))?;
    let mut rewritten = Vec::new();
    for f in &saved.files {
        let Some(t) = targets.iter().find(|t| t.name == f.name) else { continue };
        if same(&t.path, f) {
            continue;
        }
        if let Some(parent) = t.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = t.path.with_file_name(format!(".{}.mn-restore", f.name));
        let done = (|| {
            fs::copy(dir.join(&f.name), &tmp)?;
            if hash_file(&tmp)? != f.hash {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the saved copy of {} is damaged", f.name)));
            }
            fs::rename(&tmp, &t.path)
        })();
        if let Err(e) = done {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        rewritten.push(f.name.clone());
    }
    Ok(rewritten)
}

/// Exchange the saved build with the one on disk: afterwards the targets hold
/// what was saved, and `dir` holds what the targets held. Doing it twice
/// gives back the start. Fails without changing anything when there is no
/// saved build or it is the one on disk already.
pub fn swap(dir: &Path, targets: &[Target]) -> io::Result<Vec<String>> {
    let saved = load(dir).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no previous build is saved"))?;
    if matches_disk(&saved, targets) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "the saved build is the one on disk already"));
    }
    let keep = sibling(dir, ".swap");
    let sources: Vec<(String, PathBuf)> = targets.iter().map(|t| (t.name.clone(), t.path.clone())).collect();
    copy_into(&keep, &sources).inspect_err(|_| {
        let _ = fs::remove_dir_all(&keep);
    })?;
    match restore(dir, targets) {
        Ok(names) => {
            replace_dir(dir, &keep)?;
            Ok(names)
        }
        Err(e) => {
            // Some targets may be rewritten already: put back what was on disk.
            let _ = restore(&keep, targets);
            let _ = fs::remove_dir_all(&keep);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(root: &Path) -> Vec<Target> {
        vec![Target { name: "app".into(), path: root.join("target/debug/app") }, Target { name: "bridge".into(), path: root.join("target/debug/bridge") }]
    }

    fn sources(root: &Path) -> Vec<(String, PathBuf)> {
        targets(root).into_iter().map(|t| (t.name, t.path)).collect()
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("target/debug")).unwrap();
        let prev = d.path().join(STORE_DIR).join(PREVIOUS);
        fs::create_dir_all(prev.parent().unwrap()).unwrap();
        (d, prev)
    }

    /// Bytes that are not valid UTF-8 and longer than one read buffer.
    fn blob(seed: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) | 0x80).collect()
    }

    #[test]
    fn save_then_restore_gives_back_the_exact_bytes() {
        let (d, prev) = setup();
        let root = d.path();
        let (app, bridge) = (blob(1, (1 << 20) + 4097), blob(2, 300));
        fs::write(root.join("target/debug/app"), &app).unwrap();
        fs::write(root.join("target/debug/bridge"), &bridge).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root.join("target/debug/app"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let saved = save(&prev, &sources(root)).unwrap();
        assert_eq!(saved.files.len(), 2);
        assert_eq!(saved.files[0].len, app.len() as u64);
        assert_eq!(load(&prev), Some(saved.clone()));
        assert!(matches_disk(&saved, &targets(root)));
        assert_eq!(restore(&prev, &targets(root)).unwrap(), Vec::<String>::new(), "nothing to do when nothing changed");

        // A build replaces one, a broken build truncates the other.
        fs::write(root.join("target/debug/app"), b"new build").unwrap();
        fs::remove_file(root.join("target/debug/bridge")).unwrap();
        assert!(!matches_disk(&saved, &targets(root)));
        assert_eq!(restore(&prev, &targets(root)).unwrap(), ["app", "bridge"]);
        assert_eq!(fs::read(root.join("target/debug/app")).unwrap(), app);
        assert_eq!(fs::read(root.join("target/debug/bridge")).unwrap(), bridge);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(root.join("target/debug/app")).unwrap().permissions().mode() & 0o777, 0o755, "still executable");
        }
        // No temporary files are left behind.
        let names: Vec<String> = fs::read_dir(root.join("target/debug")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| n == "app" || n == "bridge"), "{names:?}");
        // Only one file differs: only that one is rewritten.
        fs::write(root.join("target/debug/bridge"), b"x").unwrap();
        assert_eq!(restore(&prev, &targets(root)).unwrap(), ["bridge"]);
    }

    #[test]
    fn a_missing_file_is_left_out_and_not_invented_by_restore() {
        let (d, prev) = setup();
        let root = d.path();
        fs::write(root.join("target/debug/app"), b"v1").unwrap();
        let saved = save(&prev, &sources(root)).unwrap();
        assert_eq!(saved.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["app"]);
        // The build creates a bridge that did not exist before: restore leaves it.
        fs::write(root.join("target/debug/bridge"), b"new").unwrap();
        fs::write(root.join("target/debug/app"), b"v2").unwrap();
        assert_eq!(restore(&prev, &targets(root)).unwrap(), ["app"]);
        assert_eq!(fs::read(root.join("target/debug/bridge")).unwrap(), b"new");
    }

    #[test]
    fn a_new_save_replaces_the_old_one_only_when_complete() {
        let (d, prev) = setup();
        let root = d.path();
        fs::write(root.join("target/debug/app"), b"v1").unwrap();
        save(&prev, &sources(root)).unwrap();
        fs::write(root.join("target/debug/app"), b"v2").unwrap();
        let second = save(&prev, &sources(root)).unwrap();
        assert_eq!(fs::read(prev.join("app")).unwrap(), b"v2");
        assert_eq!(load(&prev), Some(second));
        let left: Vec<String> = fs::read_dir(prev.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["previous"], "no .tmp or .old folders stay");

        // A save folder without its files is not a save.
        fs::remove_file(prev.join("app")).unwrap();
        assert_eq!(load(&prev), None);
        assert!(restore(&prev, &targets(root)).is_err());
        assert_eq!(load(&root.join("nowhere")), None);
    }

    #[test]
    fn an_older_save_can_be_set_aside_and_reinstated() {
        let (d, prev) = setup();
        let root = d.path();
        assert!(!set_aside(&prev).unwrap(), "nothing saved yet");
        assert!(!reinstate(&prev).unwrap());
        fs::write(root.join("target/debug/app"), b"v1").unwrap();
        save(&prev, &sources(root)).unwrap();
        // A new run saves v2 over it, then fails: v1 comes back.
        fs::write(root.join("target/debug/app"), b"v2").unwrap();
        assert!(set_aside(&prev).unwrap());
        assert_eq!(load(&prev), None);
        save(&prev, &sources(root)).unwrap();
        assert_eq!(fs::read(prev.join("app")).unwrap(), b"v2");
        assert!(reinstate(&prev).unwrap());
        assert_eq!(fs::read(prev.join("app")).unwrap(), b"v1");
        assert!(!reinstate(&prev).unwrap(), "only once");
        // A run that switches forgets the older one instead.
        assert!(set_aside(&prev).unwrap());
        save(&prev, &sources(root)).unwrap();
        drop_aside(&prev);
        assert!(!reinstate(&prev).unwrap());
        assert_eq!(fs::read(prev.join("app")).unwrap(), b"v2");
        let left: Vec<String> = fs::read_dir(prev.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["previous"]);
    }

    #[test]
    fn restore_refuses_a_damaged_copy() {
        let (d, prev) = setup();
        let root = d.path();
        fs::write(root.join("target/debug/app"), b"good").unwrap();
        save(&prev, &sources(root)).unwrap();
        fs::write(prev.join("app"), b"bad!").unwrap();
        fs::write(root.join("target/debug/app"), b"newer").unwrap();
        let err = restore(&prev, &targets(root)).unwrap_err();
        assert!(err.to_string().contains("damaged"), "{err}");
        assert_eq!(fs::read(root.join("target/debug/app")).unwrap(), b"newer", "the target is not replaced by a damaged copy");
        assert!(!root.join("target/debug/.app.mn-restore").exists());
    }

    #[test]
    fn swap_exchanges_and_twice_is_the_identity() {
        let (d, prev) = setup();
        let root = d.path();
        let (old_app, old_bridge, new_app, new_bridge) = (blob(1, 5000), blob(2, 100), blob(3, 7000), blob(4, 90));
        fs::write(root.join("target/debug/app"), &old_app).unwrap();
        fs::write(root.join("target/debug/bridge"), &old_bridge).unwrap();
        save(&prev, &sources(root)).unwrap();
        let err = swap(&prev, &targets(root)).unwrap_err();
        assert!(err.to_string().contains("already"), "{err}");

        fs::write(root.join("target/debug/app"), &new_app).unwrap();
        fs::write(root.join("target/debug/bridge"), &new_bridge).unwrap();
        swap(&prev, &targets(root)).unwrap();
        assert_eq!(fs::read(root.join("target/debug/app")).unwrap(), old_app);
        assert_eq!(fs::read(root.join("target/debug/bridge")).unwrap(), old_bridge);
        assert_eq!(fs::read(prev.join("app")).unwrap(), new_app);
        assert_eq!(fs::read(prev.join("bridge")).unwrap(), new_bridge);

        swap(&prev, &targets(root)).unwrap();
        assert_eq!(fs::read(root.join("target/debug/app")).unwrap(), new_app);
        assert_eq!(fs::read(root.join("target/debug/bridge")).unwrap(), new_bridge);
        assert_eq!(fs::read(prev.join("app")).unwrap(), old_app);

        fs::remove_dir_all(&prev).unwrap();
        assert_eq!(swap(&prev, &targets(root)).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
