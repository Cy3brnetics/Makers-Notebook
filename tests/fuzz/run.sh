#!/bin/sh
# Deeper fuzzing than `cargo test` does by default.
#
#   tests/fuzz/run.sh                 50 000 inputs per target, random seed
#   MN_FUZZ_ITERS=500000 tests/fuzz/run.sh
#   MN_FUZZ_SEED=1234 tests/fuzz/run.sh   replay a run printed in a failure
#
# Debug build on purpose: overflow checks stay on, so arithmetic bugs panic
# instead of wrapping silently. Address space is capped (ulimit -v) so a
# parser that trusts a length field fails fast instead of eating RAM.
# Failing inputs are shrunk and saved under target/fuzz-crashes/.
set -eu
cd "$(dirname "$0")/../.."
: "${MN_FUZZ_ITERS:=50000}"
: "${MN_FUZZ_SEED:=$(od -An -N8 -tu8 /dev/urandom | tr -d ' ')}"
export MN_FUZZ_ITERS MN_FUZZ_SEED CARGO_INCREMENTAL=0
echo "fuzz: $MN_FUZZ_ITERS inputs per target, MN_FUZZ_SEED=$MN_FUZZ_SEED"
crates=$(ls crates/*/tests/fuzz.rs | cut -d/ -f2 | sed 's/^/-p /' | tr '\n' ' ')
# Build first, unlimited (the linker needs the address space).
cargo test --no-run $crates --test fuzz -p mn-file-tools --lib >/dev/null
ulimit -v 8388608   # 8 GiB
# shellcheck disable=SC2086
cargo test --no-fail-fast $crates --test fuzz -- --test-threads 4
cargo test --no-fail-fast -p mn-file-tools --lib fuzz_listings
