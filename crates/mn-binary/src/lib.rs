//! Compiled binary inspector (§3.9.3): ELF32/ELF64 sections, symbols and a
//! flash/RAM summary, Intel HEX segments, raw `.bin` sizes, and disassembly
//! through the matching `objdump` (found on PATH or in Arduino's tool folders).
//! The parser is in-house and read-only; it never executes the binary.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum BinError {
    #[error("{0}")]
    Format(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

type Result<T> = std::result::Result<T, BinError>;

fn bad<T>(m: impl Into<String>) -> Result<T> {
    Err(BinError::Format(m.into()))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Section {
    pub name: String,
    pub addr: u64,
    pub size: u64,
    /// text | rodata | data | bss | other (not loaded)
    pub class: String,
    pub flags: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Symbol {
    pub name: String,
    pub addr: u64,
    pub size: u64,
    /// func | object
    pub kind: String,
    pub section: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    /// Bytes stored in flash: code, read-only data and the initial values of `.data`.
    pub flash: u64,
    /// Bytes of RAM used statically: `.data` + `.bss`.
    pub ram: u64,
    pub text: u64,
    pub rodata: u64,
    pub data: u64,
    pub bss: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Elf {
    pub class: u8,
    pub little_endian: bool,
    pub machine: String,
    pub machine_id: u16,
    pub entry: u64,
    pub sections: Vec<Section>,
    pub symbols: Vec<Symbol>,
    pub summary: Summary,
}

struct R<'a> {
    b: &'a [u8],
    le: bool,
}

impl R<'_> {
    fn get(&self, o: usize, n: usize) -> Result<&[u8]> {
        self.b.get(o..o.checked_add(n).ok_or_else(|| BinError::Format("offset overflow".into()))?).ok_or_else(|| BinError::Format("truncated ELF".into()))
    }
    fn u16(&self, o: usize) -> Result<u16> {
        let s: [u8; 2] = self.get(o, 2)?.try_into().expect("2");
        Ok(if self.le { u16::from_le_bytes(s) } else { u16::from_be_bytes(s) })
    }
    fn u32(&self, o: usize) -> Result<u32> {
        let s: [u8; 4] = self.get(o, 4)?.try_into().expect("4");
        Ok(if self.le { u32::from_le_bytes(s) } else { u32::from_be_bytes(s) })
    }
    fn u64(&self, o: usize) -> Result<u64> {
        let s: [u8; 8] = self.get(o, 8)?.try_into().expect("8");
        Ok(if self.le { u64::from_le_bytes(s) } else { u64::from_be_bytes(s) })
    }
    fn addr(&self, o: usize, is64: bool) -> Result<u64> {
        if is64 { self.u64(o) } else { self.u32(o).map(u64::from) }
    }
    fn cstr(&self, o: usize) -> String {
        let s = self.b.get(o..).unwrap_or(&[]);
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len()).min(4096);
        String::from_utf8_lossy(&s[..end]).into_owned()
    }
}

pub fn machine_name(id: u16) -> &'static str {
    match id {
        3 => "x86",
        8 => "MIPS",
        20 => "PowerPC",
        40 => "ARM",
        62 => "x86-64",
        83 => "AVR",
        94 => "Xtensa",
        183 => "AArch64",
        243 => "RISC-V",
        _ => "unknown",
    }
}

const SHT_PROGBITS: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_NOBITS: u32 = 8;
const SHF_WRITE: u64 = 1;
const SHF_ALLOC: u64 = 2;
const SHF_EXEC: u64 = 4;

struct Sh {
    name: u32,
    kind: u32,
    flags: u64,
    addr: u64,
    off: u64,
    size: u64,
    link: u32,
    entsize: u64,
}

/// An offset that must point inside the file (found by fuzzing: unchecked
/// `offset + index * size` overflowed on hostile section headers).
fn within(b: &[u8], o: Option<usize>) -> Result<usize> {
    match o {
        Some(o) if o <= b.len() => Ok(o),
        _ => bad("ELF offset outside the file"),
    }
}

pub fn is_elf(b: &[u8]) -> bool {
    b.starts_with(b"\x7fELF")
}

pub fn parse_elf(b: &[u8]) -> Result<Elf> {
    if !is_elf(b) || b.len() < 52 {
        return bad("not an ELF file");
    }
    let class = b[4];
    let is64 = match class {
        1 => false,
        2 => true,
        _ => return bad("unknown ELF class"),
    };
    let r = R { b, le: b[5] != 2 };
    let machine_id = r.u16(18)?;
    let entry = r.addr(24, is64)?;
    let (shoff, shentsize, shnum, shstrndx) = if is64 {
        (r.u64(0x28)?, r.u16(0x3A)?, r.u16(0x3C)?, r.u16(0x3E)?)
    } else {
        (r.u32(0x20)? as u64, r.u16(0x2E)?, r.u16(0x30)?, r.u16(0x32)?)
    };
    if shnum as usize > 10_000 {
        return bad("too many sections");
    }
    let mut shs = Vec::new();
    for i in 0..shnum as usize {
        // File-controlled offsets: checked, and bounded by the file so the
        // field reads below (o + 56 at most) cannot overflow either.
        let o = within(b, (shoff as usize).checked_add(i * shentsize as usize))?;
        let sh = if is64 {
            Sh { name: r.u32(o)?, kind: r.u32(o + 4)?, flags: r.u64(o + 8)?, addr: r.u64(o + 16)?, off: r.u64(o + 24)?, size: r.u64(o + 32)?, link: r.u32(o + 40)?, entsize: r.u64(o + 56)? }
        } else {
            Sh { name: r.u32(o)?, kind: r.u32(o + 4)?, flags: r.u32(o + 8)? as u64, addr: r.u32(o + 12)? as u64, off: r.u32(o + 16)? as u64, size: r.u32(o + 20)? as u64, link: r.u32(o + 24)?, entsize: r.u32(o + 36)? as u64 }
        };
        shs.push(sh);
    }
    let strtab_off = shs.get(shstrndx as usize).map(|s| s.off as usize).unwrap_or(0);
    let mut sections = Vec::new();
    let mut summary = Summary { flash: 0, ram: 0, text: 0, rodata: 0, data: 0, bss: 0 };
    for sh in &shs {
        let name = r.cstr(strtab_off.saturating_add(sh.name as usize));
        let alloc = sh.flags & SHF_ALLOC != 0;
        let class = if !alloc || sh.size == 0 {
            "other"
        } else if sh.kind == SHT_NOBITS {
            "bss"
        } else if sh.flags & SHF_EXEC != 0 {
            "text"
        } else if sh.flags & SHF_WRITE != 0 {
            "data"
        } else {
            "rodata"
        };
        match class {
            "text" => summary.text = summary.text.saturating_add(sh.size),
            "rodata" => summary.rodata = summary.rodata.saturating_add(sh.size),
            "data" => summary.data = summary.data.saturating_add(sh.size),
            "bss" => summary.bss = summary.bss.saturating_add(sh.size),
            _ => {}
        }
        let flags = [(SHF_WRITE, 'W'), (SHF_ALLOC, 'A'), (SHF_EXEC, 'X')].iter().filter(|(f, _)| sh.flags & f != 0).map(|(_, c)| *c).collect();
        if !name.is_empty() {
            sections.push(Section { name, addr: sh.addr, size: sh.size, class: class.into(), flags });
        }
    }
    summary.flash = summary.text.saturating_add(summary.rodata).saturating_add(summary.data);
    summary.ram = summary.data.saturating_add(summary.bss);
    // Symbols from .symtab (stripped binaries have none).
    let mut symbols = Vec::new();
    for sh in shs.iter().filter(|s| s.kind == SHT_SYMTAB) {
        let Some(strs) = shs.get(sh.link as usize) else { continue };
        let ent = if sh.entsize > 0 { sh.entsize as usize } else if is64 { 24 } else { 16 };
        let n = (sh.size as usize / ent).min(500_000);
        for i in 0..n {
            let o = within(b, (sh.off as usize).checked_add(i.saturating_mul(ent)))?;
            let (name, info, shndx, value, size) = if is64 {
                (r.u32(o)?, r.get(o + 4, 1)?[0], r.u16(o + 6)?, r.u64(o + 8)?, r.u64(o + 16)?)
            } else {
                (r.u32(o)?, r.get(o + 12, 1)?[0], r.u16(o + 14)?, r.u32(o + 4)? as u64, r.u32(o + 8)? as u64)
            };
            let kind = match info & 0xF {
                1 => "object",
                2 => "func",
                _ => continue,
            };
            if size == 0 {
                continue;
            }
            let section = shs.get(shndx as usize).map(|s| r.cstr(strtab_off.saturating_add(s.name as usize))).unwrap_or_default();
            symbols.push(Symbol { name: r.cstr((strs.off as usize).saturating_add(name as usize)), addr: value, size, kind: kind.into(), section });
        }
    }
    symbols.sort_by(|a, b| b.size.cmp(&a.size).then(a.name.cmp(&b.name)));
    let _ = SHT_PROGBITS;
    Ok(Elf { class, little_endian: r.le, machine: machine_name(machine_id).into(), machine_id, entry, sections, symbols, summary })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HexInfo {
    /// (start address, length) of each contiguous run.
    pub segments: Vec<(u64, u64)>,
    pub bytes: u64,
    pub entry: Option<u64>,
}

/// Intel HEX: data, EOF, extended segment/linear address and start records; checksums verified.
pub fn parse_ihex(text: &str) -> Result<HexInfo> {
    let mut base: u64 = 0;
    let mut runs: Vec<(u64, u64)> = Vec::new();
    let mut entry = None;
    let mut eof = false;
    for (n, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let hex = l.strip_prefix(':').ok_or_else(|| BinError::Format(format!("line {}: missing ':'", n + 1)))?;
        // ASCII only: slicing by byte pairs below would split a multi-byte
        // character (found by fuzzing).
        if !hex.is_ascii() || hex.len() < 10 || hex.len() % 2 != 0 {
            return bad(format!("line {}: bad record length", n + 1));
        }
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect::<std::result::Result<_, _>>().map_err(|_| BinError::Format(format!("line {}: not hex", n + 1)))?;
        if bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return bad(format!("line {}: checksum mismatch", n + 1));
        }
        let len = bytes[0] as usize;
        if bytes.len() != len + 5 {
            return bad(format!("line {}: length field does not match", n + 1));
        }
        let addr = u16::from_be_bytes([bytes[1], bytes[2]]) as u64;
        let data = &bytes[4..4 + len];
        match bytes[3] {
            0 => {
                let start = base + addr;
                match runs.last_mut() {
                    Some((s, l)) if *s + *l == start => *l += len as u64,
                    _ => runs.push((start, len as u64)),
                }
            }
            1 => {
                eof = true;
                break;
            }
            2 if len == 2 => base = (u16::from_be_bytes([data[0], data[1]]) as u64) << 4,
            4 if len == 2 => base = (u16::from_be_bytes([data[0], data[1]]) as u64) << 16,
            3 if len == 4 => entry = Some(((u16::from_be_bytes([data[0], data[1]]) as u64) << 4) + u16::from_be_bytes([data[2], data[3]]) as u64),
            5 if len == 4 => entry = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as u64),
            t => return bad(format!("line {}: unknown record type {t}", n + 1)),
        }
    }
    if !eof {
        return bad("no end-of-file record");
    }
    let bytes = runs.iter().map(|r| r.1).sum();
    Ok(HexInfo { segments: runs, bytes, entry })
}

/// `objdump` binaries for an ELF machine, most specific first.
pub fn objdump_names(machine_id: u16) -> Vec<&'static str> {
    let mut v: Vec<&str> = match machine_id {
        83 => vec!["avr-objdump"],
        40 => vec!["arm-none-eabi-objdump", "arm-linux-gnueabihf-objdump"],
        94 => vec!["xtensa-esp32-elf-objdump", "xtensa-esp32s3-elf-objdump", "xtensa-esp-elf-objdump", "xtensa-lx106-elf-objdump"],
        243 => vec!["riscv32-esp-elf-objdump", "riscv64-unknown-elf-objdump", "riscv-none-elf-objdump", "riscv64-linux-gnu-objdump"],
        183 => vec!["aarch64-linux-gnu-objdump"],
        _ => vec![],
    };
    v.extend(["llvm-objdump", "objdump"]);
    v
}

/// Look on PATH, then under Arduino's package tool folders (`~/.arduino15/packages/*/tools/*/*/bin`).
pub fn find_objdump(machine_id: u16, arduino_dir: Option<&Path>) -> Option<PathBuf> {
    let names = objdump_names(machine_id);
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let ad = arduino_dir.map(Path::to_path_buf).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".arduino15")));
    let mut tool_dirs = Vec::new();
    if let Some(pk) = ad.map(|a| a.join("packages")) {
        for vendor in std::fs::read_dir(pk).into_iter().flatten().flatten() {
            for tool in std::fs::read_dir(vendor.path().join("tools")).into_iter().flatten().flatten() {
                for ver in std::fs::read_dir(tool.path()).into_iter().flatten().flatten() {
                    tool_dirs.push(ver.path().join("bin"));
                }
            }
        }
    }
    // Arch-specific names: Arduino tools first (they match the board), then PATH.
    for n in &names[..names.len() - 2] {
        for d in tool_dirs.iter().chain(dirs.iter()) {
            let p = d.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    dirs.retain(|d| d.is_dir());
    names[names.len() - 2..].iter().find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

/// Disassemble (`objdump -d -C`), optionally only `[start, stop)` (a
/// symbol's address range; works with old binutils that lack
/// `--disassemble=<symbol>`). Output is capped at `max_bytes`.
pub fn disassemble(objdump: &Path, elf: &Path, range: Option<(u64, u64)>, max_bytes: usize) -> Result<String> {
    let mut cmd = std::process::Command::new(objdump);
    cmd.args(["-d", "-C", "--no-show-raw-insn"]);
    if let Some((a, b)) = range {
        cmd.arg(format!("--start-address=0x{a:x}")).arg(format!("--stop-address=0x{b:x}"));
    }
    let out = cmd.arg(elf).output()?;
    if !out.status.success() {
        return bad(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("objdump failed").to_string());
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if text.len() > max_bytes {
        let mut cut = max_bytes;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n… (truncated; pick a symbol to see one function)\n");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny ELF with a C compiler if one is available, else skip.
    fn compiled() -> Option<(tempfile::TempDir, PathBuf)> {
        let d = tempfile::tempdir().ok()?;
        let src = d.path().join("t.c");
        std::fs::write(&src, "int big_table[256] = {1};\nint zeros[100];\nconst char msg[] = \"hello\";\nint add(int a, int b) { return a + b + big_table[a] + zeros[b] + msg[0]; }\n").ok()?;
        let out = d.path().join("t.o");
        let ok = ["cc", "gcc", "clang"].iter().any(|c| std::process::Command::new(c).args(["-c", "-O1", "-o"]).arg(&out).arg(&src).status().is_ok_and(|s| s.success()));
        ok.then_some((d, out))
    }

    #[test]
    fn parses_a_real_object_file() {
        let Some((_d, obj)) = compiled() else {
            eprintln!("no C compiler; skipped");
            return;
        };
        let e = parse_elf(&std::fs::read(&obj).unwrap()).unwrap();
        assert!(e.sections.iter().any(|s| s.name == ".text" && s.class == "text"));
        let bt = e.symbols.iter().find(|s| s.name == "big_table").expect("big_table");
        assert_eq!((bt.size, bt.kind.as_str()), (1024, "object"));
        assert!(e.symbols.iter().any(|s| s.name == "add" && s.kind == "func"));
        assert_eq!(e.symbols[0].name, "big_table", "largest first");
        assert!(e.summary.data >= 1024 && e.summary.bss >= 400 && e.summary.ram == e.summary.data + e.summary.bss);
        if let Some(od) = find_objdump(e.machine_id, None) {
            let add = e.symbols.iter().find(|s| s.name == "add").unwrap();
            let dis = disassemble(&od, &obj, Some((add.addr, add.addr + add.size)), 100_000).unwrap();
            assert!(dis.contains("<add>"), "{dis}");
        }
    }

    /// Compile a sketch for the Uno and inspect the AVR ELF with avr-objdump.
    #[test]
    #[ignore = "needs arduino-cli with the arduino:avr core"]
    fn avr_elf_from_arduino_cli() {
        let d = tempfile::tempdir().unwrap();
        let sk = d.path().join("blink");
        std::fs::create_dir_all(&sk).unwrap();
        std::fs::write(sk.join("blink.ino"), "void setup(){pinMode(13,OUTPUT);}\nvoid loop(){digitalWrite(13,!digitalRead(13));delay(500);}\n").unwrap();
        let bp = d.path().join("build");
        let st = std::process::Command::new("arduino-cli").args(["compile", "-b", "arduino:avr:uno", "--build-path"]).arg(&bp).arg(&sk).output().unwrap();
        assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));
        let elf = bp.join("blink.ino.elf");
        let e = parse_elf(&std::fs::read(&elf).unwrap()).unwrap();
        assert_eq!((e.machine.as_str(), e.class), ("AVR", 1));
        assert!(e.summary.flash > 500 && e.summary.flash < 32_768, "{:?}", e.summary);
        assert!(e.symbols.iter().any(|s| s.name == "main" && s.kind == "func"), "LTO inlines setup/loop into main");
        let od = find_objdump(e.machine_id, None).expect("avr-objdump from the Arduino tools");
        assert!(od.to_string_lossy().contains("avr-objdump"));
        let m = e.symbols.iter().find(|s| s.name == "main").unwrap();
        assert!(disassemble(&od, &elf, Some((m.addr, m.addr + m.size)), 50_000).unwrap().contains("<main>"));
        let hex = parse_ihex(&std::fs::read_to_string(bp.join("blink.ino.hex")).unwrap()).unwrap();
        assert!(hex.bytes > 500);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_elf(b"hello").is_err());
        let mut fake = b"\x7fELF\x01\x01\x01".to_vec();
        fake.resize(52, 0);
        fake[0x30] = 5; // 5 sections at offset 0: reads past the end
        fake[0x2E] = 40;
        fake[0x20] = 200;
        assert!(parse_elf(&fake).is_err());
        assert_eq!(machine_name(83), "AVR");
    }

    #[test]
    fn intel_hex() {
        let h = ":100000000C9434000C9446000C9446000C9446006A\n:100010000C9446000C9446000C9446000C94460048\n:04000005000000CD2A\n:00000001FF\n";
        let i = parse_ihex(h).unwrap();
        assert_eq!((i.segments.clone(), i.bytes, i.entry), (vec![(0, 32)], 32, Some(0xCD)));
        let ext = ":020000040800F2\n:0400000001020304F2\n:00000001FF\n";
        assert_eq!(parse_ihex(ext).unwrap().segments, vec![(0x0800_0000, 4)]);
        assert!(parse_ihex(":100000000C9434000C9446000C9446000C9446006B\n:00000001FF\n").unwrap_err().to_string().contains("checksum"));
        assert!(parse_ihex(":0400000001020304F2\n").unwrap_err().to_string().contains("end-of-file"));
        assert_eq!(objdump_names(83)[0], "avr-objdump");
    }
}
