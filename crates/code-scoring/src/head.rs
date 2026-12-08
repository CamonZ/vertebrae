//! The classifier heads the model ships, and what each one judges.

/// The unit a head reads: its prompt task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnitKind {
    Block,
    Hunk,
    Diff,
    File,
    Function,
    TestPair,
}

/// What a head judges, which decides where it may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    /// What code is and does (hunks, blocks): any code, generated or not.
    Neutral,
    /// Production design smells.
    Design,
    /// Test quality: only actual tests.
    Test,
}

/// In manifest order, which is also the order scores report them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Head {
    BlockForm,
    BlockSubject,
    BlockFlags,
    HunkDoing,
    HunkImportance,
    AposdDiff,
    AposdFile,
    AposdFn,
    TestQuality,
    ConcurrencyAndActors,
    ResilienceAndObservability,
    TypeAndDomain,
    ArchitectureAndDdd,
    DistributedAndOtp,
    TestCaseQuality,
    TestPairQuality,
}

pub(crate) struct Spec {
    pub name: &'static str,
    /// Its labels' key in the manifest.
    pub key: &'static str,
    pub kind: UnitKind,
    pub softmax: bool,
    /// Every model has it; others are optional.
    pub required: bool,
    pub family: Family,
}

impl Head {
    pub(crate) const ALL: [Self; 16] = [
        Self::BlockForm,
        Self::BlockSubject,
        Self::BlockFlags,
        Self::HunkDoing,
        Self::HunkImportance,
        Self::AposdDiff,
        Self::AposdFile,
        Self::AposdFn,
        Self::TestQuality,
        Self::ConcurrencyAndActors,
        Self::ResilienceAndObservability,
        Self::TypeAndDomain,
        Self::ArchitectureAndDdd,
        Self::DistributedAndOtp,
        Self::TestCaseQuality,
        Self::TestPairQuality,
    ];

    #[expect(
        clippy::too_many_lines,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(crate) const fn spec(self) -> Spec {
        use Family::{Design, Neutral, Test};
        use UnitKind::{Block, Diff, File, Function, Hunk, TestPair};
        let (name, key, kind, softmax, required, family) = match self {
            Self::BlockForm => ("block_form", "form", Block, true, true, Neutral),
            Self::BlockSubject => ("block_subject", "subject", Block, true, true, Neutral),
            Self::BlockFlags => ("block_flags", "block_flags", Block, false, true, Neutral),
            Self::HunkDoing => ("hunk_doing", "doing", Hunk, true, true, Neutral),
            Self::HunkImportance => ("hunk_importance", "importance", Hunk, true, true, Neutral),
            Self::AposdDiff => ("aposd_diff", "diff_probes", Diff, false, true, Design),
            Self::AposdFile => ("aposd_file", "file_probes", File, false, true, Design),
            Self::AposdFn => ("aposd_fn", "fn_probes", Function, false, true, Design),
            Self::TestQuality => (
                "test_quality",
                "test_quality_probes",
                File,
                false,
                false,
                Test,
            ),
            Self::ConcurrencyAndActors => (
                "concurrency_and_actors",
                "concurrency_probes",
                File,
                false,
                false,
                Design,
            ),
            Self::ResilienceAndObservability => (
                "resilience_and_observability",
                "resilience_probes",
                File,
                false,
                false,
                Design,
            ),
            Self::TypeAndDomain => (
                "type_and_domain",
                "type_domain_probes",
                File,
                false,
                false,
                Design,
            ),
            Self::ArchitectureAndDdd => (
                "architecture_and_ddd",
                "architecture_ddd_probes",
                File,
                false,
                false,
                Design,
            ),
            Self::DistributedAndOtp => (
                "distributed_and_otp",
                "distributed_otp_probes",
                File,
                false,
                false,
                Design,
            ),
            Self::TestCaseQuality => (
                "test_case_quality",
                "test_case_quality_probes",
                Function,
                false,
                false,
                Test,
            ),
            Self::TestPairQuality => (
                "test_pair_quality",
                "test_pair_quality_probes",
                TestPair,
                false,
                false,
                Test,
            ),
        };
        Spec {
            name,
            key,
            kind,
            softmax,
            required,
            family,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        self.spec().name
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|head| head.name() == name)
    }

    pub(crate) const fn family(self) -> Family {
        self.spec().family
    }
}
