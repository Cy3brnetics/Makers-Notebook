//! Build `mn-enclaved` as a static Linux binary and embed it, so the app can
//! boot the key VM without shipping a separate file. Set `MN_ENCLAVED_BIN`
//! to use a prebuilt daemon instead.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let dest = out.join("mn-enclaved");
    println!("cargo:rerun-if-env-changed=MN_ENCLAVED_BIN");
    println!("cargo:rerun-if-changed=../mn-enclaved/src");
    println!("cargo:rerun-if-changed=../mn-enclave-proto/src");
    if let Ok(p) = std::env::var("MN_ENCLAVED_BIN") {
        std::fs::copy(p, &dest).expect("copy MN_ENCLAVED_BIN");
        return;
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_os != "linux" || arch != "x86_64" {
        // Only Linux x86_64 hosts boot the key VM; embed an empty placeholder elsewhere.
        std::fs::write(&dest, b"").unwrap();
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../mn-enclaved/Cargo.toml");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let target_dir = out.join("enclaved-target");
    let status = Command::new(cargo)
        .args(["build", "--release", "--target", "x86_64-unknown-linux-gnu", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target_dir)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", "-C target-feature=+crt-static")
        .status()
        .expect("run cargo for mn-enclaved");
    assert!(status.success(), "building mn-enclaved failed");
    std::fs::copy(target_dir.join("x86_64-unknown-linux-gnu/release/mn-enclaved"), &dest).expect("copy mn-enclaved");
}
