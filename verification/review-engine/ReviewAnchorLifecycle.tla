----------------------- MODULE ReviewAnchorLifecycle -----------------------
EXTENDS Integers, FiniteSets

CONSTANTS
  MaxBlobs,
  AllowPrematureRelease,
  SkipRollbackCleanup

VARIABLES
  phase,
  status,
  git_ref_exists,
  git_ref_blob,
  catalog_persisted,
  catalog_blob,
  catalog_tombstoned,
  pending_blob,
  next_blob

vars == <<phase, status, git_ref_exists, git_ref_blob, catalog_persisted,
          catalog_blob, catalog_tombstoned, pending_blob, next_blob>>

Phases == {"Absent", "Staged", "Active", "FollowingEdit", "Tombstoned", "RefReleased"}
Statuses == {"None", "Open", "Outdated"}

Init ==
  /\ phase = "Absent"
  /\ status = "None"
  /\ git_ref_exists = FALSE
  /\ git_ref_blob = 0
  /\ catalog_persisted = FALSE
  /\ catalog_blob = 0
  /\ catalog_tombstoned = FALSE
  /\ pending_blob = 0
  /\ next_blob = 1

StageCapture ==
  /\ phase = "Absent"
  /\ next_blob <= MaxBlobs
  /\ phase' = "Staged"
  /\ git_ref_exists' = TRUE
  /\ git_ref_blob' = next_blob
  /\ next_blob' = next_blob + 1
  /\ UNCHANGED <<status, catalog_persisted, catalog_blob, catalog_tombstoned, pending_blob>>

PersistCaptureOk ==
  /\ phase = "Staged"
  /\ phase' = "Active"
  /\ status' = "Open"
  /\ catalog_persisted' = TRUE
  /\ catalog_blob' = git_ref_blob
  /\ UNCHANGED <<git_ref_exists, git_ref_blob, catalog_tombstoned, pending_blob, next_blob>>

PersistCaptureRollback ==
  /\ phase = "Staged"
  /\ phase' = "RefReleased"
  /\ status' = "None"
  /\ IF SkipRollbackCleanup
     THEN /\ git_ref_exists' = git_ref_exists
          /\ git_ref_blob' = git_ref_blob
     ELSE /\ git_ref_exists' = FALSE
          /\ git_ref_blob' = 0
  /\ catalog_persisted' = FALSE
  /\ catalog_blob' = 0
  /\ UNCHANGED <<catalog_tombstoned, pending_blob, next_blob>>

BeginFollowEdit ==
  /\ phase = "Active"
  /\ next_blob <= MaxBlobs
  /\ phase' = "FollowingEdit"
  /\ git_ref_blob' = next_blob
  /\ pending_blob' = next_blob
  /\ next_blob' = next_blob + 1
  /\ UNCHANGED <<status, git_ref_exists, catalog_persisted, catalog_blob, catalog_tombstoned>>

CommitFollowEditRemapped ==
  /\ phase = "FollowingEdit"
  /\ phase' = "Active"
  /\ status' = "Open"
  /\ catalog_blob' = pending_blob
  /\ pending_blob' = 0
  /\ UNCHANGED <<git_ref_exists, git_ref_blob, catalog_persisted, catalog_tombstoned, next_blob>>

CommitFollowEditOutdated ==
  /\ phase = "FollowingEdit"
  /\ phase' = "Active"
  /\ status' = "Outdated"
  /\ catalog_blob' = pending_blob
  /\ pending_blob' = 0
  /\ UNCHANGED <<git_ref_exists, git_ref_blob, catalog_persisted, catalog_tombstoned, next_blob>>

RollbackFollowEdit ==
  /\ phase = "FollowingEdit"
  /\ phase' = "Active"
  /\ git_ref_blob' = catalog_blob
  /\ pending_blob' = 0
  /\ UNCHANGED <<status, git_ref_exists, catalog_persisted, catalog_blob, catalog_tombstoned, next_blob>>

TombstoneFromActive ==
  /\ phase = "Active"
  /\ phase' = "Tombstoned"
  /\ catalog_tombstoned' = TRUE
  /\ UNCHANGED <<status, git_ref_exists, git_ref_blob, catalog_persisted, catalog_blob, pending_blob, next_blob>>

TombstoneFromFollowingEdit ==
  /\ phase = "FollowingEdit"
  /\ phase' = "Tombstoned"
  /\ catalog_tombstoned' = TRUE
  /\ git_ref_blob' = catalog_blob
  /\ pending_blob' = 0
  /\ UNCHANGED <<status, git_ref_exists, catalog_persisted, catalog_blob, next_blob>>

ReleaseTombstonedRef ==
  /\ phase = "Tombstoned"
  /\ phase' = "RefReleased"
  /\ git_ref_exists' = FALSE
  /\ git_ref_blob' = 0
  /\ UNCHANGED <<status, catalog_persisted, catalog_blob, catalog_tombstoned, pending_blob, next_blob>>

PrematureReleaseBug ==
  /\ AllowPrematureRelease
  /\ phase = "Active"
  /\ git_ref_exists = TRUE
  /\ git_ref_exists' = FALSE
  /\ git_ref_blob' = 0
  /\ UNCHANGED <<phase, status, catalog_persisted, catalog_blob, catalog_tombstoned, pending_blob, next_blob>>

Done ==
  /\ phase = "RefReleased"
  /\ UNCHANGED vars

Next ==
  \/ StageCapture
  \/ PersistCaptureOk
  \/ PersistCaptureRollback
  \/ BeginFollowEdit
  \/ CommitFollowEditRemapped
  \/ CommitFollowEditOutdated
  \/ RollbackFollowEdit
  \/ TombstoneFromActive
  \/ TombstoneFromFollowingEdit
  \/ ReleaseTombstonedRef
  \/ PrematureReleaseBug
  \/ Done

TypeOK ==
  /\ phase \in Phases
  /\ status \in Statuses
  /\ git_ref_exists \in BOOLEAN
  /\ git_ref_blob \in 0..MaxBlobs
  /\ catalog_persisted \in BOOLEAN
  /\ catalog_blob \in 0..MaxBlobs
  /\ catalog_tombstoned \in BOOLEAN
  /\ pending_blob \in 0..MaxBlobs
  /\ next_blob \in 1..(MaxBlobs + 1)

\* No leaked refs/vertebrae/threads/* after rollback or tombstone cleanup.
NoLeakedRefsAfterRollbackOrTombstone ==
  (phase = "RefReleased") => (~git_ref_exists /\ git_ref_blob = 0)

\* Active thread Git refs are never released prematurely.
NoPrematureRefRelease ==
  (catalog_persisted /\ ~catalog_tombstoned) => (git_ref_exists /\ git_ref_blob > 0)

\* At rest (Active or Tombstoned), the Git ref points to the cataloged blob.
RefBlobMatchesCatalogWhenResting ==
  (phase = "Active" \/ phase = "Tombstoned") => (git_ref_exists /\ git_ref_blob = catalog_blob)

=============================================================================
