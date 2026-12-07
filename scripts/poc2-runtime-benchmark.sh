#!/bin/sh
# PoC-2 weights of pallet-subspace, executed in wasm (compiled) by the node. Run from the
# repository root after
#   CARGO_INCREMENTAL=0 cargo build --release -p subspace-node --features runtime-benchmarks
#   mkdir -p target/poc2-bench && cp target/release/subspace-node \
#     target/release/wbuild/subspace-runtime/subspace_runtime.compact.compressed.wasm target/poc2-bench/
# Raw results go to target/poc2-bench/*.json and *.txt; weights to the runtime and the pallet.
set -e
B=${B:-target/poc2-bench}
WASM=$B/subspace_runtime.compact.compressed.wasm
STEPS=${STEPS:-20}
REPEAT=${REPEAT:-10}
EXTRINSIC=${EXTRINSIC:-*}
TEMPLATE=${TEMPLATE:-$(ls ~/.cargo/git/checkouts/polkadot-sdk-*/c2ece7a/substrate/.maintain/frame-weight-template.hbs | head -1)}
for pallet in pallet_subspace pallet_subspace_extension; do
  $B/subspace-node benchmark pallet --runtime=$WASM --genesis-builder=none \
    --wasm-execution=compiled --heap-pages=4096 --steps=$STEPS --repeat=$REPEAT \
    --pallet=$pallet --extrinsic="$EXTRINSIC" --json-file=$B/$pallet.json \
    --output=./crates/subspace-runtime/src/weights/$pallet.rs > $B/$pallet.txt 2>&1
done
sed -i '' 's/pallet_subspace_extension::WeightInfo for WeightInfo<T>/pallet_subspace::extensions::WeightInfo for WeightInfo<T>/' \
  ./crates/subspace-runtime/src/weights/pallet_subspace_extension.rs
# The pallet's own weight files (trait, `SubstrateWeight` and `()`), from the same results
gen() {
  $B/subspace-node benchmark pallet --runtime=$WASM --genesis-builder=none \
    --pallet=$1 --extrinsic='*' --json-input=$B/$1.json --template="$TEMPLATE" --output=$2 > /dev/null 2>&1
}
gen pallet_subspace ./crates/pallet-subspace/src/weights.rs
gen pallet_subspace_extension ./crates/pallet-subspace/src/extensions/weights.rs
# The template's `()` uses RocksDB weights and the defaults' steps; the runtime uses ParityDb
for f in ./crates/pallet-subspace/src/weights.rs ./crates/pallet-subspace/src/extensions/weights.rs; do
  sed -i '' -e 's/RocksDbWeight/ParityDbWeight/g' \
    -e "s/STEPS: \`50\`, REPEAT: \`20\`/STEPS: \`$STEPS\`, REPEAT: \`$REPEAT\`/" $f
done
