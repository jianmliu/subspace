//! Real drand quicknet rounds (recorded in `aip/aip-2-analysis/drand_sp1/`) against the
//! quicknet key.

use sp_beacon::*;

fn load() -> Vec<(BeaconEntry, [u8; 32])> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../aip/aip-2-analysis/drand_sp1/quicknet_34537000_300.jsonl"
    );
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let sig: [u8; 48] = hex::decode(v["signature"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap();
            let rnd: [u8; 32] = hex::decode(v["randomness"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap();
            (
                BeaconEntry {
                    round: v["round"].as_u64().unwrap(),
                    signature: sig,
                },
                rnd,
            )
        })
        .collect()
}

#[test]
fn real_rounds_verify() {
    let entries = load();
    assert_eq!(entries.len(), 300);
    for (e, rnd) in &entries {
        assert_eq!(
            verify_entry(&QUICKNET.public_key, e),
            Ok(()),
            "round {}",
            e.round
        );
        assert_eq!(e.randomness(), *rnd);
    }
    let all: Vec<BeaconEntry> = entries.iter().map(|(e, _)| *e).collect();
    assert_eq!(verify_entries_batch(&QUICKNET.public_key, &all), Ok(()));
}

#[test]
fn forgeries_fail() {
    let entries: Vec<BeaconEntry> = load().into_iter().map(|(e, _)| e).collect();
    let e = entries[0];
    // wrong round
    let wrong_round = BeaconEntry {
        round: e.round + 1,
        ..e
    };
    assert_eq!(
        verify_entry(&QUICKNET.public_key, &wrong_round),
        Err(BeaconError::VerificationFailed)
    );
    // another round's valid signature
    let swapped = BeaconEntry {
        signature: entries[1].signature,
        ..e
    };
    assert_eq!(
        verify_entry(&QUICKNET.public_key, &swapped),
        Err(BeaconError::VerificationFailed)
    );
    // a corrupted signature, which no longer decodes to a subgroup point
    let mut bad = e;
    bad.signature[20] ^= 1;
    assert!(verify_entry(&QUICKNET.public_key, &bad).is_err());
    // wrong key
    let mut pk = QUICKNET.public_key;
    pk[50] ^= 1;
    assert!(verify_entry(&pk, &e).is_err());
    // one bad entry spoils a batch
    let mut batch = entries.clone();
    batch[150] = BeaconEntry {
        round: batch[150].round + 7,
        ..batch[150]
    };
    assert_eq!(
        verify_entries_batch(&QUICKNET.public_key, &batch),
        Err(BeaconError::VerificationFailed)
    );
    // two swapped signatures (a valid multiset of signatures on the wrong rounds) also fail
    let mut batch = entries;
    let s = batch[3].signature;
    batch[3].signature = batch[4].signature;
    batch[4].signature = s;
    assert_eq!(
        verify_entries_batch(&QUICKNET.public_key, &batch),
        Err(BeaconError::VerificationFailed)
    );
}
