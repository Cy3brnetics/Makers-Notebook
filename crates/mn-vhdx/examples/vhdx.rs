//! Tiny CLI for interoperability checks against qemu-img/qemu-io.
//!   vhdx create PATH SIZE_MIB [BLOCK_MIB]   then writes "mn-vhdx" at 1 MiB + 7
//!   vhdx read PATH OFFSET LEN              prints the bytes as text
//!   vhdx write PATH OFFSET TEXT
use mn_vhdx::{CreateOptions, Vhdx};
use std::path::Path;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let p = Path::new(&a[1]);
    match a[0].as_str() {
        "create" => {
            let mut o = CreateOptions::new(a[2].parse::<u64>().unwrap() << 20);
            if let Some(b) = a.get(3) {
                o.block_size = b.parse::<u32>().unwrap() << 20;
            }
            let mut v = Vhdx::create(p, o).unwrap();
            v.write_at((1 << 20) + 7, b"mn-vhdx").unwrap();
            v.sync().unwrap();
        }
        "read" => {
            let mut v = Vhdx::open(p, false).unwrap();
            let mut b = vec![0u8; a[3].parse().unwrap()];
            v.read_at(a[2].parse().unwrap(), &mut b).unwrap();
            println!("{}", String::from_utf8_lossy(&b));
        }
        "write" => {
            let mut v = Vhdx::open(p, true).unwrap();
            v.write_at(a[2].parse().unwrap(), a[3].as_bytes()).unwrap();
            v.sync().unwrap();
        }
        _ => panic!("unknown command"),
    }
}
