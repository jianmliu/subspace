//! PoC-2: tests of the refill pass's bookkeeping (pruning gate, replot interplay) without a plot

use super::*;
use crate::data_slots::tests::{MockNode, list_v2, live_list};
use crate::data_slots::{LIVE_SETS_DIR, live_set_path};
use crate::node_client::NodeClient;
use std::time::Duration;
use subspace_core_primitives::pieces::Record;
use subspace_core_primitives::segments::SegmentIndex;
use subspace_farmer_components::sector::SectorMetadata;

fn sector_metadata(sector_index: SectorIndex, plotted: bool) -> SectorMetadataChecksummed {
    let mut s_bucket_sizes = Box::new([0; Record::NUM_S_BUCKETS]);
    if plotted {
        s_bucket_sizes.iter_mut().for_each(|size| *size = 3);
    }
    SectorMetadataChecksummed::from(SectorMetadata {
        sector_index,
        pieces_in_sector: 20,
        s_bucket_sizes,
        history_size: HistorySize::from(SegmentIndex::ONE),
    })
}

/// Farming's dummy metadata for a problematic sector, as in `farming.rs`
fn dummy_metadata(sector_index: SectorIndex) -> SectorMetadataChecksummed {
    SectorMetadataChecksummed::from(SectorMetadata {
        sector_index,
        pieces_in_sector: 20,
        s_bucket_sizes: Box::new([0; Record::NUM_S_BUCKETS]),
        history_size: HistorySize::from(SegmentIndex::ZERO),
    })
}

/// Review item 5: kept lists are pruned only when every sector was accounted for
#[tokio::test]
async fn prune_waits_for_sectors_being_modified_or_appended() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    for version in 2..=5 {
        node.add_version(version, list_v2());
        node.activate(version);
        data_slots.refresh().await.unwrap();
    }
    let kept = || {
        (1..=5)
            .filter(|&version| live_set_path(&dir, version).exists())
            .collect::<Vec<_>>()
    };
    assert_eq!(kept(), vec![1, 2, 3, 4, 5]);

    let sectors_metadata = AsyncRwLock::new(vec![sector_metadata(0, true)]);
    let sectors_being_modified = AsyncRwLock::new(HashSet::new());
    let versions_in_use = HashSet::from([2]);

    // A sector appended after the pass counted sectors: its versions were not read
    sectors_metadata
        .write()
        .await
        .push(sector_metadata(1, true));
    assert!(
        !prune_live_sets(
            &data_slots,
            farm.path(),
            &sectors_metadata,
            &sectors_being_modified,
            1,
            &versions_in_use,
        )
        .await
    );
    assert_eq!(kept(), vec![1, 2, 3, 4, 5]);

    // A sector being plotted (or replotted) by another task
    sectors_being_modified.write().await.insert(1);
    assert!(
        !prune_live_sets(
            &data_slots,
            farm.path(),
            &sectors_metadata,
            &sectors_being_modified,
            2,
            &versions_in_use,
        )
        .await
    );
    assert_eq!(kept(), vec![1, 2, 3, 4, 5]);

    // Every sector accounted for
    sectors_being_modified.write().await.clear();
    assert!(
        prune_live_sets(
            &data_slots,
            farm.path(),
            &sectors_metadata,
            &sectors_being_modified,
            2,
            &versions_in_use,
        )
        .await
    );
    assert_eq!(kept(), vec![2, 4, 5]);
}

/// Review item 6: a sector farming found problematic is left to the replot
#[test]
fn refill_leaves_sectors_pending_replot_alone() {
    assert!(is_pending_replot(&dummy_metadata(3)));
    assert!(!is_pending_replot(&sector_metadata(3, true)));

    // Metadata replaced while a refill was encoding: the refill does not override it
    let before = sector_metadata(1, true).encode();
    let mut sectors_metadata = vec![sector_metadata(0, true), sector_metadata(1, true)];
    assert!(metadata_unchanged(&sectors_metadata, 1, &before));
    sectors_metadata[1] = dummy_metadata(1);
    assert!(!metadata_unchanged(&sectors_metadata, 1, &before));
    assert!(!metadata_unchanged(&sectors_metadata, 2, &before));
}
