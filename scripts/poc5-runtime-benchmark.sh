#!/bin/sh
# PoC-5 weights of pallet-data-domain, executed in Wasm (compiled) against subspace-test-runtime
# by `data-domain-benchmark` (crates/data-domain-benchmark: `benchmark pallet` over the test
# runtime's Wasm, built with `runtime-benchmarks`, from empty storage). Run from the repository
# root. Raw results go to $B/pallet_data_domain.json and .txt; the weights (trait,
# `SubstrateWeight` and `()`) to crates/pallet-data-domain/src/weights.rs.
#
#   STEPS, REPEAT     samples per component value (default 20, 10)
#   EXTRINSIC         benchmarks to run (default all)
#   SKIP_BUILD=1      use the binary already built
#   TEMPLATE          weight template (default: polkadot-sdk's frame-weight-template.hbs)
set -e
B=${B:-target/poc5-bench}
STEPS=${STEPS:-20}
REPEAT=${REPEAT:-10}
EXTRINSIC=${EXTRINSIC:-*}
TEMPLATE=${TEMPLATE:-$(ls ~/.cargo/git/checkouts/polkadot-sdk-*/c2ece7a/substrate/.maintain/frame-weight-template.hbs | head -1)}
BIN=${CARGO_TARGET_DIR:-target}/release/data-domain-benchmark
WEIGHTS=./crates/pallet-data-domain/src/weights.rs
if [ -z "$SKIP_BUILD" ]; then
  CARGO_INCREMENTAL=0 cargo build --release --locked -p data-domain-benchmark --features runtime-benchmarks
fi
mkdir -p "$B"
"$BIN" --pallet=pallet_data_domain --extrinsic="$EXTRINSIC" \
  --wasm-execution=compiled --heap-pages=4096 --steps="$STEPS" --repeat="$REPEAT" \
  --json-file="$B/pallet_data_domain.json" > "$B/pallet_data_domain.txt" 2>&1
"$BIN" --pallet=pallet_data_domain --extrinsic='*' --json-input="$B/pallet_data_domain.json" \
  --template="$TEMPLATE" --output="$WEIGHTS" > /dev/null 2>&1
# The template's `()` uses RocksDB weights and the defaults' steps; the test runtime uses ParityDb.
# Local paths in the recorded command are shortened.
sed -i.bak -e 's/RocksDbWeight/ParityDbWeight/g' \
  -e "s/STEPS: \`50\`, REPEAT: \`20\`/STEPS: \`$STEPS\`, REPEAT: \`$REPEAT\`/" \
  -e 's|^// .*/data-domain-benchmark$|// data-domain-benchmark|' \
  -e 's|^// --template=.*/substrate/|// --template=<polkadot-sdk>/substrate/|' "$WEIGHTS"
rm "$WEIGHTS.bak"
