//! SP1 guest: verify drand quicknet beacons (see verify.rs).
#![no_std]
#![no_main]
extern crate alloc;
mod verify;

sp1_zkvm::entrypoint!(main);

pub fn main() {
    let input = sp1_zkvm::io::read_vec();
    let (ok, digest) = verify::verify(&input);
    sp1_zkvm::io::commit(&ok);
    sp1_zkvm::io::commit(&digest);
}
