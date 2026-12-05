//! SP1 guest: the same verifier as ../program, built against SP1's patched bls12_381.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../program/src/verify.rs"]
mod verify;

sp1_zkvm::entrypoint!(main);

pub fn main() {
    let input = sp1_zkvm::io::read_vec();
    let (ok, digest) = verify::verify(&input);
    sp1_zkvm::io::commit(&ok);
    sp1_zkvm::io::commit(&digest);
}
