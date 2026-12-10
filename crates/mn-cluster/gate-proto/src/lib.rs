//! Wire grammar of the spawn-only SSH gate (`mn-engine gate`).
//!
//! This crate is the single place where the request text is produced
//! ([`GateRequest::wire`]) and parsed ([`parse_wire`]). The app (`mn-cluster`)
//! and the node gate (`mn-engine`) both use it, so the two ends cannot drift.
//! It needs only std (serde is an optional feature for the app side) and has no unsafe code.
//!
//! ```text
//! mn1 spawn <worker-id> <model-id> ctx=<n> port=<n> lease=<seconds>
//! mn1 stop <worker-id>
//! mn1 status [<worker-id>]
//! mn1 ping
//! ```
//!
//! Rules, all enforced by [`parse_wire_bytes`]:
//! - at most [`MAX_WIRE_LEN`] bytes, not empty;
//! - only the bytes `A-Z a-z 0-9 . _ : = -` and the single space `0x20`;
//! - tokens are separated by exactly one space, with none leading or trailing;
//! - the exact number of tokens for the verb, in the order shown;
//! - numbers are decimal digits without a sign or leading zero.
//!
//! Every accepted line is canonical: `parse_wire(s)?.wire() == s`.

#![forbid(unsafe_code)]

use std::fmt;

/// Version token that starts every request.
pub const WIRE_VERSION: &str = "mn1";
/// Longest request accepted, in bytes.
pub const MAX_WIRE_LEN: usize = 256;
/// Longest worker id, in bytes.
pub const WORKER_ID_MAX: usize = 32;
/// Longest model id, in bytes.
pub const MODEL_ID_MAX: usize = 96;
/// Smallest context size accepted.
pub const CTX_MIN: u32 = 512;
/// Largest context size accepted.
pub const CTX_MAX: u32 = 131_072;
/// Lowest port the grammar accepts. The node narrows this to its own range.
pub const PORT_MIN: u16 = 1024;
/// Shortest lease, in seconds.
pub const LEASE_MIN_S: u32 = 1;
/// Longest lease the grammar accepts, in seconds (7 days). The node narrows this.
pub const LEASE_MAX_S: u32 = 604_800;

/// Why a request line was refused. The text never repeats the caller's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateRefusal {
    /// No request, or an empty one.
    Empty,
    /// Longer than [`MAX_WIRE_LEN`] bytes.
    TooLong,
    /// A byte outside `A-Z a-z 0-9 . _ : = -` and space.
    ForbiddenByte,
    /// Leading, trailing or doubled space.
    Whitespace,
    /// The first token is not [`WIRE_VERSION`].
    BadVersion,
    /// The verb is not `spawn`, `stop`, `status` or `ping`.
    UnknownVerb,
    /// Too few or too many tokens for the verb.
    WrongArity,
    /// The worker id does not match `[a-z0-9][a-z0-9-]{0,31}`.
    BadWorkerId,
    /// The model id does not match `[A-Za-z0-9][A-Za-z0-9._:-]{0,95}` or contains `..`.
    BadModelId,
    /// A `name=<n>` parameter is missing, misnamed, out of order or not a plain number.
    BadParam(&'static str),
    /// A parameter is a number outside its allowed range.
    OutOfRange(&'static str),
}

impl GateRefusal {
    /// Short stable code, for logs.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::TooLong => "too_long",
            Self::ForbiddenByte => "forbidden_byte",
            Self::Whitespace => "whitespace",
            Self::BadVersion => "bad_version",
            Self::UnknownVerb => "unknown_verb",
            Self::WrongArity => "wrong_arity",
            Self::BadWorkerId => "bad_worker_id",
            Self::BadModelId => "bad_model_id",
            Self::BadParam(_) => "bad_param",
            Self::OutOfRange(_) => "out_of_range",
        }
    }
}

impl fmt::Display for GateRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty request"),
            Self::TooLong => write!(f, "request longer than {MAX_WIRE_LEN} bytes"),
            Self::ForbiddenByte => f.write_str("request contains a forbidden character"),
            Self::Whitespace => f.write_str("tokens must be separated by exactly one space"),
            Self::BadVersion => write!(f, "request must start with {WIRE_VERSION}"),
            Self::UnknownVerb => f.write_str("unknown verb"),
            Self::WrongArity => f.write_str("wrong number of arguments"),
            Self::BadWorkerId => f.write_str("invalid worker id"),
            Self::BadModelId => f.write_str("invalid model id"),
            Self::BadParam(name) => write!(f, "expected {name}=<number>"),
            Self::OutOfRange(name) => write!(f, "{name} is out of range"),
        }
    }
}

impl std::error::Error for GateRefusal {}

/// A validated worker id: `[a-z0-9][a-z0-9-]{0,31}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkerId(String);

impl WorkerId {
    /// Validate and wrap a worker id.
    pub fn new(s: &str) -> Result<Self, GateRefusal> {
        let b = s.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= WORKER_ID_MAX
            && b[0] != b'-'
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(GateRefusal::BadWorkerId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A validated model id: `[A-Za-z0-9][A-Za-z0-9._:-]{0,95}` without `..`.
///
/// It can never be a path: `/` and `\` are not in the alphabet. The node also
/// requires it to equal an id in its own model index.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelId(String);

impl ModelId {
    /// Validate and wrap a model id.
    pub fn new(s: &str) -> Result<Self, GateRefusal> {
        let b = s.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= MODEL_ID_MAX
            && b[0].is_ascii_alphanumeric()
            && b.iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'.' | b'_' | b':' | b'-'))
            && !s.contains("..");
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(GateRefusal::BadModelId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(feature = "serde")]
mod serde_impls {
    use super::{ModelId, WorkerId};
    use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

    macro_rules! string_newtype {
        ($t:ty) => {
            impl Serialize for $t {
                fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    s.serialize_str(self.as_str())
                }
            }
            impl<'de> Deserialize<'de> for $t {
                fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    let s = String::deserialize(d)?;
                    <$t>::new(&s).map_err(D::Error::custom)
                }
            }
        };
    }
    string_newtype!(WorkerId);
    string_newtype!(ModelId);
}

/// Everything the spawn-only key can ask the node to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateRequest {
    /// Start a worker serving `model` on `port`, ending by itself after `lease_s` seconds.
    Spawn {
        worker: WorkerId,
        model: ModelId,
        ctx: u32,
        port: u16,
        lease_s: u32,
    },
    /// Stop a worker this gate started.
    Stop { worker: WorkerId },
    /// List the gate's workers, or one of them.
    Status { worker: Option<WorkerId> },
    /// Check that the gate answers.
    Ping,
}

impl GateRequest {
    /// Build a spawn request, checking the numeric ranges of the grammar.
    pub fn spawn(
        worker: WorkerId,
        model: ModelId,
        ctx: u32,
        port: u16,
        lease_s: u32,
    ) -> Result<Self, GateRefusal> {
        check_ranges(ctx, port, lease_s)?;
        Ok(Self::Spawn {
            worker,
            model,
            ctx,
            port,
            lease_s,
        })
    }

    /// The verb as it appears on the wire.
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "spawn",
            Self::Stop { .. } => "stop",
            Self::Status { .. } => "status",
            Self::Ping => "ping",
        }
    }

    /// The request text. This is the only place it is produced.
    pub fn wire(&self) -> String {
        match self {
            Self::Spawn {
                worker,
                model,
                ctx,
                port,
                lease_s,
            } => format!(
                "{WIRE_VERSION} spawn {worker} {model} ctx={ctx} port={port} lease={lease_s}"
            ),
            Self::Stop { worker } => format!("{WIRE_VERSION} stop {worker}"),
            Self::Status { worker: Some(w) } => format!("{WIRE_VERSION} status {w}"),
            Self::Status { worker: None } => format!("{WIRE_VERSION} status"),
            Self::Ping => format!("{WIRE_VERSION} ping"),
        }
    }
}

fn check_ranges(ctx: u32, port: u16, lease_s: u32) -> Result<(), GateRefusal> {
    if !(CTX_MIN..=CTX_MAX).contains(&ctx) {
        return Err(GateRefusal::OutOfRange("ctx"));
    }
    if port < PORT_MIN {
        return Err(GateRefusal::OutOfRange("port"));
    }
    if !(LEASE_MIN_S..=LEASE_MAX_S).contains(&lease_s) {
        return Err(GateRefusal::OutOfRange("lease"));
    }
    Ok(())
}

/// Parse `name=<digits>`: 1 to 10 digits, no sign, no leading zero.
fn parse_param(token: &str, name: &'static str) -> Result<u64, GateRefusal> {
    let digits = token
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
        .ok_or(GateRefusal::BadParam(name))?;
    let b = digits.as_bytes();
    if b.is_empty() || b.len() > 10 || !b.iter().all(u8::is_ascii_digit) {
        return Err(GateRefusal::BadParam(name));
    }
    if b.len() > 1 && b[0] == b'0' {
        return Err(GateRefusal::BadParam(name));
    }
    digits.parse::<u64>().map_err(|_| GateRefusal::BadParam(name))
}

/// Parse a request line. See [`parse_wire_bytes`].
pub fn parse_wire(s: &str) -> Result<GateRequest, GateRefusal> {
    parse_wire_bytes(s.as_bytes())
}

/// Parse a request from raw bytes, as the node receives it in `SSH_ORIGINAL_COMMAND`.
pub fn parse_wire_bytes(raw: &[u8]) -> Result<GateRequest, GateRefusal> {
    if raw.is_empty() {
        return Err(GateRefusal::Empty);
    }
    if raw.len() > MAX_WIRE_LEN {
        return Err(GateRefusal::TooLong);
    }
    let allowed = |c: &u8| {
        c.is_ascii_alphanumeric() || matches!(*c, b'.' | b'_' | b':' | b'=' | b'-' | b' ')
    };
    if !raw.iter().all(allowed) {
        return Err(GateRefusal::ForbiddenByte);
    }
    // Only ASCII is left, so this cannot fail.
    let line = std::str::from_utf8(raw).map_err(|_| GateRefusal::ForbiddenByte)?;
    let tokens: Vec<&str> = line.split(' ').collect();
    if tokens.iter().any(|t| t.is_empty()) {
        return Err(GateRefusal::Whitespace);
    }
    if tokens[0] != WIRE_VERSION {
        return Err(GateRefusal::BadVersion);
    }
    let Some(verb) = tokens.get(1) else {
        return Err(GateRefusal::UnknownVerb);
    };
    let args = &tokens[2..];
    match *verb {
        "spawn" => {
            let [worker, model, ctx, port, lease] = args else {
                return Err(GateRefusal::WrongArity);
            };
            let worker = WorkerId::new(worker)?;
            let model = ModelId::new(model)?;
            let ctx = parse_param(ctx, "ctx")?;
            let port = parse_param(port, "port")?;
            let lease = parse_param(lease, "lease")?;
            let ctx = u32::try_from(ctx).map_err(|_| GateRefusal::OutOfRange("ctx"))?;
            let port = u16::try_from(port).map_err(|_| GateRefusal::OutOfRange("port"))?;
            let lease_s = u32::try_from(lease).map_err(|_| GateRefusal::OutOfRange("lease"))?;
            GateRequest::spawn(worker, model, ctx, port, lease_s)
        }
        "stop" => {
            let [worker] = args else {
                return Err(GateRefusal::WrongArity);
            };
            Ok(GateRequest::Stop {
                worker: WorkerId::new(worker)?,
            })
        }
        "status" => match args {
            [] => Ok(GateRequest::Status { worker: None }),
            [worker] => Ok(GateRequest::Status {
                worker: Some(WorkerId::new(worker)?),
            }),
            _ => Err(GateRefusal::WrongArity),
        },
        "ping" => {
            if args.is_empty() {
                Ok(GateRequest::Ping)
            } else {
                Err(GateRefusal::WrongArity)
            }
        }
        _ => Err(GateRefusal::UnknownVerb),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> WorkerId {
        WorkerId::new(s).unwrap()
    }
    fn m(s: &str) -> ModelId {
        ModelId::new(s).unwrap()
    }

    #[test]
    fn accepts_the_four_verbs() {
        assert_eq!(
            parse_wire("mn1 spawn w1 Qwen3.5-9B:UD-Q4_K_XL ctx=8192 port=18100 lease=3600"),
            Ok(GateRequest::Spawn {
                worker: w("w1"),
                model: m("Qwen3.5-9B:UD-Q4_K_XL"),
                ctx: 8192,
                port: 18100,
                lease_s: 3600,
            })
        );
        assert_eq!(
            parse_wire("mn1 stop review-2"),
            Ok(GateRequest::Stop {
                worker: w("review-2")
            })
        );
        assert_eq!(
            parse_wire("mn1 status"),
            Ok(GateRequest::Status { worker: None })
        );
        assert_eq!(
            parse_wire("mn1 status a"),
            Ok(GateRequest::Status {
                worker: Some(w("a"))
            })
        );
        assert_eq!(parse_wire("mn1 ping"), Ok(GateRequest::Ping));
        // Range edges.
        for line in [
            "mn1 spawn a m ctx=512 port=1024 lease=1",
            "mn1 spawn a m ctx=131072 port=65535 lease=604800",
            "mn1 spawn 0123456789abcdef0123456789abcdef m ctx=512 port=1024 lease=1",
        ] {
            assert_eq!(parse_wire(line).unwrap().wire(), line, "{line}");
        }
    }

    #[test]
    fn refuses_hostile_input() {
        use GateRefusal::*;
        let long = format!("mn1 status {}", "a".repeat(300));
        let long_id = format!("mn1 stop {}", "a".repeat(33));
        let long_model = format!(
            "mn1 spawn a {} ctx=512 port=1024 lease=1",
            "m".repeat(97)
        );
        let table: Vec<(&str, GateRefusal)> = vec![
            ("", Empty),
            (&long, TooLong),
            // Shell metacharacters and command injection.
            ("mn1 spawn a m ctx=1 port=1 lease=1; rm -rf ~", ForbiddenByte),
            ("mn1 ping; id", ForbiddenByte),
            ("mn1 ping && id", ForbiddenByte),
            ("mn1 ping | sh", ForbiddenByte),
            ("mn1 ping `id`", ForbiddenByte),
            ("mn1 stop $(id)", ForbiddenByte),
            ("mn1 stop ${IFS}", ForbiddenByte),
            ("mn1 stop a > /tmp/x", ForbiddenByte),
            ("mn1 stop a < /etc/passwd", ForbiddenByte),
            ("mn1 stop 'a'", ForbiddenByte),
            ("mn1 stop \"a\"", ForbiddenByte),
            ("mn1 stop a\\", ForbiddenByte),
            ("mn1 stop *", ForbiddenByte),
            ("mn1 stop ?", ForbiddenByte),
            ("mn1 stop [a]", ForbiddenByte),
            ("mn1 stop {a,b}", ForbiddenByte),
            ("mn1 stop ~", ForbiddenByte),
            ("mn1 stop a#", ForbiddenByte),
            ("mn1 stop a!", ForbiddenByte),
            ("mn1 stop a%", ForbiddenByte),
            // Control characters.
            ("mn1 ping\n", ForbiddenByte),
            ("mn1 ping\nmn1 stop a", ForbiddenByte),
            ("mn1 ping\r\n", ForbiddenByte),
            ("mn1 ping\0", ForbiddenByte),
            ("mn1\0ping", ForbiddenByte),
            ("mn1\tping", ForbiddenByte),
            ("mn1 ping\x1b[2J", ForbiddenByte),
            ("mn1 ping\x7f", ForbiddenByte),
            // Unicode lookalikes and non-ASCII.
            ("mn1 \u{0440}ing", ForbiddenByte),
            ("\u{ff4d}\u{ff4e}\u{ff11} ping", ForbiddenByte),
            ("mn1\u{00a0}ping", ForbiddenByte),
            ("mn1 ping\u{200b}", ForbiddenByte),
            ("mn1 stop caf\u{e9}", ForbiddenByte),
            // Paths.
            ("mn1 spawn a ../../x ctx=512 port=1024 lease=1", ForbiddenByte),
            ("mn1 spawn a /etc/passwd ctx=512 port=1024 lease=1", ForbiddenByte),
            ("mn1 spawn a ..x ctx=512 port=1024 lease=1", BadModelId),
            ("mn1 spawn a x..y ctx=512 port=1024 lease=1", BadModelId),
            ("mn1 spawn a .hidden ctx=512 port=1024 lease=1", BadModelId),
            ("mn1 spawn a -m ctx=512 port=1024 lease=1", BadModelId),
            ("mn1 spawn a --model=x ctx=512 port=1024 lease=1", BadModelId),
            (&long_model, BadModelId),
            // Whitespace.
            (" mn1 ping", Whitespace),
            ("mn1 ping ", Whitespace),
            ("mn1  ping", Whitespace),
            ("mn1 stop  a", Whitespace),
            (" ", Whitespace),
            // Version and verb.
            ("mn2 ping", BadVersion),
            ("mn0 ping", BadVersion),
            ("MN1 ping", BadVersion),
            ("mn1ping", BadVersion),
            ("ping", BadVersion),
            ("sh -c id", BadVersion),
            ("scp -t .", BadVersion),
            ("internal-sftp", BadVersion),
            ("mn1", UnknownVerb),
            ("mn1 exec", UnknownVerb),
            ("mn1 Spawn a m ctx=512 port=1024 lease=1", UnknownVerb),
            ("mn1 PING", UnknownVerb),
            ("mn1 shell", UnknownVerb),
            // Arity.
            ("mn1 ping x", WrongArity),
            ("mn1 stop", WrongArity),
            ("mn1 stop a b", WrongArity),
            ("mn1 status a b", WrongArity),
            ("mn1 spawn", WrongArity),
            ("mn1 spawn a m ctx=512 port=1024", WrongArity),
            ("mn1 spawn a m ctx=512 port=1024 lease=1 extra", WrongArity),
            ("mn1 spawn a m ctx=512 port=1024 lease=1 lease=2", WrongArity),
            // Worker ids.
            ("mn1 stop A", BadWorkerId),
            ("mn1 stop -a", BadWorkerId),
            ("mn1 stop a_b", BadWorkerId),
            ("mn1 stop a.b", BadWorkerId),
            ("mn1 stop ..", BadWorkerId),
            (&long_id, BadWorkerId),
            // Parameters.
            ("mn1 spawn a m port=1024 ctx=512 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=512 lease=1 port=1024", BadParam("port")),
            ("mn1 spawn a m ctx= port=1024 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=0512 port=1024 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=-512 port=1024 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=0x200 port=1024 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=5e3 port=1024 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=512 port=1024 lease=1.5", BadParam("lease")),
            ("mn1 spawn a m ctx=512 port=1024 lease=1h", BadParam("lease")),
            ("mn1 spawn a m ctx=512 port==1024 lease=1", BadParam("port")),
            ("mn1 spawn a m CTX=512 port=1024 lease=1", BadParam("ctx")),
            ("mn1 spawn a m ctx=512 port=1024 lease=99999999999", BadParam("lease")),
            ("mn1 spawn a m 512 1024 1", BadParam("ctx")),
            // Ranges.
            ("mn1 spawn a m ctx=1 port=1024 lease=1", OutOfRange("ctx")),
            ("mn1 spawn a m ctx=511 port=1024 lease=1", OutOfRange("ctx")),
            ("mn1 spawn a m ctx=131073 port=1024 lease=1", OutOfRange("ctx")),
            ("mn1 spawn a m ctx=4294967296 port=1024 lease=1", OutOfRange("ctx")),
            ("mn1 spawn a m ctx=512 port=1 lease=1", OutOfRange("port")),
            ("mn1 spawn a m ctx=512 port=22 lease=1", OutOfRange("port")),
            ("mn1 spawn a m ctx=512 port=65536 lease=1", OutOfRange("port")),
            ("mn1 spawn a m ctx=512 port=1024 lease=0", OutOfRange("lease")),
            ("mn1 spawn a m ctx=512 port=1024 lease=604801", OutOfRange("lease")),
        ];
        assert!(table.len() >= 30);
        for (input, want) in &table {
            assert_eq!(parse_wire(input), Err(*want), "input {input:?}");
        }
    }

    #[test]
    fn refuses_bytes_that_are_not_utf8() {
        assert_eq!(
            parse_wire_bytes(b"mn1 ping\xff"),
            Err(GateRefusal::ForbiddenByte)
        );
        assert_eq!(
            parse_wire_bytes(b"mn1 stop \xc0\xaf"),
            Err(GateRefusal::ForbiddenByte)
        );
    }

    #[test]
    fn newtypes_validate_on_construction() {
        assert!(WorkerId::new("").is_err());
        assert!(WorkerId::new("a b").is_err());
        assert!(WorkerId::new("a;b").is_err());
        assert!(WorkerId::new(&"a".repeat(32)).is_ok());
        assert!(WorkerId::new(&"a".repeat(33)).is_err());
        assert!(ModelId::new("").is_err());
        assert!(ModelId::new("a/b").is_err());
        assert!(ModelId::new("a\\b").is_err());
        assert!(ModelId::new("a b").is_err());
        assert!(ModelId::new("a\nb").is_err());
        assert!(ModelId::new("gemma-4-E4B-it:Q4_K_M").is_ok());
        assert!(GateRequest::spawn(w("a"), m("m"), 100, 18100, 60).is_err());
        assert!(GateRequest::spawn(w("a"), m("m"), 4096, 80, 60).is_err());
        assert!(GateRequest::spawn(w("a"), m("m"), 4096, 18100, 0).is_err());
    }

    /// Small deterministic generator, so the test needs no dependency.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn pick(&mut self, alphabet: &[u8]) -> char {
            alphabet[self.below(alphabet.len() as u64) as usize] as char
        }
    }

    fn gen_worker(r: &mut Lcg) -> WorkerId {
        let len = 1 + r.below(WORKER_ID_MAX as u64) as usize;
        let mut s = String::new();
        s.push(r.pick(b"abcdefghijklmnopqrstuvwxyz0123456789"));
        while s.len() < len {
            s.push(r.pick(b"abcdefghijklmnopqrstuvwxyz0123456789-"));
        }
        WorkerId::new(&s).unwrap()
    }

    fn gen_model(r: &mut Lcg) -> ModelId {
        let len = 1 + r.below(MODEL_ID_MAX as u64) as usize;
        let mut s = String::new();
        s.push(r.pick(b"ABCXYZabcxyz0189"));
        while s.len() < len {
            let c = r.pick(b"ABCXYZabcxyz0189._:-");
            if c == '.' && s.ends_with('.') {
                continue;
            }
            s.push(c);
        }
        ModelId::new(&s).unwrap()
    }

    #[test]
    fn round_trips_generated_requests() {
        let mut r = Lcg(0x5eed);
        for _ in 0..5000 {
            let req = match r.below(5) {
                0 | 1 => GateRequest::spawn(
                    gen_worker(&mut r),
                    gen_model(&mut r),
                    CTX_MIN + r.below((CTX_MAX - CTX_MIN + 1) as u64) as u32,
                    PORT_MIN + r.below((65535 - PORT_MIN + 1) as u64) as u16,
                    LEASE_MIN_S + r.below(LEASE_MAX_S as u64) as u32,
                )
                .unwrap(),
                2 => GateRequest::Stop {
                    worker: gen_worker(&mut r),
                },
                3 => GateRequest::Status {
                    worker: if r.below(2) == 0 {
                        None
                    } else {
                        Some(gen_worker(&mut r))
                    },
                },
                _ => GateRequest::Ping,
            };
            let wire = req.wire();
            assert!(wire.len() <= MAX_WIRE_LEN, "{wire}");
            assert_eq!(parse_wire(&wire), Ok(req), "{wire}");
        }
    }

    #[test]
    fn random_and_mutated_bytes_never_panic_and_accepted_lines_are_canonical() {
        let mut r = Lcg(42);
        let seeds: [&[u8]; 4] = [
            b"mn1 spawn w1 Qwen3.5-9B:UD-Q4_K_XL ctx=8192 port=18100 lease=3600",
            b"mn1 stop w1",
            b"mn1 status",
            b"mn1 ping",
        ];
        let mut accepted = 0;
        for i in 0..20000 {
            let mut bytes = seeds[i % seeds.len()].to_vec();
            for _ in 0..(1 + r.below(3)) {
                let pos = r.below(bytes.len() as u64 + 1) as usize;
                match r.below(3) {
                    0 if pos < bytes.len() => bytes[pos] = r.below(256) as u8,
                    1 => bytes.insert(pos, r.below(256) as u8),
                    _ if pos < bytes.len() => {
                        bytes.remove(pos);
                    }
                    _ => {}
                }
            }
            if let Ok(req) = parse_wire_bytes(&bytes) {
                accepted += 1;
                assert_eq!(req.wire().as_bytes(), &bytes[..]);
            }
        }
        // Some mutations stay valid (a digit changed, an id letter changed).
        assert!(accepted > 0);
    }
}
