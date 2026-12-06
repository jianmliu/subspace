use crate::mock::*;
use crate::pallet::*;
use frame_support::{BoundedVec, assert_noop, assert_ok};
use sp_core::H256;
use std::collections::BTreeMap;

fn profile(owner: u8, provider: u8) -> IndependenceProfile {
    IndependenceProfile {
        beneficial_owner: H256([owner; 32]),
        provider: H256([provider; 32]),
        jurisdiction: H256([0; 32]),
    }
}

fn register(account: u64, bond: Balance, owner: u8, provider: u8, price: Balance) {
    assert_ok!(DataDomain::register(
        RuntimeOrigin::signed(account),
        bond,
        profile(owner, provider),
        BoundedVec::truncate_from(b"http://op".to_vec()),
        price
    ));
}

fn coms(n: usize, salt: u8) -> Vec<[u8; 48]> {
    (0..n)
        .map(|i| {
            let mut c = [salt; 48];
            c[..4].copy_from_slice(&(i as u32).to_le_bytes());
            c
        })
        .collect()
}

/// Creates an object of `records` records (full size) for `who`.
fn create(
    who: u64,
    key: u8,
    kind: ObjectKind<u64>,
    records: usize,
    var: Balance,
    eras: u32,
) -> ObjectId {
    let id = NextObjectId::<Test>::get();
    assert_ok!(DataDomain::create(
        RuntimeOrigin::signed(who),
        H256([key; 32]),
        kind,
        coms(records, key),
        records as u64 * 1_015_808,
        var,
        eras,
        who
    ));
    id
}

fn receipts(object: ObjectId) {
    for r in Objects::<Test>::get(object).unwrap().replicas.iter() {
        let owner = Operators::<Test>::get(r.operator).unwrap().owner;
        assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner), object));
    }
}

#[test]
fn lifecycle_lease_and_release() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        for a in 1..=5u64 {
            register(a, 100_000, a as u8, a as u8, 10);
        }
        let writer = 10;
        let before = Balances::free_balance(writer);
        // 2 records (about 1.94 MiB -> 2 MiB), value at risk 3,000, 4 eras
        let o = create(writer, 1, ObjectKind::Mutable, 2, 3_000, 4);
        let obj = Objects::<Test>::get(o).unwrap();
        assert_eq!(obj.replicas.len(), 3);
        // lease = 3 replicas × 10 × 2 MiB × 4 eras
        assert_eq!(obj.lease_left, 240);
        assert_eq!(Balances::free_balance(writer), before - 240);
        // reservation = ceil(3,000 × 2 / 3) = 2,000 per replica; cap ≥ value at risk
        assert!(obj.replicas.iter().all(|r| r.reserved == 2_000));
        assert!(DataDomain::cap(&obj) >= 3_000);
        for r in obj.replicas.iter() {
            assert_eq!(Operators::<Test>::get(r.operator).unwrap().reserved, 2_000);
        }
        assert!(matches!(obj.state, ObjectState::Pending { .. }));
        // a non-assigned operator cannot submit a receipt
        let outsider = (0..5)
            .find(|i| !obj.replicas.iter().any(|r| r.operator == *i))
            .unwrap();
        let outsider_owner = Operators::<Test>::get(outsider).unwrap().owner;
        assert_noop!(
            DataDomain::receipt(RuntimeOrigin::signed(outsider_owner), o),
            Error::<Test>::NotAssigned
        );
        receipts(o);
        assert!(matches!(
            Objects::<Test>::get(o).unwrap().state,
            ObjectState::Live { since: 1 }
        ));
        // after one era, each replica has earned 10 × 2 = 20
        System::set_block_number(101);
        let owner0 = Operators::<Test>::get(obj.replicas[0].operator)
            .unwrap()
            .owner;
        let b0 = Balances::free_balance(owner0);
        assert_ok!(DataDomain::claim(RuntimeOrigin::signed(99), o));
        assert_eq!(Balances::free_balance(owner0), b0 + 20);
        assert_eq!(Objects::<Test>::get(o).unwrap().lease_left, 180);
        // claiming again in the same block pays nothing
        assert_ok!(DataDomain::claim(RuntimeOrigin::signed(99), o));
        assert_eq!(Balances::free_balance(owner0), b0 + 20);
        // halfway through era 2, the owner releases: replicas get 10 more, the writer the rest
        System::set_block_number(151);
        let w = Balances::free_balance(writer);
        assert_noop!(
            DataDomain::release(RuntimeOrigin::signed(99), o),
            Error::<Test>::CannotReleaseYet
        );
        assert_ok!(DataDomain::release(RuntimeOrigin::signed(writer), o));
        assert_eq!(Balances::free_balance(owner0), b0 + 30);
        assert_eq!(Balances::free_balance(writer), w + 150);
        for r in obj.replicas.iter() {
            let op = Operators::<Test>::get(r.operator).unwrap();
            assert_eq!(op.reserved, 0);
            assert_eq!(op.replicas_held, 0);
        }
        assert_eq!(
            Handles::<Test>::get(DataDomain::handle(&writer, &H256([1; 32]))),
            None
        );
    });
}

#[test]
fn lease_runs_out() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        for a in 1..=3u64 {
            register(a, 100_000, a as u8, a as u8, 7);
        }
        let o = create(
            10,
            1,
            ObjectKind::Sealed(ReleaseCondition::OnRelease),
            1,
            100,
            2,
        );
        receipts(o);
        System::set_block_number(1_000);
        // anyone may release once the lease is over; everything was earned, nothing refunded
        assert_ok!(DataDomain::release(RuntimeOrigin::signed(99), o));
        assert_eq!(Objects::<Test>::get(o).unwrap().lease_left, 0);
        let op = Operators::<Test>::get(0).unwrap();
        assert_eq!(
            Balances::free_balance(op.owner),
            1_000_000_000 - 100_000 + 7 * 2
        );
    });
}

#[test]
fn independence_is_enforced() {
    new_test_ext(40, 1_000_000_000).execute_with(|| {
        // owners 1 and 2 run several operators each; providers repeat too
        let layout = [
            (1, 1),
            (1, 2),
            (1, 3),
            (2, 4),
            (2, 5),
            (3, 1),
            (4, 6),
            (5, 7),
            (6, 6),
        ];
        for (i, (owner, provider)) in layout.iter().enumerate() {
            register(
                i as u64 + 1,
                50_000 + 10_000 * i as u128,
                *owner,
                *provider,
                1,
            );
        }
        for k in 0..60u8 {
            System::set_block_number(u64::from(k) + 2);
            let o = create(30, k, ObjectKind::Mutable, 1, 10, 1);
            let obj = Objects::<Test>::get(o).unwrap();
            let profiles: Vec<IndependenceProfile> = obj
                .replicas
                .iter()
                .map(|r| Operators::<Test>::get(r.operator).unwrap().profile)
                .collect();
            for a in 0..profiles.len() {
                for b in a + 1..profiles.len() {
                    assert_ne!(profiles[a].beneficial_owner, profiles[b].beneficial_owner);
                    assert_ne!(profiles[a].provider, profiles[b].provider);
                }
            }
        }
    });
}

#[test]
fn not_enough_independent_bond() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        // three operators, but two share an owner
        register(1, 100_000, 1, 1, 1);
        register(2, 100_000, 1, 2, 1);
        register(3, 100_000, 2, 3, 1);
        assert_noop!(
            DataDomain::create(
                RuntimeOrigin::signed(10),
                H256([1; 32]),
                ObjectKind::Mutable,
                coms(1, 1),
                1_000,
                10,
                1,
                10
            ),
            Error::<Test>::NotEnoughEligibleOperators
        );
        // independent but too little free bond for the reservation
        register(4, 1_000, 3, 4, 1);
        assert_noop!(
            DataDomain::create(
                RuntimeOrigin::signed(10),
                H256([1; 32]),
                ObjectKind::Mutable,
                coms(1, 1),
                1_000,
                3_000,
                1,
                10
            ),
            Error::<Test>::NotEnoughEligibleOperators
        );
    });
}

#[test]
fn bonds_exit_and_withdraw() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        for a in 1..=3u64 {
            register(a, 10_000, a as u8, a as u8, 1);
        }
        assert_noop!(
            DataDomain::register(
                RuntimeOrigin::signed(4),
                999,
                profile(9, 9),
                BoundedVec::new(),
                1
            ),
            Error::<Test>::BondTooLow
        );
        let o = create(10, 1, ObjectKind::Mutable, 1, 6_000, 1); // reservation 4,000 each
        receipts(o);
        // only free bond can be withdrawn, and the minimum stays
        assert_noop!(
            DataDomain::bond_less(RuntimeOrigin::signed(1), 6_001),
            Error::<Test>::InsufficientFreeBond
        );
        assert_ok!(DataDomain::bond_less(RuntimeOrigin::signed(1), 5_000));
        assert_eq!(TotalFreeBond::<Test>::get(), 3 * 6_000 - 5_000);
        // exit: no new assignments; withdraw only when no replicas are held
        assert_noop!(
            DataDomain::withdraw(RuntimeOrigin::signed(1)),
            Error::<Test>::ExitNotRequested
        );
        assert_ok!(DataDomain::request_exit(RuntimeOrigin::signed(1)));
        assert_noop!(
            DataDomain::withdraw(RuntimeOrigin::signed(1)),
            Error::<Test>::OperatorHoldsReplicas
        );
        assert_ok!(DataDomain::release(RuntimeOrigin::signed(10), o));
        assert_noop!(
            DataDomain::withdraw(RuntimeOrigin::signed(1)),
            Error::<Test>::ExitDelayNotPassed
        );
        System::set_block_number(System::block_number() + 20);
        let b = Balances::free_balance(1);
        assert_ok!(DataDomain::withdraw(RuntimeOrigin::signed(1)));
        assert_eq!(Balances::free_balance(1), b + 5_000);
        assert_eq!(TotalFreeBond::<Test>::get(), 2 * 10_000);
    });
}

#[test]
fn mutable_update_and_sealed_at_height() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        for a in 1..=4u64 {
            register(a, 100_000, a as u8, a as u8, 1);
        }
        let v1 = create(10, 1, ObjectKind::Mutable, 1, 100, 10);
        receipts(v1);
        let handle = DataDomain::handle(&10, &H256([1; 32]));
        assert_ok!(DataDomain::update(
            RuntimeOrigin::signed(10),
            H256([1; 32]),
            coms(2, 9),
            2 * 1_015_808,
            10
        ));
        let v2 = v1 + 1;
        assert_eq!(Objects::<Test>::get(v2).unwrap().version, 2);
        assert_eq!(Handles::<Test>::get(handle), Some(v1)); // moves only when v2 is Live
        receipts(v2);
        assert_eq!(Handles::<Test>::get(handle), Some(v2));
        assert_eq!(
            Objects::<Test>::get(v1).unwrap().state,
            ObjectState::Released
        );

        let s = create(
            10,
            2,
            ObjectKind::Sealed(ReleaseCondition::AtHeight(500)),
            1,
            100,
            100,
        );
        receipts(s);
        assert_noop!(
            DataDomain::release(RuntimeOrigin::signed(10), s),
            Error::<Test>::CannotReleaseYet
        );
        assert_noop!(
            DataDomain::update(RuntimeOrigin::signed(10), H256([2; 32]), coms(1, 3), 100, 1),
            Error::<Test>::NotMutable
        );
        System::set_block_number(500);
        assert_ok!(DataDomain::release(RuntimeOrigin::signed(77), s));
    });
}

#[test]
fn cancel_after_deadline() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        for a in 1..=3u64 {
            register(a, 100_000, a as u8, a as u8, 5);
        }
        let before = Balances::free_balance(10);
        let o = create(10, 1, ObjectKind::Mutable, 1, 100, 3);
        assert_noop!(
            DataDomain::cancel_expired(RuntimeOrigin::signed(99), o),
            Error::<Test>::DeadlineNotPassed
        );
        System::set_block_number(52);
        assert_ok!(DataDomain::cancel_expired(RuntimeOrigin::signed(99), o));
        assert_eq!(Balances::free_balance(10), before);
        assert_eq!(Operators::<Test>::get(0).unwrap().reserved, 0);
    });
}

#[test]
fn size_and_records_must_match() {
    new_test_ext(20, 1_000_000_000).execute_with(|| {
        for a in 1..=3u64 {
            register(a, 100_000, a as u8, a as u8, 1);
        }
        assert_noop!(
            DataDomain::create(
                RuntimeOrigin::signed(10),
                H256([1; 32]),
                ObjectKind::Mutable,
                coms(2, 1),
                1_015_808,
                1,
                1,
                10
            ),
            Error::<Test>::SizeMismatch
        );
        assert_noop!(
            DataDomain::create(
                RuntimeOrigin::signed(10),
                H256([1; 32]),
                ObjectKind::Mutable,
                vec![],
                0,
                1,
                1,
                10
            ),
            Error::<Test>::EmptyObject
        );
    });
}

#[test]
fn merkle_root_matches_sp_data_domain() {
    for n in [1usize, 2, 7, 4096] {
        let c = coms(n, 3);
        assert_eq!(crate::merkle::root(&c), sp_data_domain::merkle::root(&c));
    }
}

#[test]
fn fenwick_sampling_is_proportional_to_free_bond() {
    new_test_ext(40, 1_000_000_000).execute_with(|| {
        let bonds = [1_000u128, 2_000, 3_000, 4_000, 10_000];
        for (i, b) in bonds.iter().enumerate() {
            register(i as u64 + 1, *b, i as u8, i as u8, 1);
        }
        let total: u128 = bonds.iter().sum();
        assert_eq!(TotalFreeBond::<Test>::get(), total);
        // every target in [0, total) maps to the operator owning that interval
        let mut counts = BTreeMap::<u32, u128>::new();
        for x in (0..total).step_by(7) {
            *counts.entry(DataDomain::tree_find(x)).or_default() += 1;
        }
        for (i, b) in bonds.iter().enumerate() {
            let expected = b / 7;
            let got = counts[&(i as u32)];
            assert!(
                got.abs_diff(expected) <= 1,
                "operator {i}: {got} vs {expected}"
            );
        }
    });
}

#[test]
fn create_cost_does_not_grow_with_scale() {
    // Wall time of `create` with few operators and objects, then with many.
    fn avg_create(n_ops: u64, n_existing: u64) -> f64 {
        let mut ext = new_test_ext(n_ops + 10, 1_000_000_000_000);
        ext.execute_with(|| {
            for a in 1..=n_ops {
                let p = IndependenceProfile {
                    beneficial_owner: H256::from_low_u64_be(a),
                    provider: H256::from_low_u64_be(a + 1_000_000),
                    jurisdiction: H256::zero(),
                };
                assert_ok!(DataDomain::register(
                    RuntimeOrigin::signed(a),
                    1_000_000,
                    p,
                    BoundedVec::new(),
                    1
                ));
            }
            for k in 0..n_existing {
                System::set_block_number(k + 2);
                assert_ok!(DataDomain::create(
                    RuntimeOrigin::signed(n_ops + 1),
                    H256::from_low_u64_be(k),
                    ObjectKind::Mutable,
                    coms(1, 1),
                    1_000,
                    10,
                    1,
                    n_ops + 1
                ));
            }
            let start = std::time::Instant::now();
            for k in 0..300u64 {
                System::set_block_number(n_existing + k + 2);
                assert_ok!(DataDomain::create(
                    RuntimeOrigin::signed(n_ops + 2),
                    H256::from_low_u64_be(k),
                    ObjectKind::Mutable,
                    coms(1, 1),
                    1_000,
                    10,
                    1,
                    n_ops + 2
                ));
            }
            start.elapsed().as_secs_f64() / 300.0
        })
    }
    let small = avg_create(10, 0);
    let large = avg_create(2_000, 20_000);
    println!(
        "create: {:.1} µs with 10 operators and no objects; {:.1} µs with 2,000 operators and 20,000 objects",
        small * 1e6,
        large * 1e6
    );
    assert!(large < small * 4.0, "{small} vs {large}");
}
