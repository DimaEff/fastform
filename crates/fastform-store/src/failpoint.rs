//! Crash-harness failpoints (`design/47 §10.2–10.3`).
//!
//! Production builds compile [`hit`] to an empty function. Under
//! `cfg(any(test, feature = "crash-harness"))` the first hit of each point is
//! counted; the crash binary additionally arms one point, and the armed hit
//! writes `READY <point>` and blocks on stdin until the harness kills the
//! process. Blocking is the point: the parent kills the child *at* the
//! declared durable boundary, never from a timer.

/// One declared durable boundary of `design/47 §10.3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum FailPoint {
    /// Install: before the archive is extracted into staging.
    BeforeStagingExtract,
    /// Install: after the extracted staging tree has been fsynced.
    AfterStagingExtractFsync,
    /// Install: before the tree is published into the content-addressed cache.
    BeforeTreePublish,
    /// Install: after the tree is published.
    AfterTreePublish,
    /// Install: after the compressed artifact and its metadata are published.
    AfterArtifactPublish,
    /// Boot: before the generation temp directory is written.
    BeforeGenerationTmpWrite,
    /// Boot: after the generation temp directory is fsynced.
    AfterGenerationTmpFsync,
    /// Boot: after the generation directory rename.
    AfterGenerationRename,
    /// Boot: before the durable trial is written.
    BeforeTrialWrite,
    /// Boot: after the durable trial is written.
    AfterTrialWrite,
    /// Boot: before `current` is swapped to the trial target.
    BeforeCurrentSwap,
    /// Boot: after `current` is swapped to the trial target.
    AfterCurrentSwap,
    /// Boot: after the boot state machine has produced its report.
    AfterBootReturn,
    /// Abort: after the crash counter is written at the threshold.
    AfterAbortCounterWrite,
    /// Commit: before the committed boot marker is written.
    BeforeCommitMarker,
    /// Commit: after the committed boot marker is written.
    AfterCommitMarker,
    /// Commit: before the last-good pointer is written.
    BeforeLastGoodPointer,
    /// Commit: after the last-good pointer is written.
    AfterLastGoodPointer,
    /// GC: before the tombstone file is written.
    BeforeGcTombstoneWrite,
    /// GC: after the planned deletions were executed.
    AfterGcDelete,
    /// Rollback: after the config snapshot is restored.
    AfterRollbackConfigRestore,
    /// Rollback: after the lock snapshot is restored.
    AfterRollbackLockRestore,
    /// Rollback: after the rollback trial is written.
    AfterRollbackTrialWrite,
    /// Release: after the release journal is written.
    AfterReleaseJournalWrite,
    /// Rollback: after `quarantine_after` is made durable.
    AfterRollbackQuarantineWrite,
    /// Release: after the quarantine decision is written.
    AfterReleaseDecisionWrite,
    /// Quarantine: after the quarantine journal is written.
    AfterQuarantineJournalWrite,
    /// Abort: after the automatic quarantine write.
    AfterAutoQuarantineWrite,
    /// Disable: after the disable decision is written.
    AfterDisableDecisionWrite,
    /// Quarantine: after the quarantine decision is written.
    AfterQuarantineDecisionWrite,
}

#[cfg_attr(
    not(any(test, feature = "crash-harness")),
    allow(
        dead_code,
        reason = "names and the full list are consumed only by the crash harness"
    )
)]
impl FailPoint {
    /// Every declared point, in `design/47 §10.3` order.
    pub(crate) const ALL: [Self; 30] = [
        Self::BeforeStagingExtract,
        Self::AfterStagingExtractFsync,
        Self::BeforeTreePublish,
        Self::AfterTreePublish,
        Self::AfterArtifactPublish,
        Self::BeforeGenerationTmpWrite,
        Self::AfterGenerationTmpFsync,
        Self::AfterGenerationRename,
        Self::BeforeTrialWrite,
        Self::AfterTrialWrite,
        Self::BeforeCurrentSwap,
        Self::AfterCurrentSwap,
        Self::AfterBootReturn,
        Self::AfterAbortCounterWrite,
        Self::BeforeCommitMarker,
        Self::AfterCommitMarker,
        Self::BeforeLastGoodPointer,
        Self::AfterLastGoodPointer,
        Self::BeforeGcTombstoneWrite,
        Self::AfterGcDelete,
        Self::AfterRollbackConfigRestore,
        Self::AfterRollbackLockRestore,
        Self::AfterRollbackTrialWrite,
        Self::AfterReleaseJournalWrite,
        Self::AfterRollbackQuarantineWrite,
        Self::AfterReleaseDecisionWrite,
        Self::AfterQuarantineJournalWrite,
        Self::AfterAutoQuarantineWrite,
        Self::AfterDisableDecisionWrite,
        Self::AfterQuarantineDecisionWrite,
    ];

    /// The stable CSV/CLI name of the point.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::BeforeStagingExtract => "BeforeStagingExtract",
            Self::AfterStagingExtractFsync => "AfterStagingExtractFsync",
            Self::BeforeTreePublish => "BeforeTreePublish",
            Self::AfterTreePublish => "AfterTreePublish",
            Self::AfterArtifactPublish => "AfterArtifactPublish",
            Self::BeforeGenerationTmpWrite => "BeforeGenerationTmpWrite",
            Self::AfterGenerationTmpFsync => "AfterGenerationTmpFsync",
            Self::AfterGenerationRename => "AfterGenerationRename",
            Self::BeforeTrialWrite => "BeforeTrialWrite",
            Self::AfterTrialWrite => "AfterTrialWrite",
            Self::BeforeCurrentSwap => "BeforeCurrentSwap",
            Self::AfterCurrentSwap => "AfterCurrentSwap",
            Self::AfterBootReturn => "AfterBootReturn",
            Self::AfterAbortCounterWrite => "AfterAbortCounterWrite",
            Self::BeforeCommitMarker => "BeforeCommitMarker",
            Self::AfterCommitMarker => "AfterCommitMarker",
            Self::BeforeLastGoodPointer => "BeforeLastGoodPointer",
            Self::AfterLastGoodPointer => "AfterLastGoodPointer",
            Self::BeforeGcTombstoneWrite => "BeforeGcTombstoneWrite",
            Self::AfterGcDelete => "AfterGcDelete",
            Self::AfterRollbackConfigRestore => "AfterRollbackConfigRestore",
            Self::AfterRollbackLockRestore => "AfterRollbackLockRestore",
            Self::AfterRollbackTrialWrite => "AfterRollbackTrialWrite",
            Self::AfterReleaseJournalWrite => "AfterReleaseJournalWrite",
            Self::AfterRollbackQuarantineWrite => "AfterRollbackQuarantineWrite",
            Self::AfterReleaseDecisionWrite => "AfterReleaseDecisionWrite",
            Self::AfterQuarantineJournalWrite => "AfterQuarantineJournalWrite",
            Self::AfterAutoQuarantineWrite => "AfterAutoQuarantineWrite",
            Self::AfterDisableDecisionWrite => "AfterDisableDecisionWrite",
            Self::AfterQuarantineDecisionWrite => "AfterQuarantineDecisionWrite",
        }
    }

    /// Parses a CLI/CSV name.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|point| point.name() == name)
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// Counts the first hit of every point in one test thread.
#[cfg(test)]
mod counters {
    use std::cell::RefCell;

    use super::FailPoint;

    thread_local! {
        static HITS: RefCell<[u64; 30]> = const { RefCell::new([0; 30]) };
    }

    /// Records a hit; returns `true` when this is the first one.
    pub(super) fn record(point: FailPoint) -> bool {
        HITS.with(|hits| {
            let mut hits = hits.borrow_mut();
            let count = &mut hits[point.index()];
            let first = *count == 0;
            if first {
                *count = 1;
            }
            first
        })
    }

    /// The in-thread counter of one point.
    pub(super) fn get(point: FailPoint) -> u64 {
        HITS.with(|hits| hits.borrow()[point.index()])
    }

    /// Clears the counter, so the next hit counts as the first.
    #[cfg_attr(
        not(feature = "crash-harness"),
        allow(dead_code, reason = "`arm` exists only in a crash-harness build")
    )]
    pub(super) fn reset(point: FailPoint) {
        HITS.with(|hits| hits.borrow_mut()[point.index()] = 0);
    }
}

/// Counts first hits in a crash-harness build.
#[cfg(all(not(test), feature = "crash-harness"))]
mod counters {
    use std::sync::atomic::AtomicU64;

    use super::FailPoint;

    static HITS: [AtomicU64; 30] = [
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
    ];

    /// Records a hit; returns `true` when this is the first one.
    pub(super) fn record(point: FailPoint) -> bool {
        HITS[point.index()].compare_exchange(
            0,
            1,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        ) == Ok(0)
    }

    /// Whether the point was reached at least once.
    pub(super) fn get(point: FailPoint) -> u64 {
        HITS[point.index()].load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Clears the counter, so the next hit counts as the first.
    pub(super) fn reset(point: FailPoint) {
        HITS[point.index()].store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Whether `point` was reached in this process.
#[cfg(feature = "crash-harness")]
pub(crate) fn was_hit(point: FailPoint) -> bool {
    counters::get(point) > 0
}

/// Arms one point for the crash binary (`cfg(test)` builds never arm).
#[cfg(feature = "crash-harness")]
pub(crate) fn arm(point: FailPoint) {
    // Seeding runs install before the harness arms its point; clear the
    // process-global counter so the operation's own hit is the first one.
    counters::reset(point);
    ARMED.store(point as u8, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "crash-harness")]
static ARMED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Reaches `point`. A production build compiles this away.
#[cfg(any(test, feature = "crash-harness"))]
#[cfg_attr(
    not(feature = "crash-harness"),
    allow(
        clippy::needless_return,
        reason = "the blocking block after the early return is feature-only"
    )
)]
pub(crate) fn hit(point: FailPoint) {
    if !counters::record(point) {
        return;
    }
    #[cfg(feature = "crash-harness")]
    {
        if ARMED.load(std::sync::atomic::Ordering::SeqCst) != point as u8 {
            return;
        }
        announce_and_block(point);
    }
}

/// Writes `READY <point>` through `Write` and blocks on stdin.
#[cfg(feature = "crash-harness")]
fn announce_and_block(point: FailPoint) {
    use std::io::{Read, Write};

    let mut stdout = std::io::stdout();
    // `forbidden_api` bans `println!` in `src/`; the protocol wants raw bytes.
    let _ = writeln!(stdout, "READY {}", point.name());
    let _ = stdout.flush();
    let mut sink = [0u8; 1];
    let _ = std::io::stdin().read(&mut sink);
}

/// Production no-op.
#[cfg(not(any(test, feature = "crash-harness")))]
#[inline]
pub(crate) fn hit(_point: FailPoint) {}

#[cfg(test)]
mod tests {
    use super::FailPoint;

    #[test]
    fn every_failpoint_hit_once() {
        for point in FailPoint::ALL {
            let before = super::counters::get(point);
            super::hit(point);
            assert_eq!(super::counters::get(point), before + 1, "{point:?}");
            super::hit(point);
            assert_eq!(
                super::counters::get(point),
                before + 1,
                "{point:?}: hit is idempotent by counter"
            );
        }
    }

    #[test]
    fn point_names_are_unique_and_round_trip() {
        let mut names: Vec<&str> = FailPoint::ALL.iter().map(|point| point.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), FailPoint::ALL.len());
        for point in FailPoint::ALL {
            assert_eq!(FailPoint::from_name(point.name()), Some(point));
        }
        assert_eq!(FailPoint::from_name("NoSuchPoint"), None);
    }
}
