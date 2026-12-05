//! Execute the VDF verification guest in SP1's executor and report its cost.
//!
//! Usage: vdf-verify-script GUEST_ELF TRACE.bin
use sp1_sdk::{Elf, Prover, ProverClient, SP1Stdin};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let elf = Elf::from(std::fs::read(&args[1]).expect("read ELF"));
    let trace = std::fs::read(&args[2]).expect("read trace");
    let mut stdin = SP1Stdin::new();
    stdin.write_vec(trace);
    let client = ProverClient::builder().cpu().build().await;
    let (mut pv, report) = client.execute(elf, stdin).await.expect("execution failed");
    println!("guest exit code: {}", report.exit_code);
    if report.exit_code == 0 {
        let ok = pv.read::<bool>();
        let digest = pv.read::<[u8; 32]>();
        println!("verified: {ok}");
        println!("statement digest: {}", digest.iter().map(|b| format!("{b:02x}")).collect::<String>());
    } else {
        println!("verified: false (guest rejected the input)");
    }
    println!("instructions: {}", report.total_instruction_count());
    println!("syscalls: {}", report.total_syscall_count());
    println!("gas: {:?}", report.gas());
    let mut sys: Vec<_> = report.syscall_counts.iter().filter(|(_, c)| **c > 0).collect();
    sys.sort_by_key(|(_, c)| std::cmp::Reverse(**c));
    for (code, count) in sys.iter().take(8) {
        println!("  syscall {code:?}: {count}");
    }
}
