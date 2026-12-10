import { describe, expect, it } from "vitest";
import { imageSummary, maskInspectEnv, pathStatView } from "./inspect";

const image = {
  Id: "sha256:abcdef0123456789aaaa",
  RepoTags: ["nginx:1.27", "nginx:latest"],
  Created: "2024-05-01T10:00:00.123Z",
  Architecture: "amd64",
  Os: "linux",
  Size: 187_000_000,
  Config: {
    User: "",
    WorkingDir: "/app",
    Entrypoint: ["/docker-entrypoint.sh"],
    Cmd: ["nginx", "-g", "daemon off;"],
    ExposedPorts: { "80/tcp": {}, "443/tcp": {} },
    Env: ["PATH=/usr/bin", "API_TOKEN=hunter2", "NOEQUALS"],
    Volumes: { "/data": {} },
    Labels: { maintainer: "x" },
  },
  RootFS: { Layers: ["sha256:1", "sha256:2", "sha256:3"] },
};

describe("image inspect summary", () => {
  it("lists the useful fields as label/value rows, skipping empty ones", () => {
    const rows = Object.fromEntries(imageSummary(image));
    expect(rows["Tags"]).toBe("nginx:1.27, nginx:latest");
    expect(rows["ID"]).toBe("abcdef012345");
    expect(rows["Platform"]).toBe("linux/amd64");
    expect(rows["Entrypoint"]).toBe("/docker-entrypoint.sh");
    expect(rows["Command"]).toBe('nginx -g "daemon off;"');
    expect(rows["Working dir"]).toBe("/app");
    expect(rows["User"]).toBe("root (not set)");
    expect(rows["Ports"]).toBe("80/tcp, 443/tcp");
    expect(rows["Volumes"]).toBe("/data");
    expect(rows["Layers"]).toBe("3");
    expect(rows["Env"]).toBe("3 variables");
    expect(rows["Labels"]).toBe("1");
    expect(rows["Size"]).toBe("178 MB");
    expect(rows["Created"]).toBe("2024-05-01 10:00:00 UTC");
  });

  it("copes with a sparse or odd inspect result", () => {
    expect(imageSummary({})).toEqual([["User", "root (not set)"]]);
    expect(imageSummary({ Config: null, RepoTags: null, Os: "linux" })).toContainEqual(["Platform", "linux"]);
  });
});

describe("maskInspectEnv", () => {
  it("hides secret-looking env values without changing the original", () => {
    const m = maskInspectEnv(image) as typeof image;
    expect(m.Config.Env).toEqual(["PATH=/usr/bin", "API_TOKEN=••••••", "NOEQUALS"]);
    expect(image.Config.Env[1]).toBe("API_TOKEN=hunter2");
  });
  it("leaves objects without Config.Env alone", () => {
    expect(maskInspectEnv({ a: 1 })).toEqual({ a: 1 });
  });
});

describe("path stat (docker archive HEAD)", () => {
  it("reads files, folders and symlinks from the Go file mode", () => {
    expect(pathStatView({ name: "hostname", size: 13, mode: 0o644, mtime: "2024-05-01T10:00:00Z", linkTarget: "" })).toEqual({ name: "hostname", kind: "file", size: 13, perms: "rw-r--r--", mtime: "2024-05-01T10:00:00Z", link: "" });
    expect(pathStatView({ name: "etc", size: 4096, mode: 2 ** 31 + 0o755 })?.kind).toBe("folder");
    expect(pathStatView({ name: "etc", size: 4096, mode: 2 ** 31 + 0o755 })?.perms).toBe("rwxr-xr-x");
    const l = pathStatView({ name: "sh", size: 4, mode: 2 ** 27 + 0o777, linkTarget: "/bin/busybox" });
    expect(l?.kind).toBe("symlink");
    expect(l?.link).toBe("/bin/busybox");
    expect(pathStatView({ name: "s", size: 0, mode: 2 ** 24 + 0o755 })?.kind).toBe("other");
  });
  it("null means the path does not exist", () => {
    expect(pathStatView(null)).toBeNull();
  });
});
