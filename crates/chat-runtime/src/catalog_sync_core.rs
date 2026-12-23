//! Pure, zero-dependency catalog entry merge core.
//!
//! Extracted to Lean 4 via `cargo-hax` (`verification/catalog-sync/`) to prove:
//! 1. Tombstone monotonicity: once either local or remote is tombstoned
//!    (`deleted == true`), `merge_entry` always produces a tombstoned entry.
//! 2. Idempotency: `merge_entry(a, a) == a` and
//!    `merge_entry(merge_entry(a, b), b) == merge_entry(a, b)`.

/// Minimal catalog entry state for pure CRDT-style merge proofs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CatalogEntryCore {
    pub revision: u64,
    pub deleted: bool,
    pub project_slot: u64,
}

/// Merge a local and remote catalog entry with tombstone monotonicity and
/// join-semilattice idempotency.
pub fn merge_entry(local: CatalogEntryCore, remote: CatalogEntryCore) -> CatalogEntryCore {
    let deleted = local.deleted || remote.deleted;
    let (revision, project_slot) = if remote.revision > local.revision {
        (remote.revision, remote.project_slot)
    } else if local.revision > remote.revision {
        (local.revision, local.project_slot)
    } else {
        let project_slot = if local.project_slot >= remote.project_slot {
            local.project_slot
        } else {
            remote.project_slot
        };
        (local.revision, project_slot)
    };

    CatalogEntryCore {
        revision,
        deleted,
        project_slot,
    }
}
