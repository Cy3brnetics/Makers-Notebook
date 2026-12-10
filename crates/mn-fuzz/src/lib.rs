//! A small mutation fuzzer for `cargo test`, on stable Rust.
//!
//! What it is: seed inputs are mutated (bit flips, interesting integers,
//! inserted dictionary tokens, splices, truncation...) and fed to a target
//! that must not panic, hang or take pathological time. A failing input is
//! shrunk and saved under `target/fuzz-crashes/` with the seed to replay it.
//!
//! What it is not: coverage-guided. There is no nightly toolchain or LLVM
//! instrumentation here (cargo-fuzz / libFuzzer need both), so it cannot
//! steer towards new branches. It finds the shallow and medium bugs (bad
//! length fields, unchecked slicing, integer overflow, unbounded
//! allocation from a header) that make up most parser crashes; deep
//! state-dependent bugs need a guided fuzzer. Each target also runs every
//! seed unmutated, so a broken seed fails loudly instead of fuzzing noise.
//!
//! Knobs: `MN_FUZZ_ITERS` (default 2000 per target, so `cargo test` stays
//! quick; `tests/fuzz/run.sh` uses far more), `MN_FUZZ_SEED` (default a
//! fixed value, so ordinary test runs are deterministic), `MN_FUZZ_SLOW_MS`
//! (default 2000: one input slower than this fails as a hang).

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, Instant};

/// xorshift64*: fast, deterministic, good enough for mutation choices.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

const INTERESTING: &[u64] = &[0, 1, 2, 7, 8, 15, 16, 31, 32, 63, 64, 127, 128, 255, 256, 511, 512, 1023, 1024, 4095, 4096, 0x7fff, 0x8000, 0xffff, 0x1_0000, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 0x1_0000_0000, 0x7fff_ffff_ffff_ffff, 0x8000_0000_0000_0000, u64::MAX];

/// One target's settings.
pub struct Fuzz {
    name: String,
    seeds: Vec<Vec<u8>>,
    dict: Vec<Vec<u8>>,
    max_len: usize,
    iters: usize,
}

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
    static WHERE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}
static HOOK: Once = Once::new();

/// Panics from fuzzed inputs are expected; keep them out of the test log
/// (only on the fuzzing thread, other tests still print theirs).
fn install_hook() {
    HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if QUIET.with(Cell::get) {
                // Keep the location for the report instead of printing.
                let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
                WHERE.with(|w| *w.borrow_mut() = at);
            } else {
                prev(info);
            }
        }));
    });
}

fn env_num(k: &str, d: u64) -> u64 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

impl Fuzz {
    pub fn new(name: &str) -> Fuzz {
        Fuzz { name: name.into(), seeds: vec![], dict: vec![], max_len: 1 << 20, iters: env_num("MN_FUZZ_ITERS", 2000) as usize }
    }
    pub fn seed(mut self, s: impl AsRef<[u8]>) -> Fuzz {
        self.seeds.push(s.as_ref().to_vec());
        self
    }
    pub fn seeds<I: IntoIterator<Item = S>, S: AsRef<[u8]>>(mut self, it: I) -> Fuzz {
        self.seeds.extend(it.into_iter().map(|s| s.as_ref().to_vec()));
        self
    }
    /// Tokens worth inserting (keywords, magic numbers, delimiters).
    pub fn dict<I: IntoIterator<Item = S>, S: AsRef<[u8]>>(mut self, it: I) -> Fuzz {
        self.dict.extend(it.into_iter().map(|s| s.as_ref().to_vec()));
        self
    }
    pub fn max_len(mut self, n: usize) -> Fuzz {
        self.max_len = n;
        self
    }
    /// Scale the iteration count for slow targets (file-backed images).
    pub fn iters_div(mut self, d: usize) -> Fuzz {
        self.iters = (self.iters / d.max(1)).max(50);
        self
    }

    fn mutate(&self, rng: &mut Rng, base: &[u8]) -> Vec<u8> {
        let mut v = base.to_vec();
        let stack = if rng.chance(4) { 16 } else { 4 };
        let n = 1 + rng.below(stack);
        for _ in 0..n {
            let len = v.len();
            match rng.below(13) {
                0 if len > 0 => {
                    let i = rng.below(len);
                    v[i] ^= 1 << rng.below(8);
                }
                1 if len > 0 => {
                    let i = rng.below(len);
                    v[i] = rng.next_u64() as u8;
                }
                2 if len > 0 => {
                    let i = rng.below(len);
                    v[i] = [0u8, 0xff, 0x7f, 0x80, b'0', b'9', b'-', b'.', b'\n', b'"', 0x01][rng.below(11)];
                }
                3 | 4 if len > 0 => {
                    // An interesting integer, little or big endian, 1-8 bytes.
                    let w = [1usize, 2, 4, 8][rng.below(4)].min(len);
                    let i = rng.below(len - w + 1);
                    let jitter = if rng.chance(3) { rng.below(3) as u64 } else { 1 };
                    let x = INTERESTING[rng.below(INTERESTING.len())].wrapping_add(jitter).wrapping_sub(1);
                    let b = if rng.chance(2) { x.to_le_bytes() } else { x.to_be_bytes() };
                    let low = rng.chance(2);
                    let src = if low { &b[..w] } else { &b[8 - w..] };
                    v[i..i + w].copy_from_slice(src);
                }
                5 => {
                    let i = rng.below(len + 1);
                    let k = 1 + rng.below(32);
                    let ins: Vec<u8> = (0..k).map(|_| rng.next_u64() as u8).collect();
                    v.splice(i..i, ins);
                }
                6 if len > 0 => {
                    let i = rng.below(len);
                    let k = 1 + rng.below((len - i).min(256));
                    v.drain(i..i + k);
                }
                7 if len > 0 => {
                    // Duplicate a chunk (repeated records, nested brackets).
                    let i = rng.below(len);
                    let k = 1 + rng.below((len - i).min(512));
                    let chunk = v[i..i + k].to_vec();
                    let at = rng.below(v.len() + 1);
                    v.splice(at..at, chunk);
                }
                8 | 9 if !self.dict.is_empty() => {
                    let t = &self.dict[rng.below(self.dict.len())];
                    let i = rng.below(len + 1);
                    if rng.chance(3) && len >= t.len() {
                        let i = rng.below(len - t.len() + 1);
                        v[i..i + t.len()].copy_from_slice(t);
                    } else {
                        v.splice(i..i, t.iter().copied());
                    }
                }
                10 if self.seeds.len() > 1 => {
                    // Splice another seed's tail onto this one's head.
                    let other = &self.seeds[rng.below(self.seeds.len())];
                    let cut = rng.below(len + 1);
                    let from = rng.below(other.len() + 1);
                    v.truncate(cut);
                    v.extend_from_slice(&other[from..]);
                }
                11 if len > 0 => v.truncate(rng.below(len)),
                12 if len > 1 => {
                    let (a, b) = (rng.below(len), rng.below(len));
                    v.swap(a, b);
                }
                _ => {}
            }
        }
        v.truncate(self.max_len);
        v
    }

    /// Fuzz a byte target. Panics (failing the test) on the first input
    /// that panics or is slower than `MN_FUZZ_SLOW_MS`.
    pub fn run(self, f: impl Fn(&[u8])) {
        let mut this = self;
        this.load_regressions();
        let s = this;
        s.run_inner(f)
    }

    /// Inputs that once failed live in `<crate>/tests/fuzz-regressions/`
    /// as `<target>-<hash>.bin` and run as seeds, so a fixed bug stays fixed.
    fn load_regressions(&mut self) {
        let Some(dir) = std::env::var_os("CARGO_MANIFEST_DIR").map(|d| PathBuf::from(d).join("tests/fuzz-regressions")) else { return };
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let prefix = format!("{}-", self.name);
        let mut found: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".bin"))).collect();
        found.sort();
        for p in found {
            if let Ok(b) = std::fs::read(&p) {
                self.seeds.push(b);
            }
        }
    }

    fn run_inner(self, f: impl Fn(&[u8])) {
        assert!(!self.seeds.is_empty(), "fuzz target {} has no seeds", self.name);
        install_hook();
        let seed = env_num("MN_FUZZ_SEED", 0x6d6e_5f66_757a_7a00);
        let slow = Duration::from_millis(env_num("MN_FUZZ_SLOW_MS", 2000));
        let mut rng = Rng::new(seed ^ hash(self.name.as_bytes()));
        let fails = |input: &[u8]| -> Option<String> {
            QUIET.with(|q| q.set(true));
            let t = Instant::now();
            let r = catch_unwind(AssertUnwindSafe(|| f(input)));
            let took = t.elapsed();
            QUIET.with(|q| q.set(false));
            match r {
                Err(e) => Some(format!(
                    "panicked at {}: {}",
                    WHERE.with(|w| w.borrow().clone()),
                    e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default()
                )),
                Ok(()) if took > slow => Some(format!("took {took:?} (limit {slow:?})")),
                Ok(()) => None,
            }
        };
        // Seeds unmutated first: they must pass on their own.
        for (i, s) in self.seeds.iter().enumerate() {
            if let Some(why) = fails(s) {
                panic!("fuzz {}: seed #{i} itself fails: {why}", self.name);
            }
        }
        // A random walk: usually mutate a seed, sometimes keep mutating the
        // last input to reach further from the seeds.
        let mut last = self.seeds[0].clone();
        for it in 0..self.iters {
            let base = if rng.chance(3) { last.clone() } else { self.seeds[rng.below(self.seeds.len())].clone() };
            let input = self.mutate(&mut rng, &base);
            if let Some(why) = fails(&input) {
                let small = shrink(&input, |c| fails(c).is_some());
                let path = save(&self.name, &small);
                panic!(
                    "fuzz {}: iteration {it} (MN_FUZZ_SEED={seed}) {why}\n  shrunk {} -> {} bytes, saved to {}\n  first bytes: {:?}",
                    self.name,
                    input.len(),
                    small.len(),
                    path.display(),
                    String::from_utf8_lossy(&small[..small.len().min(200)])
                );
            }
            last = input;
        }
    }

    /// Fuzz a text target: mutated bytes, made valid UTF-8 (lossily).
    pub fn run_str(self, f: impl Fn(&str)) {
        self.run(|b| f(&String::from_utf8_lossy(b)))
    }
}

fn hash(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100_0000_01b3))
}

/// Delta-debugging-lite: drop chunks (halving sizes) while it still fails.
fn shrink(input: &[u8], still_fails: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    let mut cur = input.to_vec();
    let mut chunk = (cur.len() / 2).max(1);
    let mut budget = 2000;
    while chunk >= 1 && budget > 0 {
        let mut i = 0;
        let mut progressed = false;
        while i < cur.len() && budget > 0 {
            budget -= 1;
            let mut cand = cur.clone();
            cand.drain(i..(i + chunk).min(cur.len()));
            if still_fails(&cand) {
                cur = cand;
                progressed = true;
            } else {
                i += chunk;
            }
        }
        if !progressed {
            if chunk == 1 {
                break;
            }
            chunk /= 2;
        }
    }
    cur
}

fn save(name: &str, data: &[u8]) -> PathBuf {
    // CARGO_TARGET_DIR if set, else the workspace target/ above this crate.
    let dir = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")).join("fuzz-crashes");
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join(format!("{name}-{:016x}.bin", hash(data)));
    let _ = std::fs::write(&p, data);
    p
}

/// Replay one saved input (for a regression test after a fix).
pub fn replay(path: &str, f: impl Fn(&[u8])) {
    f(&std::fs::read(path).expect("read crash file"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_unchecked_length_and_shrinks_it() {
        // A toy parser with a classic bug: trusts a length byte.
        let r = catch_unwind(|| {
            Fuzz::new("selftest").seed([3, b'a', b'b', b'c']).run(|b| {
                if let Some((&n, rest)) = b.split_first() {
                    let _ = &rest[..n as usize];
                }
            })
        });
        let msg = r.expect_err("the bug is found").downcast::<String>().unwrap();
        assert!(msg.contains("panicked"), "{msg}");
        assert!(msg.contains("-> 1 bytes") || msg.contains("-> 2 bytes"), "{msg}");
    }

    #[test]
    fn a_correct_parser_passes_and_runs_are_deterministic() {
        let count = std::sync::atomic::AtomicUsize::new(0);
        Fuzz::new("ok").seed(b"hello").dict(["x"]).run(|b| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let _ = String::from_utf8_lossy(b).len();
        });
        assert!(count.into_inner() > 50);
        let a = Fuzz::new("d").seed(b"abcdef");
        let b = Fuzz::new("d").seed(b"abcdef");
        let (mut r1, mut r2) = (Rng::new(5), Rng::new(5));
        for _ in 0..100 {
            assert_eq!(a.mutate(&mut r1, b"abcdef"), b.mutate(&mut r2, b"abcdef"));
        }
    }

    #[test]
    fn a_failing_seed_is_reported_as_such() {
        let r = catch_unwind(|| Fuzz::new("badseed").seed(b"x").run(|_| panic!("boom")));
        let msg = r.unwrap_err().downcast::<String>().unwrap();
        assert!(msg.contains("seed #0 itself fails"), "{msg}");
    }
}
