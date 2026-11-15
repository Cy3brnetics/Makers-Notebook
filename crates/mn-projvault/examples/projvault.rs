//! projvault create VAULT plain|packed ; projvault archive VAULT SRC NAME
use mn_projvault::*;
use std::path::Path;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a[0].as_str() {
        "create" => {
            let plain = a[2] == "plain";
            let o = VaultOptions { virtual_size: 4 << 30, layout: if plain { Layout::Plain } else { Layout::Packed }, compression: if plain { Compression::None } else { Compression::Zstd { level: 3 } }, dedup: !plain, ..Default::default() };
            Vault::create(Path::new(&a[1]), &o, NewKey::None).unwrap().close().unwrap();
        }
        "archive" => {
            let mut v = Vault::open(Path::new(&a[1]), true).unwrap();
            let r = v.archive(Path::new(&a[2]), &a[3], &ArchiveOptions { drop_rebuildable: true, ..Default::default() }, &mut |_| {}).unwrap();
            println!("{} files, {} bytes in, {} stored", r.files, r.bytes, r.stored);
            v.close().unwrap();
        }
        _ => panic!(),
    }
}
