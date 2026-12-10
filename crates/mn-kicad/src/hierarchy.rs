//! Load the selected sheet instance from a working tree or revision.
use crate::{parse_file, sch, sexpr, Doc};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct Sheet {
    pub id: String,
    pub name: String,
    pub error: Option<String>,
    pub path: Option<String>,
}

fn target(root: &Path, parent: &Path, file: &str) -> Result<PathBuf, String> {
    let file = Path::new(file);
    if file.is_absolute()
        || !file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sch"))
    {
        return Err("Expected a project-relative schematic filename".into());
    }
    let full = parent
        .join(file)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !full.starts_with(root) || !full.is_file() {
        return Err("Sheet must be a file inside the project".into());
    }
    Ok(full)
}

pub fn load(root: &Path, full: &Path, branch: &[String]) -> Result<(Doc, Vec<Sheet>), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let project = full.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let file = full.canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&root) {
        return Err("File outside project".into());
    }
    if !full
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sch"))
    {
        if !branch.is_empty() {
            return Err("Expected a schematic".into());
        }
        let bytes = fs::read(file).map_err(|e| e.to_string())?;
        return Ok((
            parse_file(&full.to_string_lossy(), &bytes).map_err(|e| e.to_string())?,
            vec![],
        ));
    }
    let mut read = |p: &Path| fs::read_to_string(p).map_err(|e| e.to_string());
    walk(
        file,
        project,
        branch,
        &mut read,
        |parent, name| target(&root, parent, name),
        &root,
    )?
    .ok_or_else(|| "Sheet instance no longer exists".into())
}

/// A missing root represents an added or deleted design. Once the root exists,
/// a missing file referenced by a sheet is a broken link in that tree.
pub fn revision_side(
    file: &Path,
    branch: &[String],
    mut read: impl FnMut(&Path) -> Result<Option<String>, String>,
) -> Result<Option<(Doc, Vec<Sheet>)>, String> {
    let mut missing_root = false;
    let result = revision_branch(file, branch, |path| {
        read(path)?.ok_or_else(|| {
            missing_root = path == file;
            "File missing".to_string()
        })
    });
    if missing_root {
        Ok(None)
    } else {
        result
    }
}

/// Follow a UUID branch using only the supplied tree. A missing instance is
/// distinct from a declared instance whose file cannot be read.
pub fn revision_branch(
    file: &Path,
    branch: &[String],
    read: impl FnMut(&Path) -> Result<String, String>,
) -> Result<Option<(Doc, Vec<Sheet>)>, String> {
    if file.file_name().is_none()
        || file.components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return Err("Expected a schematic path within the VCS route".into());
    }
    let project = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    walk(
        file.into(),
        project,
        branch,
        read,
        |parent, name| {
            let path = Path::new(name);
            if name.contains(['\\', ':'])
                || !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sch"))
            {
                return Err("Expected a project-relative schematic filename".into());
            }
            let mut out = parent.to_owned();
            for part in path.components() {
                use std::path::Component::*;
                match part {
                    Normal(s) => out.push(s),
                    CurDir => (),
                    ParentDir if out.pop() => (),
                    _ => return Err("Sheet escapes the VCS route".into()),
                }
            }
            Ok(out)
        },
        Path::new(""),
    )
}

fn walk(
    mut file: PathBuf,
    project: &str,
    branch: &[String],
    mut read: impl FnMut(&Path) -> Result<String, String>,
    resolve: impl Fn(&Path, &str) -> Result<PathBuf, String>,
    root: &Path,
) -> Result<Option<(Doc, Vec<Sheet>)>, String> {
    let mut seen = HashSet::new();
    let mut instance = String::new();
    let mut legacy = None;
    for depth in 0..=branch.len() {
        seen.insert(file.clone());
        let src = read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let node = sexpr::parse(&src).map_err(|e| format!("{}: {e}", file.display()))?;
        if node.head() != Some("kicad_sch") {
            return Err(format!("{}: expected a schematic", file.display()));
        }
        if depth == 0 {
            instance = format!(
                "/{}",
                node.find("uuid")
                    .and_then(|u| u.str_at(1))
                    .unwrap_or("root")
            );
            legacy = node.find("symbol_instances").cloned();
        }
        let mut children = vec![];
        let mut next = None;
        for (i, sheet) in node.find_all("sheet").enumerate() {
            let property = |key: &str| {
                sheet
                    .find_all("property")
                    .find(|p| {
                        p.str_at(1)
                            .is_some_and(|k| k.replace(' ', "").eq_ignore_ascii_case(key))
                    })
                    .and_then(|p| p.str_at(2))
            };
            let name = property("Sheetname").unwrap_or("Unnamed sheet");
            let id = sheet
                .find("uuid")
                .and_then(|u| u.str_at(1))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("sheet-{i}"));
            let filename = property("Sheetfile").unwrap_or("");
            let child = resolve(file.parent().unwrap(), filename)
                .and_then(|p| {
                    if seen.contains(&p) {
                        Err("Recursive sheet link".into())
                    } else {
                        Ok(p)
                    }
                })
                .map_err(|e| format!("{}: {name} ({filename}): {e}", file.display()));
            if branch.get(depth) == Some(&id) {
                next = Some(child?);
                instance.push('/');
                instance.push_str(&id);
                break;
            }
            children.push(Sheet {
                id,
                name: name.into(),
                path: child
                    .as_ref()
                    .ok()
                    .and_then(|p| p.strip_prefix(&root).ok())
                    .map(|p| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")),
                error: child.err(),
            });
        }
        if depth == branch.len() {
            return Ok(Some((
                sch::parse_sheet(&node, Some(&instance), legacy.as_ref(), project)
                    .map_err(|e| e.to_string())?,
                children,
            )));
        }
        let Some(child) = next else { return Ok(None) };
        file = child;
    }
    unreachable!()
}
