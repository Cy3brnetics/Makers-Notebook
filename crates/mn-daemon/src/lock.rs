//! Single-writer locks.
//!
//! One advisory `flock` per project, on `<project>/.maker/plans.db.lock`.
//! Whoever writes the plan database or a project file (the app or the
//! daemon) holds it for the write. `flock` locks belong to the open file, so
//! two opens in one process conflict too, and the lock goes away when the
//! holder exits or crashes. The holder's name is written into the file for
//! the "busy" message.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn lock_path(project: &Path) -> PathBuf {
    project.join(".maker").join("plans.db.lock")
}

#[derive(Debug)]
pub struct ProjectLock {
    file: File,
    path: PathBuf,
}

fn try_flock(f: &File) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: flock on a valid, owned descriptor.
        let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if r == 0 {
            return Ok(true);
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Ok(false);
        }
        Err(e)
    }
    #[cfg(not(unix))]
    {
        let _ = f;
        Ok(true)
    }
}

/// Lock any file path (also used for the daemon's single-instance lock).
pub fn try_lock_file(path: &Path, holder: &str) -> std::io::Result<Option<File>> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    if !try_flock(&f)? {
        return Ok(None);
    }
    f.set_len(0)?;
    f.seek(SeekFrom::Start(0))?;
    let _ = write!(f, "{holder} pid {}", std::process::id());
    let _ = f.flush();
    Ok(Some(f))
}

/// Who holds the lock (from the file), for messages.
pub fn holder(project: &Path) -> Option<String> {
    let mut s = String::new();
    File::open(lock_path(project)).ok()?.read_to_string(&mut s).ok()?;
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

impl ProjectLock {
    /// Try once.
    pub fn try_acquire(project: &Path, holder: &str) -> std::io::Result<Option<ProjectLock>> {
        let path = lock_path(project);
        Ok(try_lock_file(&path, holder)?.map(|file| ProjectLock { file, path }))
    }

    /// Try for up to `wait`, then give up with a plain message.
    pub fn acquire(project: &Path, holder_name: &str, wait: Duration) -> Result<ProjectLock, String> {
        let t = Instant::now();
        loop {
            match Self::try_acquire(project, holder_name) {
                Ok(Some(l)) => return Ok(l),
                Ok(None) if t.elapsed() < wait => std::thread::sleep(Duration::from_millis(20)),
                Ok(None) => return Err(format!("the plans are busy ({}); try again in a moment", holder(project).unwrap_or_else(|| "another writer".into()))),
                Err(e) => return Err(format!("could not lock the project: {e}")),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ProjectLock {
    fn drop(&mut self) {
        let _ = self.file.set_len(0);
        // Closing the file releases the flock.
    }
}

/// Run `f` while holding the project lock.
pub fn with_lock<T>(project: &Path, holder: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let _l = ProjectLock::acquire(project, holder, Duration::from_secs(5))?;
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_writer_at_a_time() {
        let d = tempfile::tempdir().unwrap();
        let a = ProjectLock::try_acquire(d.path(), "app").unwrap().expect("first");
        assert!(ProjectLock::try_acquire(d.path(), "daemon").unwrap().is_none(), "second writer refused");
        assert!(holder(d.path()).unwrap().starts_with("app pid"));
        let e = ProjectLock::acquire(d.path(), "daemon", Duration::from_millis(60)).unwrap_err();
        assert!(e.contains("busy") && e.contains("app"), "{e}");
        drop(a);
        let b = ProjectLock::try_acquire(d.path(), "daemon").unwrap().expect("free after release");
        assert!(holder(d.path()).unwrap().starts_with("daemon"));
        drop(b);
    }

    #[test]
    fn waiting_writer_gets_it_when_released() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().to_path_buf();
        let a = ProjectLock::try_acquire(&root, "app").unwrap().unwrap();
        let r2 = root.clone();
        let t = std::thread::spawn(move || ProjectLock::acquire(&r2, "daemon", Duration::from_secs(5)).map(|_| ()));
        std::thread::sleep(Duration::from_millis(100));
        drop(a);
        assert!(t.join().unwrap().is_ok());
    }

    #[test]
    fn with_lock_serialises_writes() {
        let d = tempfile::tempdir().unwrap();
        let root = std::sync::Arc::new(d.path().to_path_buf());
        let inside = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let max = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let hs: Vec<_> = (0..4)
            .map(|i| {
                let (root, inside, max) = (root.clone(), inside.clone(), max.clone());
                std::thread::spawn(move || {
                    with_lock(&root, &format!("w{i}"), || {
                        let n = inside.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        max.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(30));
                        inside.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(())
                    })
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap().unwrap();
        }
        assert_eq!(max.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
