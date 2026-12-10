use super::{clean, refs, Bundle, MAX_BYTES, MAX_FILES};
use std::path::{Path, PathBuf};

/// Build an isolated revision bundle. Root zero is the model's repository,
/// root one is its versioned library directory, followed by installed libraries.
pub fn collect_revision(
    main: &str,
    libraries: &[PathBuf],
    mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>, String>,
) -> Result<Bundle, String> {
    let portable = |s: &str| !s.contains(['\\', ':', '\0']) && !s.starts_with('/');
    let main = clean(Path::new(main))
        .filter(|p| !p.as_os_str().is_empty() && portable(main))
        .ok_or_else(|| format!("invalid revision model path: {main}"))?;
    let path = main.to_string_lossy().replace('\\', "/");
    let data = read(&path)?.ok_or_else(|| format!("{path} does not exist at this revision"))?;
    let mut bundle = Bundle {
        main: format!("/project/{path}"),
        total_bytes: data.len() as u64,
        ..Bundle::default()
    };
    if bundle.total_bytes > MAX_BYTES {
        return Err("revision bundle exceeds size limit".into());
    }
    bundle.files.insert(bundle.main.clone(), data);
    let mut stack = vec![(0usize, main, bundle.main.clone())];
    while let Some((root, rel, key)) = stack.pop() {
        let path = rel.display();
        for (is_scad, target) in refs(&String::from_utf8_lossy(&bundle.files[&key])) {
            let local = clean(&rel.parent().unwrap_or(Path::new("")).join(&target))
                .filter(|_| portable(&target))
                .ok_or_else(|| format!("{path}: dependency outside root: {target}"))?;
            let candidates = std::iter::once((root, local)).chain(
                clean(Path::new(&target))
                    .into_iter()
                    .flat_map(|p| (1..libraries.len() + 2).map(move |r| (r, p.clone()))),
            );
            let mut found = false;
            for (r, p) in candidates {
                let name = p.to_string_lossy().replace('\\', "/");
                let dest = if r == 0 {
                    format!("/project/{name}")
                } else {
                    format!("/lib{}/{name}", r - 1)
                };
                if bundle.files.contains_key(&dest) {
                    found = true;
                    break;
                }
                let data = match r {
                    0 => read(&name)?,
                    1 => read(&format!(".maker/libraries/{name}"))?,
                    _ => {
                        let base = &libraries[r - 2];
                        match base.join(&p).canonicalize() {
                            Ok(f)
                                if f.starts_with(
                                    base.canonicalize().map_err(|e| e.to_string())?,
                                ) =>
                            {
                                Some(std::fs::read(f).map_err(|e| e.to_string())?)
                            }
                            Ok(_) => {
                                return Err(format!(
                                    "{path}: library dependency outside root: {target}"
                                ))
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                };
                if let Some(data) = data {
                    bundle.total_bytes += data.len() as u64;
                    if bundle.files.len() >= MAX_FILES || bundle.total_bytes > MAX_BYTES {
                        return Err("revision bundle limit reached".into());
                    }
                    bundle.files.insert(dest.clone(), data);
                    if is_scad {
                        stack.push((r, p, dest));
                    }
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(format!("{path}: missing revision dependency {target}"));
            }
        }
    }
    Ok(bundle)
}
