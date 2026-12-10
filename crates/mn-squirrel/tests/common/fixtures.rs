//! A small, consistent fake world for the hub tests: three containers (two
//! in the compose stack "shop", one old exited one), images (two dangling),
//! volumes and networks, served by [`world_handler`].
#![allow(dead_code)]

use super::*;
use serde_json::{json, Value};

pub fn hex(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

pub const DAY: i64 = 86_400;

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn rfc(secs: i64) -> String {
    mn_squirrel::time::unix_to_rfc3339(secs)
}

pub struct Spec {
    pub id: String,
    pub name: &'static str,
    pub image: &'static str,
    pub image_id: String,
    pub state: &'static str,
    pub status: &'static str,
    pub created: i64,
    pub started: i64,
    pub finished: Option<i64>,
    pub exit_code: i64,
    pub health: Option<&'static str>,
    pub labels: Value,
    pub env: Vec<&'static str>,
    pub user: &'static str,
    pub privileged: bool,
    pub network_mode: &'static str,
    pub restart: &'static str,
    pub readonly: bool,
    pub ports: Vec<(&'static str, u16, u16)>,
    pub mounts: Vec<Value>,
    pub healthcheck: bool,
    pub tty: bool,
}

pub fn specs(compose_dir: &str) -> Vec<Spec> {
    let n = now();
    let shop = |svc: &str| {
        json!({
            "com.docker.compose.project": "shop",
            "com.docker.compose.service": svc,
            "com.docker.compose.project.config_files": format!("{compose_dir}/compose.yaml"),
            "com.docker.compose.project.working_dir": compose_dir,
            "com.docker.compose.oneoff": "False"
        })
    };
    vec![
        Spec {
            id: hex('1'),
            name: "web",
            image: "nginx:1.27",
            image_id: format!("sha256:{}", hex('a')),
            state: "running",
            status: "Up 2 hours (healthy)",
            created: n - 3 * DAY,
            started: n - 7200,
            finished: None,
            exit_code: 0,
            health: Some("healthy"),
            labels: shop("web"),
            env: vec!["PATH=/usr/bin", "API_TOKEN=tok-123", "DB_PASSWORD=hunter2", "MODE=prod"],
            user: "",
            privileged: false,
            network_mode: "shop_default",
            restart: "unless-stopped",
            readonly: false,
            ports: vec![("0.0.0.0", 80, 8080)],
            mounts: vec![],
            healthcheck: true,
            tty: false,
        },
        Spec {
            id: hex('2'),
            name: "db",
            image: "postgres:16",
            image_id: format!("sha256:{}", hex('b')),
            state: "running",
            status: "Up 2 hours",
            created: n - 3 * DAY,
            started: n - 7200,
            finished: None,
            exit_code: 0,
            health: None,
            labels: shop("db"),
            env: vec!["POSTGRES_PASSWORD=secret"],
            user: "postgres",
            privileged: true,
            network_mode: "shop_default",
            restart: "",
            readonly: true,
            ports: vec![("127.0.0.1", 5432, 5432)],
            mounts: vec![
                json!({"Type": "volume", "Name": "shop-data", "Source": "/var/lib/docker/volumes/shop-data/_data", "Destination": "/var/lib/postgresql/data", "RW": true}),
                json!({"Type": "bind", "Source": "/var/run/docker.sock", "Destination": "/var/run/docker.sock", "RW": true}),
            ],
            healthcheck: false,
            tty: false,
        },
        Spec {
            id: hex('3'),
            name: "old",
            image: "busybox:latest",
            image_id: format!("sha256:{}", hex('e')),
            state: "exited",
            status: "Exited (1) 4 weeks ago",
            created: n - 40 * DAY,
            started: n - 31 * DAY,
            finished: Some(n - 30 * DAY),
            exit_code: 1,
            health: None,
            labels: json!({}),
            env: vec![],
            user: "0",
            privileged: false,
            network_mode: "host",
            restart: "no",
            readonly: false,
            ports: vec![],
            mounts: vec![],
            healthcheck: false,
            tty: true,
        },
    ]
}

pub fn list_json(s: &Spec) -> Value {
    json!({
        "Id": s.id,
        "Names": [format!("/{}", s.name)],
        "Image": s.image,
        "ImageID": s.image_id,
        "Command": "run",
        "Created": s.created,
        "Ports": s.ports.iter().map(|(ip, p, h)| json!({"IP": ip, "PrivatePort": p, "PublicPort": h, "Type": "tcp"})).collect::<Vec<_>>(),
        "Labels": s.labels,
        "State": s.state,
        "Status": s.status,
        "Mounts": s.mounts,
        "NetworkSettings": {"Networks": {s.network_mode: {"NetworkID": "n"}}}
    })
}

pub fn inspect_json(s: &Spec) -> Value {
    let bindings: serde_json::Map<String, Value> = s.ports.iter().map(|(ip, p, h)| (format!("{p}/tcp"), json!([{"HostIp": if *ip == "0.0.0.0" { "" } else { ip }, "HostPort": h.to_string()}]))).collect();
    json!({
        "Id": s.id,
        "Name": format!("/{}", s.name),
        "Created": rfc(s.created),
        "Image": s.image_id,
        "RestartCount": 0,
        "State": {
            "Status": s.state,
            "Running": s.state == "running",
            "Paused": false,
            "OOMKilled": false,
            "ExitCode": s.exit_code,
            "StartedAt": rfc(s.started),
            "FinishedAt": s.finished.map(rfc).unwrap_or_else(|| "0001-01-01T00:00:00Z".into()),
            "Health": s.health.map(|h| json!({"Status": h, "FailingStreak": 0, "Log": []}))
        },
        "Config": {
            "Image": s.image,
            "User": s.user,
            "Env": s.env,
            "Tty": s.tty,
            "Labels": s.labels,
            "Healthcheck": if s.healthcheck { json!({"Test": ["CMD", "true"]}) } else { Value::Null },
            "Cmd": ["run"]
        },
        "HostConfig": {
            "Privileged": s.privileged,
            "NetworkMode": s.network_mode,
            "PidMode": "",
            "IpcMode": "private",
            "ReadonlyRootfs": s.readonly,
            "RestartPolicy": {"Name": s.restart, "MaximumRetryCount": 0},
            "PortBindings": bindings,
            "CapAdd": null,
            "SecurityOpt": null
        },
        "Mounts": s.mounts,
        "NetworkSettings": {"Networks": {s.network_mode: {"NetworkID": "n"}}}
    })
}

pub fn images_json() -> Value {
    let n = now();
    json!([
        {"Id": format!("sha256:{}", hex('a')), "RepoTags": ["nginx:1.27"], "RepoDigests": [format!("nginx@sha256:{}", hex('9'))], "Created": n - 10 * DAY, "Size": 190_000_000, "Containers": 1, "Labels": {}},
        {"Id": format!("sha256:{}", hex('b')), "RepoTags": ["postgres:16"], "RepoDigests": [], "Created": n - 400 * DAY, "Size": 420_000_000, "Containers": 1, "Labels": {}},
        {"Id": format!("sha256:{}", hex('d')), "RepoTags": ["<none>:<none>"], "RepoDigests": ["<none>@<none>"], "Created": n - 20 * DAY, "Size": 50_000_000, "Containers": 0, "Labels": null},
        {"Id": format!("sha256:{}", hex('e')), "RepoTags": null, "RepoDigests": [], "Created": n - 50 * DAY, "Size": 4_000_000, "Containers": 1, "Labels": null}
    ])
}

pub fn volumes_json() -> Value {
    json!({"Volumes": [
        {"Name": "shop-data", "Driver": "local", "Mountpoint": "/var/lib/docker/volumes/shop-data/_data", "CreatedAt": rfc(now() - 3 * DAY), "Labels": {"com.docker.compose.project": "shop"}, "Scope": "local"},
        {"Name": "spare", "Driver": "local", "Mountpoint": "/var/lib/docker/volumes/spare/_data", "CreatedAt": rfc(now() - 9 * DAY), "Labels": null, "Scope": "local"}
    ], "Warnings": null})
}

pub fn networks_json() -> Value {
    json!([
        {"Id": hex('7'), "Name": "bridge", "Driver": "bridge", "Scope": "local", "Created": rfc(now() - 99 * DAY), "Internal": false, "Labels": {}, "IPAM": {"Config": [{"Subnet": "172.17.0.0/16"}]}},
        {"Id": hex('8'), "Name": "shop_default", "Driver": "bridge", "Scope": "local", "Created": rfc(now() - 3 * DAY), "Internal": false, "Labels": {"com.docker.compose.project": "shop"}, "IPAM": {"Config": [{"Subnet": "172.20.0.0/16"}]}},
        {"Id": hex('6'), "Name": "stale_net", "Driver": "bridge", "Scope": "local", "Created": rfc(now() - 60 * DAY), "Internal": false, "Labels": {}, "IPAM": {"Config": []}},
        {"Id": hex('5'), "Name": "host", "Driver": "host", "Scope": "local", "Created": rfc(now() - 99 * DAY), "Internal": false, "Labels": {}, "IPAM": {"Config": []}}
    ])
}

pub fn df_json() -> Value {
    json!({
        "LayersSize": 664_000_000,
        "Images": images_json(),
        "Containers": [],
        "Volumes": [
            {"Name": "shop-data", "UsageData": {"Size": 123_456, "RefCount": 1}},
            {"Name": "spare", "UsageData": {"Size": 42, "RefCount": 0}}
        ],
        "BuildCache": [
            {"ID": "bc1abcdefghijklmnopqrstuv", "Type": "regular", "Description": "RUN make", "InUse": false, "Shared": false, "Size": 1_000_000, "LastUsedAt": rfc(now() - 20 * DAY), "UsageCount": 1},
            {"ID": "bc2abcdefghijklmnopqrstuv", "Type": "regular", "Description": "RUN fresh", "InUse": false, "Shared": false, "Size": 2_000, "LastUsedAt": rfc(now() - DAY), "UsageCount": 3}
        ]
    })
}

/// Stats with a known CPU and memory answer: 80 % CPU, 800 bytes used.
pub fn stats_json() -> Value {
    json!({
        "read": rfc(now()),
        "cpu_stats": {"cpu_usage": {"total_usage": 400}, "system_cpu_usage": 2000, "online_cpus": 4},
        "precpu_stats": {"cpu_usage": {"total_usage": 200}, "system_cpu_usage": 1000, "online_cpus": 4},
        "memory_stats": {"usage": 1000, "limit": 4000, "stats": {"inactive_file": 200}},
        "networks": {"eth0": {"rx_bytes": 10, "tx_bytes": 20}, "eth1": {"rx_bytes": 1, "tx_bytes": 2}},
        "blkio_stats": {"io_service_bytes_recursive": [{"op": "read", "value": 300}, {"op": "write", "value": 400}, {"op": "Read", "value": 5}]},
        "pids_stats": {"current": 7}
    })
}

/// A handler for the whole fake world. Mutations answer 204/200 and are
/// recorded; extra routes can be layered on top by the caller.
pub fn world_handler(compose_dir: &str) -> impl Fn(&Req) -> Reply + Send + Sync + 'static {
    let specs = specs(compose_dir);
    move |r: &Req| {
        let route = r.route();
        let parts: Vec<&str> = route.trim_start_matches('/').split('/').collect();
        let find = |key: &str| specs.iter().find(|s| s.id == key || s.name == key || s.id.starts_with(key));
        match (r.method.as_str(), parts.as_slice()) {
            ("GET", ["version"]) => json_ok(version_json("1.57", "1.40")),
            ("GET", ["info"]) => json_ok(json!({"Name": "box", "ServerVersion": "29.10.0", "OperatingSystem": "Arch Linux", "KernelVersion": "7.3", "Architecture": "x86_64", "NCPU": 24, "MemTotal": 33_000_000_000u64, "Containers": 3, "ContainersRunning": 2, "ContainersPaused": 0, "ContainersStopped": 1, "Images": 4, "Driver": "overlay2", "CgroupVersion": "2", "DockerRootDir": "/var/lib/docker", "SecurityOptions": ["name=seccomp,profile=builtin"], "Warnings": []})),
            ("GET", ["containers", "json"]) => {
                let all = r.query("all").as_deref() == Some("1");
                json_ok(Value::Array(specs.iter().filter(|s| all || s.state == "running").map(list_json).collect()))
            }
            ("GET", ["containers", id, "json"]) => match find(id) {
                Some(s) => json_ok(inspect_json(s)),
                None => not_found(&format!("No such container: {id}")),
            },
            ("GET", ["containers", id, "stats"]) => match find(id) {
                Some(_) => json_ok(stats_json()),
                None => not_found("no"),
            },
            ("GET", ["containers", _, "top"]) => json_ok(json!({"Titles": ["UID", "PID", "CMD"], "Processes": [["root", "1", "nginx"]]})),
            ("GET", ["containers", id, "logs"]) => {
                let s = find(id).unwrap();
                if s.tty {
                    Reply::Chunked(200, "application/vnd.docker.raw-stream", vec![b"2024-05-01T10:00:00Z tty line\n".to_vec()])
                } else {
                    Reply::Chunked(
                        200,
                        "application/vnd.docker.multiplexed-stream",
                        vec![mux_frame(1, b"2024-05-01T10:00:00Z GET / 200\n2024-05-01T10:00:01Z GET /x 404\n"), mux_frame(2, b"2024-05-01T10:00:02Z error: boom\n")],
                    )
                }
            }
            ("HEAD", ["containers", _, "archive"]) => {
                let p = r.query("path").unwrap_or_default();
                if p == "/bin/sh" || p == "/bin/ash" {
                    use base64::Engine as _;
                    let stat = base64::engine::general_purpose::STANDARD.encode(br#"{"name":"sh","size":0,"mode":134218239,"mtime":"2024-01-01T00:00:00Z","linkTarget":"/bin/busybox"}"#);
                    Reply::Head(200, vec![("X-Docker-Container-Path-Stat".into(), stat)])
                } else {
                    Reply::Head(404, vec![])
                }
            }
            ("POST", ["containers", _, "exec"]) => Reply::Json(201, json!({"Id": hex('f')})),
            ("POST", ["exec", _, "start"]) => Reply::Hijack,
            ("POST", ["exec", _, "resize"]) => Reply::Json(200, json!({})),
            ("GET", ["exec", _, "json"]) => json_ok(json!({"Running": false, "ExitCode": 0})),
            ("POST", ["containers", _, _]) => Reply::Bytes(204, "text/plain", vec![]),
            ("DELETE", ["containers", _]) => Reply::Bytes(204, "text/plain", vec![]),
            ("GET", ["images", "json"]) => json_ok(images_json()),
            ("GET", ["images", _, "history"]) => json_ok(json!([{"Id": "sha256:x", "Created": now(), "CreatedBy": "/bin/sh -c #(nop) CMD", "Size": 0, "Tags": null, "Comment": ""}])),
            ("GET", ["images", ..]) => json_ok(json!({"Id": format!("sha256:{}", hex('a')), "RepoTags": ["nginx:1.27"], "Created": rfc(now() - 10 * DAY), "Size": 1})),
            ("DELETE", ["images", ..]) => json_ok(json!([{"Untagged": "x"}, {"Deleted": "sha256:x"}])),
            ("GET", ["volumes"]) => json_ok(volumes_json()),
            ("POST", ["volumes", "create"]) => Reply::Json(201, json!({"Name": r.json()["Name"], "Driver": "local", "Mountpoint": "/x", "Labels": r.json()["Labels"], "Scope": "local"})),
            ("DELETE", ["volumes", _]) => Reply::Bytes(204, "text/plain", vec![]),
            ("GET", ["volumes", name]) => {
                if *name == "shop-data" || *name == "spare" {
                    json_ok(json!({"Name": name, "Driver": "local", "Labels": {}}))
                } else {
                    not_found("get: no such volume")
                }
            }
            ("GET", ["networks"]) => json_ok(networks_json()),
            ("POST", ["networks", "create"]) => Reply::Json(201, json!({"Id": hex('4')})),
            ("DELETE", ["networks", _]) => Reply::Bytes(204, "text/plain", vec![]),
            ("GET", ["system", "df"]) => json_ok(df_json()),
            ("POST", ["build", "prune"]) => json_ok(json!({"CachesDeleted": [r.query("filters").unwrap_or_default()], "SpaceReclaimed": 1})),
            _ => not_found(&format!("fake engine has no route {} {route}", r.method)),
        }
    }
}
