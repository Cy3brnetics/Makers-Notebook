//! Publish CI-validated plugin snapshots and import them from a mounted private registry.
use base64::{engine::general_purpose::STANDARD, Engine};
use mn_keys::{sign, PrivateKey, Zeroizing};
use mn_plugins::{discover, manifest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const NS: &str = "maker-plugin-ci-v1";
const LIMIT: usize = 32 << 20;
type Files = BTreeMap<String, String>;

#[derive(Serialize, Deserialize)]
struct Attestation {
    id: String,
    version: String,
    sha256: String,
    check: String,
}

fn bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err("expected a regular file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("registry file exceeds size limit".into());
    }
    Ok(bytes)
}

fn release(root: &Path, id: &str, version: &str) -> Result<PathBuf> {
    if !manifest::valid_id(id)
        || version.is_empty()
        || version.len() > 128
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        return Err("invalid release coordinate".into());
    }
    Ok(root.join(id).join(version))
}

fn unpack(bytes: &[u8], dir: &Path) -> Result<manifest::Manifest> {
    let files: Files = serde_json::from_slice(bytes)?;
    if files.len() > discover::MAX_FILES {
        return Err("too many plugin files".into());
    }
    fs::create_dir(dir)?;
    for (name, encoded) in files {
        if !manifest::safe_rel(&name)
            || name.contains(':')
            || !Path::new(&name)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err("unsafe plugin path".into());
        }
        let bytes = STANDARD.decode(encoded)?;
        if bytes.len() as u64 > discover::MAX_FILE_BYTES {
            return Err("plugin file exceeds limit".into());
        }
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        use std::io::Write;
        fs::File::create_new(path)?.write_all(&bytes)?;
    }
    let errors = manifest::validate(dir);
    if !errors.is_empty() {
        return Err(format!("invalid plugin: {errors:?}").into());
    }
    Ok(manifest::load(dir)?)
}

fn publish(source: &Path, registry: &Path, key: &Path) -> Result<()> {
    let m = manifest::load(source)?;
    let dest = release(registry, &m.id, &m.version)?;
    let mut files = Files::new();
    let mut total = 0;
    for rel in discover::files(source)? {
        let bytes = bounded(&source.join(&rel), discover::MAX_FILE_BYTES as usize)?;
        let encoded = STANDARD.encode(bytes);
        total += encoded.len() + rel.len();
        if total > LIMIT {
            return Err("package exceeds size limit".into());
        }
        files.insert(rel, encoded);
    }
    let artifact = serde_json::to_vec(&files)?;
    if artifact.len() > LIMIT {
        return Err("package exceeds size limit".into());
    }
    let snapshot = tempfile::tempdir()?;
    let checked = unpack(&artifact, &snapshot.path().join(&m.id))?;
    if checked.version != m.version {
        return Err("plugin version changed during packaging".into());
    }
    let statement = serde_json::to_vec(&Attestation {
        id: m.id,
        version: m.version,
        sha256: sign::hex(&Sha256::digest(&artifact)),
        check: "manifest-validation-v1".into(),
    })?;
    let secret = Zeroizing::new(fs::read_to_string(key)?);
    let signature = sign::sign_bytes(
        &PrivateKey::from_openssh(secret.as_bytes())?,
        NS,
        &statement,
    )?;
    fs::create_dir_all(dest.parent().unwrap())?;
    let stage = tempfile::tempdir_in(dest.parent().unwrap())?;
    for (name, bytes) in [
        ("plugin.bundle", artifact.as_slice()),
        ("attestation.json", &statement),
        ("attestation.sig", signature.as_bytes()),
    ] {
        fs::write(stage.path().join(name), bytes)?;
    }
    fs::rename(stage.path(), dest)?;
    Ok(())
}

fn import(
    registry: &Path,
    id: &str,
    version: &str,
    public_key: &Path,
    project: &Path,
) -> Result<()> {
    let source = release(registry, id, version)?;
    let trusted = sign::Signer {
        name: "registry CI".into(),
        key: sign::parse_key(&fs::read_to_string(public_key)?)?,
        namespaces: Some(vec![NS.into()]),
    };
    let statement = bounded(&source.join("attestation.json"), 8192)?;
    let signature = String::from_utf8(bounded(&source.join("attestation.sig"), 16384)?)?;
    if !matches!(
        sign::check_bytes(&signature, &statement, NS, &[trusted]),
        sign::Verdict::Trusted { .. }
    ) {
        return Err("untrusted CI attestation".into());
    }
    let att: Attestation = serde_json::from_slice(&statement)?;
    let artifact = bounded(&source.join("plugin.bundle"), LIMIT)?;
    if att.id != id
        || att.version != version
        || att.check != "manifest-validation-v1"
        || att.sha256 != sign::hex(&Sha256::digest(&artifact))
    {
        return Err("release attestation mismatch".into());
    }
    let project = project.canonicalize()?;
    let mut parent = project;
    for segment in [".maker", "plugins"] {
        parent.push(segment);
        match fs::create_dir(&parent) {
            Ok(()) => (),
            Err(e)
                if e.kind() == std::io::ErrorKind::AlreadyExists
                    && fs::symlink_metadata(&parent)?.is_dir() =>
            {
                ()
            }
            Err(e) => return Err(e.into()),
        }
    }
    let stage = tempfile::tempdir_in(&parent)?;
    let plugin = stage.path().join(id);
    let m = unpack(&artifact, &plugin)?;
    if m.id != id || m.version != version {
        return Err("manifest coordinate mismatch".into());
    }
    let dest = parent.join(id);
    if dest.try_exists()? {
        return Err("plugin already installed".into());
    }
    fs::rename(plugin, dest)?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, source, registry, key] if cmd == "publish" => publish(source.as_ref(), registry.as_ref(), key.as_ref()),
        [cmd, registry, id, version, key, project] if cmd == "import" => import(registry.as_ref(), id, version, key.as_ref(), project.as_ref()),
        _ => Err("usage: plugin-registry publish PLUGIN REGISTRY CI_PRIVATE_KEY | import REGISTRY ID VERSION PINNED_PUBLIC_KEY PROJECT".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_plugins::{ApprovalStore, PluginState};

    #[test]
    fn signed_registry_roundtrip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let registry = root.join("registry");
        let project = root.join("project");
        fs::create_dir(&project)?;
        let key = root.join("ci");
        let other = root.join("other");
        for path in [&key, &other] {
            assert!(std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(path)
                .status()?
                .success());
        }
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills/maker-plugin/examples/pin-map");
        publish(&fixture, &registry, &key)?;
        let version = manifest::load(&fixture)?.version;
        let install = |key: &Path| import(&registry, "pin-map", &version, key, &project);
        assert!(install(&other.with_extension("pub")).is_err());
        let release = release(&registry, "pin-map", &version)?;
        let artifact = release.join("plugin.bundle");
        let original = fs::read(&artifact)?;
        fs::write(&artifact, b"changed")?;
        assert!(install(&key.with_extension("pub")).is_err());
        assert!(!discover::project_dir(&project).join("pin-map").exists());
        fs::write(&artifact, original)?;
        install(&key.with_extension("pub"))?;
        let data = root.join("data");
        let record = discover::discover(Some(&project), &data).pop().unwrap();
        assert_eq!(record.hash, discover::hash(&fixture)?);
        let approvals = ApprovalStore::project(&data, &project);
        assert!(matches!(
            approvals.state(&record),
            PluginState::Quarantined { .. }
        ));
        approvals.approve(&record.id, &record.hash, vec![], 0)?;
        assert!(install(&key.with_extension("pub")).is_err());
        assert_eq!(approvals.state(&record).granted(), Some([].as_slice()));
        Ok(())
    }
}
