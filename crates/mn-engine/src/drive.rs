//! Drive detection for model libraries (ADR 0024, "Model libraries on other drives").
//!
//! A [`VolumeTable`] is a snapshot of `/proc/self/mountinfo` plus
//! `lsblk -J` output. All classification is pure over that snapshot so it can
//! be tested with captured samples; [`VolumeTable::snapshot`] gathers the real
//! data on Linux and returns an empty table elsewhere (every path is then
//! [`DriveKind::Unknown`], still usable as a library).

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Broad drive class used for badges, speed defaults and run-time choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveKind {
    /// NVMe SSD (internal M.2/U.2, or Thunderbolt NVMe enclosure).
    Nvme,
    /// SATA/SAS (or unknown-transport) solid-state drive.
    Ssd,
    /// Rotational hard disk.
    Hdd,
    /// USB-attached drive (stick, SSD or HDD enclosure).
    Usb,
    /// Network filesystem (NFS, SMB/CIFS, sshfs, ...).
    Network,
    /// RAM-backed filesystem (`tmpfs`, `ramfs`).
    Ram,
    Unknown,
}

impl DriveKind {
    /// Short label for badges ("NVMe", "SSD", "HDD", "USB", "Network", "RAM", "Drive").
    pub fn label(self) -> &'static str {
        match self {
            Self::Nvme => "NVMe",
            Self::Ssd => "SSD",
            Self::Hdd => "HDD",
            Self::Usb => "USB",
            Self::Network => "Network",
            Self::Ram => "RAM",
            Self::Unknown => "Drive",
        }
    }
}

/// What the engine knows about the drive a path lives on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveInfo {
    pub kind: DriveKind,
    /// Unplug-able: USB, `RM=1`, or a network share.
    pub removable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotational: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_type: Option<String>,
    /// Mount source (`/dev/nvme0n1`, `nas:/export`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_point: Option<PathBuf>,
    /// Filesystem UUID (`/dev/disk/by-uuid`); stable across mount path changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    /// Path of the queried directory inside the filesystem (btrfs subvolume
    /// root joined with the path below the mount point).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_path: Option<String>,
    /// Mounted read-only (`ro` mount option).
    #[serde(default)]
    pub read_only_mount: bool,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub free_bytes: u64,
}

impl DriveInfo {
    /// An unclassified drive (non-Linux, or a path outside any known mount).
    pub fn unknown() -> Self {
        Self {
            kind: DriveKind::Unknown,
            removable: false,
            rotational: None,
            transport: None,
            model: None,
            fs_type: None,
            device: None,
            mount_point: None,
            volume_uuid: None,
            volume_label: None,
            volume_path: None,
            read_only_mount: false,
            total_bytes: 0,
            free_bytes: 0,
        }
    }

    /// True for network filesystems (always treated as slow).
    pub fn is_network(&self) -> bool {
        self.kind == DriveKind::Network
    }
}

/// One line of `/proc/self/mountinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    /// Path inside the filesystem that is mounted (btrfs subvolume, bind source).
    pub root: String,
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub source: String,
    pub read_only: bool,
}

/// One block device from `lsblk -J`, flattened, with its parent index.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlockDev {
    pub name: String,
    pub path: Option<String>,
    pub uuid: Option<String>,
    pub label: Option<String>,
    pub mountpoints: Vec<String>,
    pub rota: Option<bool>,
    pub tran: Option<String>,
    pub rm: Option<bool>,
    pub hotplug: Option<bool>,
    pub model: Option<String>,
    pub fstype: Option<String>,
    pub dev_type: Option<String>,
    pub parent: Option<usize>,
}

/// Network filesystem types (always [`DriveKind::Network`]).
pub const NETWORK_FS_TYPES: &[&str] = &[
    "nfs", "nfs4", "cifs", "smb3", "smbfs", "sshfs", "fuse.sshfs", "9p", "ceph", "glusterfs",
    "fuse.glusterfs", "davfs", "fuse.davfs", "fuse.rclone", "afs", "lustre", "beegfs", "virtiofs",
    "fuse.gvfsd-fuse", "fuse.s3fs", "fuse.juicefs",
];

/// Decode the octal escapes (`\040`, `\011`, `\012`, `\134`) used in mountinfo paths.
pub fn unescape_mount_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 4 <= bytes.len() {
            let oct = &bytes[i + 1..i + 4];
            if oct.iter().all(|b| (b'0'..=b'7').contains(b)) {
                let oct = std::str::from_utf8(oct).unwrap_or("0");
                if let Ok(v) = u8::from_str_radix(oct, 8) {
                    out.push(v);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse `/proc/self/mountinfo` text. Malformed lines are skipped.
pub fn parse_mountinfo(text: &str) -> Vec<MountEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(sep) = fields.iter().position(|f| *f == "-") else {
            continue;
        };
        if sep < 6 || sep + 1 >= fields.len() {
            continue;
        }
        let fs_type = fields[sep + 1].to_string();
        let source = fields.get(sep + 2).map(|s| unescape_mount_path(s)).unwrap_or_default();
        let opts = fields[5];
        out.push(MountEntry {
            root: unescape_mount_path(fields[3]),
            mount_point: PathBuf::from(unescape_mount_path(fields[4])),
            fs_type,
            source,
            read_only: opts.split(',').any(|o| o == "ro"),
        });
    }
    out
}

fn json_bool(v: Option<&serde_json::Value>) -> Option<bool> {
    match v? {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) => n.as_u64().map(|n| n != 0),
        serde_json::Value::String(s) => match s.trim() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn json_str(v: Option<&serde_json::Value>) -> Option<String> {
    match v? {
        serde_json::Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        _ => None,
    }
}

/// Parse `lsblk -J` output (any column subset; booleans as JSON bools or
/// `"0"/"1"` strings; `mountpoints` array or legacy `mountpoint` string).
pub fn parse_lsblk_json(text: &str) -> Result<Vec<BlockDev>, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("lsblk JSON: {e}"))?;
    let devices = root
        .get("blockdevices")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "lsblk JSON: missing blockdevices".to_string())?;
    let mut out = Vec::new();
    fn walk(v: &serde_json::Value, parent: Option<usize>, out: &mut Vec<BlockDev>) {
        let mut mountpoints: Vec<String> = Vec::new();
        if let Some(arr) = v.get("mountpoints").and_then(|m| m.as_array()) {
            mountpoints.extend(arr.iter().filter_map(|m| m.as_str()).map(str::to_string));
        }
        if let Some(mp) = json_str(v.get("mountpoint")) {
            if !mountpoints.contains(&mp) {
                mountpoints.push(mp);
            }
        }
        let dev = BlockDev {
            name: json_str(v.get("name")).unwrap_or_default(),
            path: json_str(v.get("path")),
            uuid: json_str(v.get("uuid")),
            label: json_str(v.get("label")),
            mountpoints,
            rota: json_bool(v.get("rota")),
            tran: json_str(v.get("tran")).map(|t| t.to_ascii_lowercase()),
            rm: json_bool(v.get("rm")),
            hotplug: json_bool(v.get("hotplug")),
            model: json_str(v.get("model")),
            fstype: json_str(v.get("fstype")),
            dev_type: json_str(v.get("type")),
            parent,
        };
        let idx = out.len();
        out.push(dev);
        if let Some(children) = v.get("children").and_then(|c| c.as_array()) {
            for c in children {
                walk(c, Some(idx), out);
            }
        }
    }
    for d in devices {
        walk(d, None, &mut out);
    }
    Ok(out)
}

/// Snapshot of mounts and block devices used to classify paths.
#[derive(Debug, Clone, Default)]
pub struct VolumeTable {
    pub mounts: Vec<MountEntry>,
    pub devices: Vec<BlockDev>,
}

impl VolumeTable {
    /// Build a table from captured `mountinfo` and `lsblk -J` text.
    pub fn from_texts(mountinfo: &str, lsblk_json: Option<&str>) -> Self {
        Self {
            mounts: parse_mountinfo(mountinfo),
            devices: lsblk_json.and_then(|t| parse_lsblk_json(t).ok()).unwrap_or_default(),
        }
    }

    /// Read the live mount table and `lsblk` (Linux); empty elsewhere.
    pub fn snapshot() -> Self {
        #[cfg(target_os = "linux")]
        {
            let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
            let lsblk = run_lsblk();
            Self::from_texts(&mountinfo, lsblk.as_deref())
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::default()
        }
    }

    /// The mount that contains `path` (longest mount point prefix; for stacked
    /// mounts on one point, the last one listed wins, as in the kernel).
    pub fn mount_for(&self, path: &Path) -> Option<&MountEntry> {
        let mut best: Option<&MountEntry> = None;
        for m in &self.mounts {
            if path.starts_with(&m.mount_point) {
                let better = match best {
                    None => true,
                    Some(b) => m.mount_point.as_os_str().len() >= b.mount_point.as_os_str().len(),
                };
                if better {
                    best = Some(m);
                }
            }
        }
        best
    }

    fn device_for_source(&self, source: &str) -> Option<usize> {
        if !source.starts_with("/dev/") {
            return None;
        }
        let base = source.rsplit('/').next().unwrap_or(source);
        self.devices
            .iter()
            .position(|d| d.path.as_deref() == Some(source))
            .or_else(|| self.devices.iter().position(|d| d.name == base))
    }

    fn ancestors(&self, idx: usize) -> Vec<usize> {
        let mut chain = vec![idx];
        let mut cur = self.devices[idx].parent;
        while let Some(p) = cur {
            if chain.contains(&p) {
                break;
            }
            chain.push(p);
            cur = self.devices[p].parent;
        }
        chain
    }

    /// Classify the drive behind `path` (no free-space numbers; see [`probe_path`]).
    pub fn describe(&self, path: &Path) -> DriveInfo {
        let mut info = DriveInfo::unknown();
        let Some(m) = self.mount_for(path) else {
            return info;
        };
        info.fs_type = Some(m.fs_type.clone());
        info.device = Some(m.source.clone());
        info.mount_point = Some(m.mount_point.clone());
        info.read_only_mount = m.read_only;
        let below = path.strip_prefix(&m.mount_point).unwrap_or(Path::new(""));
        info.volume_path = Some(join_volume_path(&m.root, below));

        let fs = m.fs_type.as_str();
        if NETWORK_FS_TYPES.contains(&fs) || fs.starts_with("nfs") {
            info.kind = DriveKind::Network;
            info.removable = true;
            return info;
        }
        if fs == "tmpfs" || fs == "ramfs" {
            info.kind = DriveKind::Ram;
            return info;
        }
        let Some(idx) = self.device_for_source(&m.source) else {
            return info;
        };
        let dev = &self.devices[idx];
        info.volume_uuid = dev.uuid.clone();
        info.volume_label = dev.label.clone();
        let chain = self.ancestors(idx);
        let top = &self.devices[*chain.last().unwrap_or(&idx)];
        let tran = chain.iter().find_map(|&i| self.devices[i].tran.clone());
        let rota = dev.rota.or(top.rota);
        let rm = chain.iter().any(|&i| self.devices[i].rm == Some(true));
        info.model = top.model.clone().or_else(|| dev.model.clone());
        info.rotational = rota;
        info.transport = tran.clone();
        let (kind, removable) = classify(tran.as_deref(), rota, rm, &top.name);
        info.kind = kind;
        info.removable = removable;
        info
    }

    /// Current mount paths where the filesystem `uuid` exposes `volume_path`
    /// (handles a drive that comes back under a different mount point).
    pub fn locate(&self, uuid: &str, volume_path: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for (i, d) in self.devices.iter().enumerate() {
            if d.uuid.as_deref() != Some(uuid) {
                continue;
            }
            let path = d.path.clone().unwrap_or_else(|| format!("/dev/{}", d.name));
            for m in &self.mounts {
                let matches = m.source == path || self.device_for_source(&m.source) == Some(i);
                if !matches {
                    continue;
                }
                if let Some(rest) = strip_volume_root(volume_path, &m.root) {
                    let p = if rest.is_empty() { m.mount_point.clone() } else { m.mount_point.join(rest) };
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
            // Fall back to lsblk's own mount points only when mountinfo has no
            // line for this device at all (lsblk does not say which subvolume).
            let in_mountinfo = self.mounts.iter().any(|m| m.source == path || self.device_for_source(&m.source) == Some(i));
            for mp in d.mountpoints.iter().filter(|_| !in_mountinfo) {
                if mp.starts_with('/') {
                    let p = PathBuf::from(mp).join(volume_path.trim_start_matches('/'));
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }
}

/// Classify a drive from transport, rotational flag, removable flag and kernel name.
pub fn classify(tran: Option<&str>, rota: Option<bool>, rm: bool, name: &str) -> (DriveKind, bool) {
    match tran {
        Some("usb") => (DriveKind::Usb, true),
        Some("nvme") => (DriveKind::Nvme, rm),
        _ if name.starts_with("nvme") => (DriveKind::Nvme, rm),
        _ if name.starts_with("mmcblk") => (DriveKind::Usb, true),
        _ if rota == Some(true) => (DriveKind::Hdd, rm),
        Some("sata" | "ata" | "sas" | "scsi" | "spi") if rota == Some(false) => (DriveKind::Ssd, rm),
        _ if rota == Some(false) => (DriveKind::Ssd, rm),
        _ => (DriveKind::Unknown, rm),
    }
}

fn join_volume_path(root: &str, below: &Path) -> String {
    let mut s = root.trim_end_matches('/').to_string();
    for c in below.components() {
        if let Component::Normal(n) = c {
            s.push('/');
            s.push_str(&n.to_string_lossy());
        }
    }
    if s.is_empty() {
        "/".to_string()
    } else {
        s
    }
}

fn strip_volume_root<'a>(volume_path: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return Some(volume_path.trim_start_matches('/'));
    }
    let rest = volume_path.strip_prefix(root)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix('/')
    }
}

#[cfg(target_os = "linux")]
fn run_lsblk() -> Option<String> {
    let try_cols = |cols: &str| -> Option<String> {
        let out = std::process::Command::new("lsblk")
            .args(["-J", "-b", "-o", cols])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    try_cols("NAME,PATH,UUID,LABEL,MOUNTPOINTS,ROTA,TRAN,RM,HOTPLUG,MODEL,FSTYPE,TYPE")
        .or_else(|| try_cols("NAME,UUID,LABEL,MOUNTPOINT,ROTA,TRAN,RM,MODEL,FSTYPE,TYPE"))
}

/// Total and free bytes of the filesystem holding `path` (`statvfs`).
pub fn fs_space(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid NUL-terminated path and `st` a valid out-pointer.
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
        if rc != 0 {
            return None;
        }
        let frsize = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
        Some((st.f_blocks as u64 * frsize, st.f_bavail as u64 * frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether the current user can create files in `dir`.
pub fn dir_writable(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: valid NUL-terminated path.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(dir).map(|m| !m.permissions().readonly()).unwrap_or(false)
    }
}

/// Classify `path` with `table` and fill in free/total space.
pub fn probe_path(table: &VolumeTable, path: &Path) -> DriveInfo {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut info = table.describe(&canon);
    if let Some((total, free)) = fs_space(&canon) {
        info.total_bytes = total;
        info.free_bytes = free;
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP_LSBLK: &str = include_str!("../fixtures/lsblk-desktop.json");
    const DESKTOP_MOUNTINFO: &str = include_str!("../fixtures/mountinfo-desktop.txt");

    #[test]
    fn mountinfo_parses_escapes_subvolumes_and_stacked_autofs() {
        let mounts = parse_mountinfo(DESKTOP_MOUNTINFO);
        let cache = mounts.iter().find(|m| m.mount_point == Path::new("/mnt/ssd/cache")).unwrap();
        assert_eq!(cache.root, "/cache");
        assert_eq!(cache.fs_type, "btrfs");
        assert_eq!(cache.source, "/dev/nvme0n1");
        assert!(!cache.read_only);

        let esc = parse_mountinfo("1 2 0:1 / /media/My\\040Disk ro,relatime - exfat /dev/sdz1 ro\n");
        assert_eq!(esc[0].mount_point, Path::new("/media/My Disk"));
        assert!(esc[0].read_only);
        assert_eq!(unescape_mount_path("a\\134b"), "a\\b");

        // autofs and the NFS mount stacked on the same point: the later (NFS) wins.
        let t = VolumeTable::from_texts(DESKTOP_MOUNTINFO, Some(DESKTOP_LSBLK));
        let m = t.mount_for(Path::new("/mnt/net/data01-tr01/models")).unwrap();
        assert_eq!(m.fs_type, "nfs4");
    }

    #[test]
    fn real_desktop_lsblk_classifies_nvme_hdd_network_and_ram() {
        let t = VolumeTable::from_texts(DESKTOP_MOUNTINFO, Some(DESKTOP_LSBLK));

        let nvme = t.describe(Path::new("/mnt/ssd/cache/models"));
        assert_eq!(nvme.kind, DriveKind::Nvme);
        assert!(!nvme.removable);
        assert_eq!(nvme.volume_uuid.as_deref(), Some("719d07dc-54fb-443a-928f-e51892f99a8c"));
        assert_eq!(nvme.volume_path.as_deref(), Some("/cache/models"));
        assert_eq!(nvme.model.as_deref(), Some("KINGSTON SA1000M8960G"));

        // /home is a btrfs subvolume on LUKS on NVMe: the crypt node has no
        // transport, so it is inherited from the parent disk.
        let home = t.describe(Path::new("/home/user/.local/share"));
        assert_eq!(home.kind, DriveKind::Nvme);
        assert_eq!(home.volume_path.as_deref(), Some("/@home/user/.local/share"));
        assert_eq!(home.volume_uuid.as_deref(), Some("f72a4835-fee0-4086-8e26-c88df3e58665"));

        let hdd = t.describe(Path::new("/mnt/photos/x"));
        assert_eq!(hdd.kind, DriveKind::Hdd);
        assert_eq!(hdd.rotational, Some(true));

        let nas = t.describe(Path::new("/mnt/net/data01-tr01/models"));
        assert_eq!(nas.kind, DriveKind::Network);
        assert!(nas.is_network());
        assert_eq!(nas.volume_uuid, None);

        assert_eq!(t.describe(Path::new("/tmp/x")).kind, DriveKind::Ram);
    }

    #[test]
    fn lsblk_shapes_usb_ssd_string_bools_legacy_mountpoint_and_missing_uuid() {
        // Older util-linux: booleans as "0"/"1" strings and a single `mountpoint`.
        let usb = r#"{"blockdevices":[
          {"name":"sdb","rota":"0","tran":"usb","rm":"1","model":"Samsung T7","type":"disk","children":[
            {"name":"sdb1","uuid":"AAAA-BBBB","label":"MODELS","mountpoint":"/run/media/u/MODELS","rota":"0","tran":null,"rm":"1","fstype":"exfat","type":"part"}
          ]}]}"#;
        let devs = parse_lsblk_json(usb).unwrap();
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[1].parent, Some(0));
        assert_eq!(devs[1].mountpoints, vec!["/run/media/u/MODELS".to_string()]);
        let mi = "10 1 8:17 / /run/media/u/MODELS rw,nosuid - exfat /dev/sdb1 rw\n";
        let t = VolumeTable::from_texts(mi, Some(usb));
        let d = t.describe(Path::new("/run/media/u/MODELS/lib"));
        assert_eq!(d.kind, DriveKind::Usb);
        assert!(d.removable);
        assert_eq!(d.rotational, Some(false));
        assert_eq!(d.volume_label.as_deref(), Some("MODELS"));
        assert_eq!(d.volume_uuid.as_deref(), Some("AAAA-BBBB"));
        assert_eq!(d.model.as_deref(), Some("Samsung T7"));

        // SATA SSD, numeric booleans, no UUID (e.g. a fresh partition).
        let sata = r#"{"blockdevices":[{"name":"sdc","rota":0,"tran":"sata","rm":0,"type":"disk","children":[
            {"name":"sdc1","path":"/dev/sdc1","uuid":null,"mountpoints":["/data",null],"fstype":"ext4","type":"part"}]}]}"#;
        let t = VolumeTable::from_texts("5 1 8:33 / /data rw - ext4 /dev/sdc1 rw\n", Some(sata));
        let d = t.describe(Path::new("/data/models"));
        assert_eq!(d.kind, DriveKind::Ssd);
        assert_eq!(d.volume_uuid, None);
        assert!(!d.removable);

        // USB hard disk: still USB (removable), rotational recorded.
        assert_eq!(classify(Some("usb"), Some(true), false, "sdd"), (DriveKind::Usb, true));
        assert_eq!(classify(None, Some(true), false, "sda"), (DriveKind::Hdd, false));
        assert_eq!(classify(None, None, false, "nvme2n1"), (DriveKind::Nvme, false));
        assert_eq!(classify(None, None, false, "vda"), (DriveKind::Unknown, false));

        assert!(parse_lsblk_json("{}").is_err());
        assert!(parse_lsblk_json("not json").is_err());
    }

    #[test]
    fn locate_finds_volume_after_mount_path_change() {
        let lsblk = r#"{"blockdevices":[{"name":"sdb","tran":"usb","rota":false,"rm":true,"type":"disk","children":[
            {"name":"sdb1","path":"/dev/sdb1","uuid":"1234-ABCD","mountpoints":["/run/media/u/T7"],"type":"part"}]}]}"#;
        let before = VolumeTable::from_texts("1 1 8:17 / /media/T7 rw - exfat /dev/sdb1 rw\n", Some(lsblk));
        let d = before.describe(Path::new("/media/T7/models"));
        assert_eq!(d.volume_path.as_deref(), Some("/models"));
        let after = VolumeTable::from_texts("1 1 8:17 / /run/media/u/T7 rw - exfat /dev/sdb1 rw\n", Some(lsblk));
        assert_eq!(after.locate("1234-ABCD", "/models"), vec![PathBuf::from("/run/media/u/T7/models")]);
        assert!(after.locate("FFFF-0000", "/models").is_empty());

        // btrfs subvolume: only mounts whose root contains the volume path match.
        let t = VolumeTable::from_texts(DESKTOP_MOUNTINFO, Some(DESKTOP_LSBLK));
        assert_eq!(
            t.locate("719d07dc-54fb-443a-928f-e51892f99a8c", "/cache/models"),
            vec![PathBuf::from("/mnt/ssd/cache/models")]
        );
    }
}
