//! Decode a saved UV-17Pro-family image: cargo run -p mn-radio --example bf17pro_decode -- img [name-filter]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let img = std::fs::read(&a[0]).unwrap();
    for c in mn_radio::bf17pro::decode(&img, "x").channels {
        if a.get(1).is_none_or(|f| c.name.contains(f.as_str())) {
            println!("{:4} {:12} {:>11.5} {:5} {:>9} {:4} tx {:?} rx {:?} dcs {:?} {} skip={}", c.number, c.name, c.rx_hz as f64 / 1e6, c.duplex, c.offset_hz, c.mode, c.tx_tone, c.rx_tone, (c.tx_dcs, c.rx_dcs), c.power, c.skip);
        }
    }
}
