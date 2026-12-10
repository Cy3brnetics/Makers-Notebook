//! Pure remote execution plans (`Plan { commands, uploads }`) for installing,
//! starting, stopping, and uninstalling the node agent and WireGuard VPN (ADR 0025 §§ 3, 4).

use crate::node::Node;
use crate::probe::{NodeProbe, PackageManager};
use crate::{ClusterError, Result};
use serde::{Deserialize, Serialize};

/// One file to upload over SFTP before or during plan execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upload {
    /// Local source identifier or path (e.g. `"mn-engine"` or `"mnwg0.conf"`).
    pub source: String,
    /// Destination path on the remote node.
    pub dest: String,
    /// Unix file permissions to apply after atomic upload (e.g. `0o755` or `0o600`).
    pub mode: u32,
}

/// When a [`FileEdit`] runs relative to the plan's commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditPhase {
    BeforeCommands,
    AfterCommands,
}

/// What a [`FileEdit`] does to its file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FileOp {
    /// Replace the file with `content`.
    Write { content: String },
    /// Add a restricted gate line ([`crate::spawn::add_authorized_key`]).
    AddAuthorizedKey { line: String },
    /// Remove every line for this key ([`crate::spawn::remove_line`]).
    RemoveAuthorizedKey { pubkey: String },
}

impl FileOp {
    /// New file content from the current content (`None` when the file does not exist).
    pub fn apply(&self, existing: Option<&str>) -> Result<String> {
        match self {
            Self::Write { content } => Ok(content.clone()),
            Self::AddAuthorizedKey { line } => {
                crate::spawn::add_authorized_key(existing.unwrap_or(""), line)
            }
            Self::RemoveAuthorizedKey { pubkey } => {
                Ok(crate::spawn::remove_line(existing.unwrap_or(""), pubkey))
            }
        }
    }
}

/// A remote file changed over SFTP (read, [`FileOp::apply`], atomic write,
/// then `chmod <mode>`), so no shell command is built from its content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEdit {
    pub phase: EditPhase,
    pub path: String,
    pub mode: u32,
    #[serde(flatten)]
    pub op: FileOp,
}

/// Ordered sequence of file uploads and shell commands shown in the approval UI
/// before anything runs on the remote node.
///
/// Execution order: `uploads`, edits with [`EditPhase::BeforeCommands`],
/// `commands`, then edits with [`EditPhase::AfterCommands`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Plan {
    pub commands: Vec<String>,
    pub uploads: Vec<Upload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<FileEdit>,
}

/// Expand a leading `~` or `~/` in `install_dir` when the remote user's `$HOME`
/// is known from [`NodeProbe::home_dir`], and strip any trailing slash.
pub fn expand_install_dir(install_dir: &str, home_dir: Option<&str>) -> String {
    let trimmed = install_dir.trim();
    let expanded = match home_dir.map(str::trim).filter(|h| !h.is_empty()) {
        Some(home) if trimmed == "~" => home.to_string(),
        Some(home) if trimmed.starts_with("~/") => {
            format!("{}/{}", home.trim_end_matches('/'), &trimmed[2..])
        }
        _ => trimmed.to_string(),
    };
    let clean = expanded.trim_end_matches('/');
    if clean.is_empty() {
        expanded
    } else {
        clean.to_string()
    }
}

fn userspace_vk_lib_dir(dir: &str, pkg: PackageManager, arch: &str) -> String {
    match pkg {
        PackageManager::Apt => {
            let gnu_arch = if arch == "aarch64" {
                "aarch64-linux-gnu"
            } else {
                "x86_64-linux-gnu"
            };
            format!("{dir}/vk/usr/lib/{gnu_arch}")
        }
        _ => format!("{dir}/vk/usr/lib64"),
    }
}

/// Build the full agent installation plan for a [`Node`] and its [`NodeProbe`].
pub fn plan_install_for_node(node: &Node, probe: &NodeProbe) -> Result<Plan> {
    plan_install(
        &node.install_dir,
        node.agent_port,
        node.agent_listen_host(),
        probe,
    )
}

/// Build the full agent installation plan for `install_dir`, `agent_port`, and `listen_host`,
/// checking compatibility against `std::env::consts::ARCH`.
pub fn plan_install(
    install_dir: &str,
    agent_port: u16,
    listen_host: &str,
    probe: &NodeProbe,
) -> Result<Plan> {
    plan_install_for_arch(
        install_dir,
        agent_port,
        listen_host,
        probe,
        std::env::consts::ARCH,
    )
}

/// Testable inner implementation of [`plan_install`] parameterized by `host_arch`.
pub fn plan_install_for_arch(
    install_dir: &str,
    agent_port: u16,
    listen_host: &str,
    probe: &NodeProbe,
    host_arch: &str,
) -> Result<Plan> {
    probe.supported_for_arch(host_arch)?;

    let dir = expand_install_dir(install_dir, probe.home_dir.as_deref());
    let vk = format!("{dir}/vk");
    let bin_dest = format!("{dir}/bin/mn-engine");
    let engine_dir = format!("{dir}/engine");

    if (probe.needs_userspace_vulkan() || probe.needs_userspace_libgomp())
        && probe.pkg_manager == PackageManager::Apt
        && !probe.apt_lists_populated
        && !probe.passwordless_sudo
    {
        return Err(ClusterError::Invalid(
            "root is needed: /var/lib/apt/lists is empty so apt-get download cannot fetch user-space packages without root".into(),
        ));
    }

    let uploads = vec![Upload {
        source: "mn-engine".to_string(),
        dest: bin_dest.clone(),
        mode: 0o755,
    }];

    let mut commands = vec![
        format!("mkdir -p {dir}/bin {engine_dir}"),
        format!("chmod 0755 {bin_dest}"),
    ];

    // 1. User-space or root GPU Vulkan stack when an AMD/Intel GPU is present without a Vulkan loader.
    if probe.needs_userspace_vulkan() {
        let lib_dir = userspace_vk_lib_dir(&dir, probe.pkg_manager, &probe.arch);
        match probe.pkg_manager {
            PackageManager::Dnf => {
                commands.push(format!("mkdir -p {vk}/rpms"));
                commands.push(format!(
                    "dnf download --disablerepo='*' --enablerepo=baseos --enablerepo=appstream --destdir {vk}/rpms vulkan-loader mesa-vulkan-drivers llvm-libs libdisplay-info"
                ));
                commands.push(format!(
                    "for r in {vk}/rpms/*.rpm; do (cd {vk} && rpm2cpio $r | cpio -idm --quiet); done"
                ));
                commands.push(format!(
                    "test -z \"$(LD_LIBRARY_PATH={lib_dir} ldd {lib_dir}/libvulkan_radeon.so | grep 'not found')\""
                ));
                commands.push(format!(
                    "sed 's|\"library_path\": *\"[^\"]*\"|\"library_path\": \"{lib_dir}/libvulkan_radeon.so\"|' {vk}/usr/share/vulkan/icd.d/radeon_icd.x86_64.json > {vk}/radeon_icd.json"
                ));
            }
            PackageManager::Apt => {
                commands.push(format!("mkdir -p {vk}/debs"));
                commands.push(format!(
                    "(cd {vk}/debs && apt-get download libvulkan1 mesa-vulkan-drivers)"
                ));
                commands.push(format!(
                    "for d in {vk}/debs/*.deb; do dpkg-deb -x \"$d\" {vk}; done"
                ));
                commands.push(format!(
                    "test -z \"$(LD_LIBRARY_PATH={lib_dir} ldd {lib_dir}/libvulkan_radeon.so | grep 'not found')\""
                ));
                commands.push(format!(
                    "sed 's|\"library_path\": *\"[^\"]*\"|\"library_path\": \"{lib_dir}/libvulkan_radeon.so\"|' {vk}/usr/share/vulkan/icd.d/radeon_icd.x86_64.json > {vk}/radeon_icd.json"
                ));
            }
            _ => {}
        }
    } else if probe.needs_root_vulkan() {
        match probe.pkg_manager {
            PackageManager::Dnf => {
                commands.push("sudo dnf install vulkan-loader mesa-vulkan-drivers".to_string());
            }
            PackageManager::Apt => {
                commands.push("sudo apt-get install libvulkan1 mesa-vulkan-drivers".to_string());
            }
            PackageManager::Pacman => {
                commands.push(
                    "sudo pacman -S --noconfirm vulkan-icd-loader vulkan-radeon".to_string(),
                );
            }
            PackageManager::Zypper => {
                commands.push(
                    "sudo zypper install -y libvulkan1 Mesa-libVulkan-devel".to_string(),
                );
            }
            PackageManager::Unknown => {}
        }
    }

    // 2. User-space OpenMP runtime (`libgomp.so.1`) when missing on minimal images (e.g. Ubuntu 24.04 Docker).
    if probe.needs_userspace_libgomp() {
        match probe.pkg_manager {
            PackageManager::Apt => {
                commands.push(format!("mkdir -p {vk}/debs"));
                commands.push(format!("(cd {vk}/debs && apt-get download libgomp1)"));
                commands.push(format!(
                    "for d in {vk}/debs/*.deb; do dpkg-deb -x \"$d\" {vk}; done"
                ));
            }
            PackageManager::Dnf => {
                commands.push(format!("mkdir -p {vk}/rpms"));
                commands.push(format!(
                    "dnf download --disablerepo='*' --enablerepo=baseos --enablerepo=appstream --destdir {vk}/rpms libgomp"
                ));
                commands.push(format!(
                    "for r in {vk}/rpms/*.rpm; do (cd {vk} && rpm2cpio $r | cpio -idm --quiet); done"
                ));
            }
            _ => {}
        }
    }

    // 3. Configure runtime backend before running `runtime download`.
    let backend = probe.recommended_backend();
    commands.push(format!(
        "printf '%s\\n' '{{\"runtime\": \"{backend}\"}}' > {engine_dir}/settings.json"
    ));

    // 4. Download prebuilt llama-server runtime on the node.
    commands.push(format!(
        "{bin_dest} --engine-dir {engine_dir} runtime download"
    ));

    // 5. Generate 32-byte random hex token directly on the node with mode 0600.
    commands.push(format!(
        "umask 077; head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > {dir}/agent-token"
    ));

    // 6. Start the agent.
    let start_plan = plan_start_agent(install_dir, listen_host, agent_port, probe);
    commands.extend(start_plan.commands);

    Ok(Plan {
        commands,
        uploads,
        edits: Vec::new(),
    })
}

/// Build the plan to start the remote `mn-engine agent` process.
///
/// Uses `systemd-run --user --unit mn-node-agent --property=Restart=on-failure`
/// when a user systemd session is available, or `setsid nohup … &` with a PID file
/// at `<install_dir>/agent.pid` otherwise.
pub fn plan_start_agent(
    install_dir: &str,
    listen_host: &str,
    agent_port: u16,
    probe: &NodeProbe,
) -> Plan {
    let dir = expand_install_dir(install_dir, probe.home_dir.as_deref());
    let vk = format!("{dir}/vk");
    let bin = format!("{dir}/bin/mn-engine");
    let engine_dir = format!("{dir}/engine");
    let token_file = format!("{dir}/agent-token");
    let host = if listen_host.trim().is_empty() {
        "127.0.0.1"
    } else {
        listen_host.trim()
    };
    let listen = format!("{host}:{agent_port}");

    let need_vk = probe.needs_userspace_vulkan();
    let need_gomp = probe.needs_userspace_libgomp();
    let lib_dir = userspace_vk_lib_dir(&dir, probe.pkg_manager, &probe.arch);

    let cmd = if probe.systemd_user {
        let mut parts = vec![
            "systemd-run".to_string(),
            "--user".to_string(),
            "--unit".to_string(),
            "mn-node-agent".to_string(),
            "--property=Restart=on-failure".to_string(),
        ];
        if need_vk || need_gomp {
            parts.push(format!("--setenv=LD_LIBRARY_PATH={lib_dir}"));
        }
        if need_vk {
            parts.push(format!("--setenv=VK_ICD_FILENAMES={vk}/radeon_icd.json"));
        }
        parts.extend([
            bin,
            "--engine-dir".to_string(),
            engine_dir,
            "agent".to_string(),
            "--listen".to_string(),
            listen,
            "--token-file".to_string(),
            token_file,
        ]);
        parts.join(" ")
    } else {
        let mut env_prefix = Vec::new();
        if need_vk || need_gomp {
            env_prefix.push(format!("LD_LIBRARY_PATH={lib_dir}"));
        }
        if need_vk {
            env_prefix.push(format!("VK_ICD_FILENAMES={vk}/radeon_icd.json"));
        }
        let env_str = if env_prefix.is_empty() {
            String::new()
        } else {
            format!("env {} ", env_prefix.join(" "))
        };
        format!(
            "setsid nohup {env_str}{bin} --engine-dir {engine_dir} agent --listen {listen} --token-file {token_file} > {dir}/agent.log 2>&1 < /dev/null & echo $! > {dir}/agent.pid"
        )
    };

    Plan {
        commands: vec![cmd],
        uploads: Vec::new(),
        edits: Vec::new(),
    }
}

/// Build the plan to stop the running node agent on the remote host.
pub fn plan_stop(install_dir: &str, systemd_user: bool) -> Plan {
    let dir = install_dir.trim().trim_end_matches('/');
    let mut commands = Vec::new();
    if systemd_user {
        commands.push("systemctl --user stop mn-node-agent 2>/dev/null || true".to_string());
        commands
            .push("systemctl --user reset-failed mn-node-agent 2>/dev/null || true".to_string());
    }
    commands.push(format!(
        "if [ -f {dir}/agent.pid ]; then kill $(cat {dir}/agent.pid) 2>/dev/null || true; rm -f {dir}/agent.pid; fi"
    ));
    Plan {
        commands,
        uploads: Vec::new(),
        edits: Vec::new(),
    }
}

/// Build the plan to stop the agent (and WireGuard when active) and remove `<install_dir>` completely.
pub fn plan_uninstall(install_dir: &str, systemd_user: bool, wg_active: bool) -> Plan {
    let dir = install_dir.trim().trim_end_matches('/');
    let mut commands = plan_stop(dir, systemd_user).commands;
    // Spawn-gate workers (SPAWN.md) would otherwise run on until their lease ends.
    commands.push(format!(
        "if [ -x {dir}/bin/mn-engine ] && [ -f {dir}/gate.json ]; then {dir}/bin/mn-engine gate-admin stop-all || true; fi"
    ));
    if wg_active {
        commands.extend(plan_wg_down().commands);
    }
    commands.push(format!("rm -rf {dir}"));
    Plan {
        commands,
        uploads: Vec::new(),
        edits: Vec::new(),
    }
}

/// Build the privileged plan to install `wireguard-tools` (if missing), install
/// `/etc/wireguard/mnwg0.conf` (mode 0600), and bring up `mnwg0` on the node (ADR 0025 §4).
pub fn plan_wg_up(install_dir: &str, probe: &NodeProbe) -> Result<Plan> {
    if !probe.passwordless_sudo {
        return Err(ClusterError::Invalid(
            "WireGuard VPN requires passwordless sudo on the node".into(),
        ));
    }
    let dir = expand_install_dir(install_dir, probe.home_dir.as_deref());
    let staged_conf = format!("{dir}/mnwg0.conf");

    let mut commands = Vec::new();
    if !probe.wireguard_tools {
        let install_cmd = match probe.pkg_manager {
            PackageManager::Apt => "sudo apt-get update && sudo apt-get install -y wireguard-tools",
            PackageManager::Dnf => "sudo dnf install wireguard-tools",
            PackageManager::Pacman => "sudo pacman -S --noconfirm wireguard-tools",
            PackageManager::Zypper => "sudo zypper install -y wireguard-tools",
            PackageManager::Unknown => {
                return Err(ClusterError::Invalid(
                    "wireguard-tools is not installed and no supported package manager (apt, dnf, pacman, zypper) was found".into(),
                ));
            }
        };
        commands.push(install_cmd.to_string());
    }

    commands.push("sudo install -d -m 0700 /etc/wireguard".to_string());
    commands.push(format!(
        "sudo install -m 0600 {staged_conf} /etc/wireguard/mnwg0.conf && rm -f {staged_conf}"
    ));
    commands.push("sudo wg-quick down mnwg0 2>/dev/null || true".to_string());
    commands.push("sudo wg-quick up mnwg0".to_string());

    let uploads = vec![Upload {
        source: "mnwg0.conf".to_string(),
        dest: staged_conf,
        mode: 0o600,
    }];

    Ok(Plan {
        commands,
        uploads,
        edits: Vec::new(),
    })
}

/// Build the privileged plan to tear down `mnwg0` and remove `/etc/wireguard/mnwg0.conf` on the node.
pub fn plan_wg_down() -> Plan {
    Plan {
        commands: vec![
            "sudo wg-quick down mnwg0 2>/dev/null || true".to_string(),
            "sudo rm -f /etc/wireguard/mnwg0.conf".to_string(),
        ],
        uploads: Vec::new(),
        edits: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{GpuVendor, ProbeRawOutputs, ProbedGpu};

    fn base_probe() -> NodeProbe {
        let raw = ProbeRawOutputs {
            uname: "Linux x86_64".into(),
            ldd: "ldd (GNU libc) 2.39".into(),
            nproc: "16".into(),
            meminfo: "MemTotal: 32768000 kB\nMemAvailable: 28000000 kB\n".into(),
            df: "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100000000 20000000 80000000 20% /home/alice\n".into(),
            vulkan: "/usr/lib64/libvulkan.so.1".into(),
            libgomp: "yes".into(),
            sudo: "yes".into(),
            systemd_user: "yes".into(),
            wg: "no".into(),
            pkg_mgr: "dnf".into(),
            apt_lists: "yes".into(),
            home: "/home/alice".into(),
            ..Default::default()
        };
        NodeProbe::from_outputs_for_arch(&raw, "x86_64")
    }

    #[test]
    fn rocky_amd_rx580_no_sudo_builds_userspace_vulkan_plan_and_systemd_env() {
        let mut probe = base_probe();
        probe.vulkan_loader = false;
        probe.passwordless_sudo = false;
        probe.pkg_manager = PackageManager::Dnf;
        probe.gpus = vec![ProbedGpu {
            name: "AMD Radeon RX 580".into(),
            vendor: GpuVendor::Amd,
            vram_total_bytes: 8 * 1024 * 1024 * 1024,
            vram_free_bytes: 8 * 1024 * 1024 * 1024,
            driver_version: None,
        }];

        let plan = plan_install_for_arch(
            "~/.local/share/makers-notebook-node",
            39290,
            "127.0.0.1",
            &probe,
            "x86_64",
        )
        .unwrap();

        let dir = "/home/alice/.local/share/makers-notebook-node";
        let vk = format!("{dir}/vk");
        assert_eq!(plan.uploads.len(), 1);
        assert_eq!(plan.uploads[0].dest, format!("{dir}/bin/mn-engine"));
        assert_eq!(plan.uploads[0].mode, 0o755);

        let joined = plan.commands.join("\n");
        // 1. DNF download with restricted repos and NO -y
        assert!(joined.contains(&format!(
            "dnf download --disablerepo='*' --enablerepo=baseos --enablerepo=appstream --destdir {vk}/rpms vulkan-loader mesa-vulkan-drivers llvm-libs libdisplay-info"
        )));
        assert!(!joined.contains("dnf download -y"));
        // 2. rpm2cpio extraction
        assert!(joined.contains(&format!(
            "for r in {vk}/rpms/*.rpm; do (cd {vk} && rpm2cpio $r | cpio -idm --quiet); done"
        )));
        // 3. ldd check
        assert!(joined.contains(&format!(
            "LD_LIBRARY_PATH={vk}/usr/lib64 ldd {vk}/usr/lib64/libvulkan_radeon.so | grep 'not found'"
        )));
        // 4. radeon_icd.json rewrite
        assert!(joined.contains(&format!("{vk}/radeon_icd.json")));
        // 5. settings.json {"runtime": "vulkan"} before runtime download
        assert!(joined.contains(r#"{"runtime": "vulkan"}"#));
        // 6. token generation on node
        assert!(joined.contains(&format!(
            "umask 077; head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > {dir}/agent-token"
        )));
        // 7. systemd-run with LD_LIBRARY_PATH and VK_ICD_FILENAMES
        let expected_start = format!(
            "systemd-run --user --unit mn-node-agent --property=Restart=on-failure --setenv=LD_LIBRARY_PATH={vk}/usr/lib64 --setenv=VK_ICD_FILENAMES={vk}/radeon_icd.json {dir}/bin/mn-engine --engine-dir {dir}/engine agent --listen 127.0.0.1:39290 --token-file {dir}/agent-token"
        );
        assert_eq!(plan.commands.last().unwrap(), &expected_start);
    }

    #[test]
    fn amd_gpu_with_sudo_uses_system_package_manager_instead_of_userspace_vk() {
        let mut probe = base_probe();
        probe.vulkan_loader = false;
        probe.passwordless_sudo = true;
        probe.pkg_manager = PackageManager::Dnf;
        probe.gpus = vec![ProbedGpu {
            name: "AMD Radeon RX 580".into(),
            vendor: GpuVendor::Amd,
            vram_total_bytes: 8 * 1024 * 1024 * 1024,
            vram_free_bytes: 8 * 1024 * 1024 * 1024,
            driver_version: None,
        }];

        let plan = plan_install_for_arch("/opt/mn-node", 39290, "127.0.0.1", &probe, "x86_64").unwrap();
        assert!(plan
            .commands
            .iter()
            .any(|c| c == "sudo dnf install vulkan-loader mesa-vulkan-drivers"));

        probe.pkg_manager = PackageManager::Apt;
        let apt_plan =
            plan_install_for_arch("/opt/mn-node", 39290, "127.0.0.1", &probe, "x86_64").unwrap();
        assert!(apt_plan
            .commands
            .iter()
            .any(|c| c == "sudo apt-get install libvulkan1 mesa-vulkan-drivers"));
    }

    #[test]
    fn ubuntu_docker_missing_libgomp_fetches_libgomp1_without_root_and_uses_setsid_nohup() {
        let mut probe = base_probe();
        probe.pkg_manager = PackageManager::Apt;
        probe.vulkan_loader = false;
        probe.libgomp = false;
        probe.passwordless_sudo = false;
        probe.systemd_user = false;
        probe.apt_lists_populated = true;

        let plan =
            plan_install_for_arch("/root/.mn-node", 39290, "127.0.0.1", &probe, "x86_64").unwrap();
        let joined = plan.commands.join("\n");
        assert!(joined.contains("apt-get download libgomp1"));
        assert!(joined.contains("dpkg-deb -x"));
        assert!(joined.contains(r#"{"runtime": "cpu"}"#));
        let last = plan.commands.last().unwrap();
        assert!(last.starts_with("setsid nohup env LD_LIBRARY_PATH=/root/.mn-node/vk/usr/lib/x86_64-linux-gnu "));
        assert!(last.contains("echo $! > /root/.mn-node/agent.pid"));

        // If /var/lib/apt/lists is empty and no sudo, report that root is needed.
        probe.apt_lists_populated = false;
        let err = plan_install_for_arch("/root/.mn-node", 39290, "127.0.0.1", &probe, "x86_64")
            .unwrap_err()
            .to_string();
        assert!(err.contains("root is needed"));
        assert!(err.contains("/var/lib/apt/lists"));
    }

    #[test]
    fn wireguard_and_uninstall_plans_select_package_manager() {
        let mut probe = base_probe();
        probe.wireguard_tools = false;
        probe.pkg_manager = PackageManager::Apt;

        let wg_up = plan_wg_up("~/.local/share/makers-notebook-node", &probe).unwrap();
        assert_eq!(wg_up.uploads.len(), 1);
        assert_eq!(wg_up.uploads[0].source, "mnwg0.conf");
        assert_eq!(wg_up.uploads[0].mode, 0o600);
        assert!(wg_up.commands[0].contains("sudo apt-get"));
        assert!(wg_up.commands.iter().any(|c| c == "sudo wg-quick up mnwg0"));

        let wg_down = plan_wg_down();
        assert!(wg_down.commands[0].contains("wg-quick down mnwg0"));

        let uninst = plan_uninstall("/home/alice/.local/share/makers-notebook-node", true, true);
        assert!(uninst
            .commands
            .iter()
            .any(|c| c.contains("systemctl --user stop mn-node-agent")));
        assert!(uninst
            .commands
            .iter()
            .any(|c| c.contains("wg-quick down mnwg0")));
        assert_eq!(
            uninst.commands.last().unwrap(),
            "rm -rf /home/alice/.local/share/makers-notebook-node"
        );
    }
}
