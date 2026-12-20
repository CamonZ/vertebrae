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

impl Spec {
    const fn required(
        name: &'static str,
        key: &'static str,
        kind: UnitKind,
        softmax: bool,
        family: Family,
    ) -> Self {
        Self {
            name,
            key,
            kind,
            softmax,
            required: true,
            family,
        }
    }

    const fn optional(
        name: &'static str,
        key: &'static str,
        kind: UnitKind,
        family: Family,
    ) -> Self {
        Self {
            name,
            key,
            kind,
            softmax: false,
            required: false,
            family,
        }
    }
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

    pub(crate) const fn spec(self) -> Spec {
        use Family::{Design, Neutral, Test};
        use UnitKind::{Block, Diff, File, Function, Hunk, TestPair};

        match self {
            Self::BlockForm => Spec::required("block_form", "form", Block, true, Neutral),
            Self::BlockSubject => Spec::required("block_subject", "subject", Block, true, Neutral),
            Self::BlockFlags => Spec::required("block_flags", "block_flags", Block, false, Neutral),
            Self::HunkDoing => Spec::required("hunk_doing", "doing", Hunk, true, Neutral),
            Self::HunkImportance => {
                Spec::required("hunk_importance", "importance", Hunk, true, Neutral)
            }
            Self::AposdDiff => Spec::required("aposd_diff", "diff_probes", Diff, false, Design),
            Self::AposdFile => Spec::required("aposd_file", "file_probes", File, false, Design),
            Self::AposdFn => Spec::required("aposd_fn", "fn_probes", Function, false, Design),
            Self::TestQuality => Spec::optional("test_quality", "test_quality_probes", File, Test),
            Self::ConcurrencyAndActors => {
                Spec::optional("concurrency_and_actors", "concurrency_probes", File, Design)
            }
            Self::ResilienceAndObservability => Spec::optional(
                "resilience_and_observability",
                "resilience_probes",
                File,
                Design,
            ),
            Self::TypeAndDomain => {
                Spec::optional("type_and_domain", "type_domain_probes", File, Design)
            }
            Self::ArchitectureAndDdd => Spec::optional(
                "architecture_and_ddd",
                "architecture_ddd_probes",
                File,
                Design,
            ),
            Self::DistributedAndOtp => Spec::optional(
                "distributed_and_otp",
                "distributed_otp_probes",
                File,
                Design,
            ),
            Self::TestCaseQuality => Spec::optional(
                "test_case_quality",
                "test_case_quality_probes",
                Function,
                Test,
            ),
            Self::TestPairQuality => Spec::optional(
                "test_pair_quality",
                "test_pair_quality_probes",
                TestPair,
                Test,
            ),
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
