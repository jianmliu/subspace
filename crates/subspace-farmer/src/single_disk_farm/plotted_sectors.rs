use crate::farm::{FarmError, PlottedSectors};
use async_lock::RwLock as AsyncRwLock;
use async_trait::async_trait;
use futures::{Stream, StreamExt, stream};
use std::sync::Arc;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::sectors::SectorId;
use subspace_farmer_components::FarmerProtocolInfo;
use subspace_farmer_components::plotting::{PlottedSector, history_piece_indices};
use subspace_farmer_components::sector::SectorMetadataChecksummed;

/// Getter for single disk plotted sectors
#[derive(Debug)]
pub struct SingleDiskPlottedSectors {
    pub(super) public_key: PublicKey,
    pub(super) pieces_in_sector: u16,
    pub(super) farmer_protocol_info: FarmerProtocolInfo,
    /// PoC-2: `H`; only history slots (offsets below it) hold archived history pieces
    pub(super) history_slots: u16,
    pub(super) sectors_metadata: Arc<AsyncRwLock<Vec<SectorMetadataChecksummed>>>,
}

#[async_trait]
impl PlottedSectors for SingleDiskPlottedSectors {
    async fn get(
        &self,
    ) -> Result<
        Box<dyn Stream<Item = Result<PlottedSector, FarmError>> + Unpin + Send + '_>,
        FarmError,
    > {
        let public_key_hash = self.public_key.hash();
        let num_sectors = self.sectors_metadata.read().await.len();
        // Sector metadata is cloned one at a time as the stream is consumed rather than all of it
        // upfront, sectors are never removed, so all of them up to `num_sectors` will be found
        Ok(Box::new(Box::pin(
            stream::iter((0..).zip(0..num_sectors)).filter_map(
                move |(sector_index, index)| async move {
                    let sector_metadata = self.sectors_metadata.read().await.get(index)?.clone();

                    let sector_id =
                        SectorId::new(public_key_hash, sector_index, sector_metadata.history_size);

                    // PoC-2: history pieces at offsets below `H`, drawn over `H`; data slots hold
                    // no archived history piece
                    let piece_indexes = history_piece_indices(
                        &sector_id,
                        &FarmerProtocolInfo {
                            history_size: sector_metadata.history_size,
                            ..self.farmer_protocol_info
                        },
                        self.pieces_in_sector,
                        self.history_slots,
                    );

                    Some(Ok(PlottedSector {
                        sector_id,
                        sector_index,
                        sector_metadata,
                        piece_indexes,
                    }))
                },
            ),
        )))
    }
}
