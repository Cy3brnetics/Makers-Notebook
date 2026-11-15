//! Signal generators for tests and the viewer's demo capture: UART, I2C, SPI
//! and CAN waveforms built from bytes, following the bus specifications.

use crate::Capture;

/// Append `n` copies of `mask`.
fn hold(out: &mut Vec<u32>, mask: u32, n: usize) {
    out.extend(std::iter::repeat_n(mask, n));
}

/// 8N1 UART on channel 0 (idle high), `spb` samples per bit.
pub fn uart(bytes: &[u8], spb: usize, parity: Option<bool>) -> Vec<u32> {
    let mut s = Vec::new();
    hold(&mut s, 1, spb * 2);
    for &b in bytes {
        hold(&mut s, 0, spb);
        for i in 0..8 {
            hold(&mut s, (b >> i & 1) as u32, spb);
        }
        if let Some(even) = parity {
            let ones = b.count_ones() % 2 == 1;
            // Even parity: the parity bit makes the total count of ones even.
            hold(&mut s, (if even { ones } else { !ones }) as u32, spb);
        }
        hold(&mut s, 1, spb);
    }
    hold(&mut s, 1, spb * 2);
    s
}

/// I2C on SDA = ch0, SCL = ch1. Each transaction: 7-bit address, read flag,
/// bytes; the target ACKs everything except the last byte of a read.
pub fn i2c(transactions: &[(u8, bool, Vec<u8>)], q: usize) -> Vec<u32> {
    let mut s = Vec::new();
    let m = |sda: bool, scl: bool| sda as u32 | (scl as u32) << 1;
    hold(&mut s, m(true, true), q * 4);
    let bit = |s: &mut Vec<u32>, b: bool| {
        hold(s, m(b, false), q);
        hold(s, m(b, true), q * 2);
        hold(s, m(b, false), q);
    };
    for (addr, read, data) in transactions {
        // START: SDA falls while SCL is high.
        hold(&mut s, m(false, true), q * 2);
        hold(&mut s, m(false, false), q);
        let a = addr << 1 | *read as u8;
        for i in (0..8).rev() {
            bit(&mut s, a >> i & 1 == 1);
        }
        bit(&mut s, false); // ACK
        for (k, d) in data.iter().enumerate() {
            for i in (0..8).rev() {
                bit(&mut s, d >> i & 1 == 1);
            }
            let nack = *read && k + 1 == data.len();
            bit(&mut s, nack);
        }
        // STOP: SDA rises while SCL is high.
        hold(&mut s, m(false, false), q);
        hold(&mut s, m(false, true), q);
        hold(&mut s, m(true, true), q * 4);
    }
    s
}

/// SPI mode 0, MSB first: CS = ch0 (active low), SCK = ch1, MOSI = ch2, MISO = ch3.
pub fn spi(mosi: &[u8], miso: &[u8], half: usize) -> Vec<u32> {
    let mut s = Vec::new();
    let m = |cs: bool, sck: bool, mo: bool, mi: bool| cs as u32 | (sck as u32) << 1 | (mo as u32) << 2 | (mi as u32) << 3;
    hold(&mut s, m(true, false, false, false), half * 2);
    hold(&mut s, m(false, false, false, false), half);
    for (k, &o) in mosi.iter().enumerate() {
        let i = miso.get(k).copied().unwrap_or(0);
        for b in (0..8).rev() {
            let (mo, mi) = (o >> b & 1 == 1, i >> b & 1 == 1);
            hold(&mut s, m(false, false, mo, mi), half);
            hold(&mut s, m(false, true, mo, mi), half);
        }
    }
    hold(&mut s, m(false, false, false, false), half);
    hold(&mut s, m(true, false, false, false), half * 2);
    s
}

/// CRC-15/CAN over a bit sequence.
pub fn crc15(bits: &[bool]) -> u16 {
    let mut crc: u16 = 0;
    for &b in bits {
        let nxt = b ^ (crc >> 14 & 1 == 1);
        crc = (crc << 1) & 0x7fff;
        if nxt {
            crc ^= 0x4599;
        }
    }
    crc
}

/// A classic CAN data frame on channel 0 (1 = recessive), `spb` samples per bit.
pub fn can(id: u32, extended: bool, data: &[u8], spb: usize) -> Vec<u32> {
    let mut bits: Vec<bool> = vec![false]; // SOF
    let push = |bits: &mut Vec<bool>, v: u32, n: u32| (0..n).rev().for_each(|i| bits.push(v >> i & 1 == 1));
    if extended {
        push(&mut bits, id >> 18, 11);
        bits.push(true); // SRR
        bits.push(true); // IDE
        push(&mut bits, id & 0x3ffff, 18);
        bits.push(false); // RTR
        bits.push(false); // r1
        bits.push(false); // r0
    } else {
        push(&mut bits, id, 11);
        bits.push(false); // RTR
        bits.push(false); // IDE
        bits.push(false); // r0
    }
    push(&mut bits, data.len() as u32, 4);
    for &d in data {
        push(&mut bits, d as u32, 8);
    }
    let crc = crc15(&bits);
    push(&mut bits, crc as u32, 15);
    // Bit stuffing from SOF to the end of the CRC.
    let mut stuffed = Vec::new();
    let (mut run, mut last) = (0, None);
    for b in bits {
        if Some(b) == last {
            run += 1;
        } else {
            run = 1;
            last = Some(b);
        }
        stuffed.push(b);
        if run == 5 {
            stuffed.push(!b);
            last = Some(!b);
            run = 1;
        }
    }
    stuffed.extend([true, false, true]); // CRC delimiter, ACK (dominant: someone acked), ACK delimiter
    stuffed.extend([true; 7]); // EOF
    let mut s = Vec::new();
    hold(&mut s, 1, spb * 12);
    for b in stuffed {
        hold(&mut s, b as u32, spb);
    }
    hold(&mut s, 1, spb * 6);
    s
}

/// A demo capture with all four buses side by side (for trying the decoders).
pub fn demo() -> Capture {
    let rate = 1e6;
    let u = uart(b"Hello", 104, None); // ~9600 baud at 1 MHz
    let i = i2c(&[(0x48, false, vec![0x01, 0x60]), (0x48, true, vec![0x1a, 0x80])], 2);
    let p = spi(&[0x9f, 0x00, 0x00], &[0xff, 0xef, 0x40], 2);
    let c = can(0x123, false, &[0xde, 0xad, 0xbe, 0xef], 4); // 250 kbit/s at 1 MHz
    let n = u.len().max(i.len()).max(p.len()).max(c.len());
    let at = |v: &Vec<u32>, k: usize, idle: u32| v.get(k).copied().unwrap_or(idle);
    let samples = (0..n).map(|k| at(&u, k, 1) | at(&i, k, 3) << 1 | at(&p, k, 1) << 3 | at(&c, k, 1) << 7).collect();
    Capture { samplerate: rate, channels: ["UART TX", "SDA", "SCL", "CS", "SCK", "MOSI", "MISO", "CAN"].map(String::from).to_vec(), samples }
}
