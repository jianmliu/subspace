//! `benchmark pallet` for `subspace-test-runtime` (PoC-5): `frame_benchmarking_cli::PalletCmd`
//! over the test runtime's Wasm, which has no node binary of its own.
//!
//! It takes `subspace-node benchmark pallet`'s arguments. Unless `--runtime` is given, it runs
//! the Wasm this binary was built with (`subspace_test_runtime::WASM_BINARY`, built with
//! `runtime-benchmarks`), from empty storage (`--genesis-builder=none`) unless told otherwise;
//! the benchmarks set up every state they need. See `scripts/poc5-runtime-benchmark.sh`.

use clap::Parser;
use frame_benchmarking_cli::PalletCmd;
use sp_runtime::traits::BlakeTwo256;
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().collect();
    let given = |name: &str| {
        args.iter()
            .any(|a| a == name || a.starts_with(&format!("{name}=")))
    };
    if !given("--genesis-builder") {
        args.push("--genesis-builder=none".into());
    }
    let mut cmd = PalletCmd::parse_from(args);
    // Kept until the benchmarks have run
    let mut wasm = tempfile::Builder::new()
        .prefix("subspace_test_runtime")
        .suffix(".wasm")
        .tempfile()?;
    if cmd.runtime.is_none() {
        let code = subspace_test_runtime::WASM_BINARY
            .ok_or("built without the Wasm runtime (SKIP_WASM_BUILD)")?;
        wasm.write_all(code)?;
        wasm.flush()?;
        cmd.runtime = Some(wasm.path().to_path_buf());
    }
    cmd.run_with_spec::<BlakeTwo256, subspace_service::HostFunctions>(None)?;
    Ok(())
}
