//! Read a UV-17Pro-family radio over the cable (read only):
//!   cargo run -p mn-radio --example bf17pro_read -- /dev/ttyUSB0 out.img
use std::time::Duration;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let port = serialport::new(&a[0], mn_radio::bf17pro::BAUD).timeout(Duration::from_millis(50)).open().expect("open port");
    let mut r = mn_radio::bf17pro::Radio::new(port);
    let id = r.hello().expect("hello");
    println!("model {} greeting {} bands {:?} raw {}", id.model, id.greeting, id.bands, id.raw_ident);
    let t = std::time::Instant::now();
    let img = r.read_all(|_| {}).expect("read");
    println!("read {} bytes in {:.1} s", img.len(), t.elapsed().as_secs_f32());
    std::fs::write(&a[1], &img).unwrap();
    let cp = mn_radio::bf17pro::decode(&img, &id.model);
    println!("{} channels", cp.channels.len());
    for c in cp.channels.iter().take(40) {
        println!("{:4} {:12} {:>11.5} {:5} {:>8} {:6} tx {:?} rx {:?} dcs {:?} {:4} skip={}", c.number, c.name, c.rx_hz as f64 / 1e6, c.duplex, c.offset_hz, c.mode, c.tx_tone, c.rx_tone, (c.tx_dcs, c.rx_dcs), c.power, c.skip);
    }
}
