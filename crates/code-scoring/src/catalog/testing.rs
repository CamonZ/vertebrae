//! Test quality probes for test files (`tq_`), test cases (`tc_`) and
//! production/test pairs (`tp_`).
use super::{missing, smell, Probe};

const MOCK_VERIFY: &[&str] = &[
    "Does the test assert on mock calls rather than on an observable result?",
    "Would the test still pass if the real behaviour broke?",
];
const MOCK_GUIDANCE: &str =
    "Assert on outcomes through the public interface; mock only the boundary that matters.";
const VACUOUS_VERIFY: &[&str] = &[
    "Can the assertion fail for any plausible bug?",
    "Is it asserting a constant, a tautology or only that no error was thrown?",
];
const VACUOUS_GUIDANCE: &str = "Assert the specific expected result of the behaviour under test.";
const TRIVIAL_VERIFY: &[&str] = &[
    "Does the test exercise logic, or only getters, constructors or framework wiring?",
    "Would deleting it lose any protection?",
];
const TRIVIAL_GUIDANCE: &str =
    "Spend tests on behaviour that can break; drop ones that only restate the code.";
const CONDITIONAL_VERIFY: &[&str] = &[
    "Are assertions inside branches or loops that might not run?",
    "Is anything skipped or early-returned?",
];
const CONDITIONAL_GUIDANCE: &str =
    "Make every assertion unconditional; split cases into separate tests.";
const SWALLOW_VERIFY: &[&str] = &[
    "Does the test catch and ignore errors?",
    "Would an unexpected failure still fail the test?",
];
const SWALLOW_GUIDANCE: &str =
    "Let unexpected errors fail the test; assert expected errors explicitly.";
const TIMING_VERIFY: &[&str] = &[
    "Does the test sleep or rely on wall-clock timing?",
    "Could scheduling differences make it fail intermittently?",
];
const TIMING_GUIDANCE: &str =
    "Coordinate with explicit signals, controlled clocks or deferred promises.";
const BEHAVIOUR_VERIFY: &[&str] = &[
    "Which user-visible or contract-level outcome does the test check?",
    "Would it catch a regression a user would notice?",
];
const BEHAVIOUR_GUIDANCE: &str =
    "Exercise the entry point callers use and assert its observable result.";
const EDGE_VERIFY: &[&str] = &[
    "Are boundaries, empty inputs and failure paths covered?",
    "Is the invariant that matters stated as an assertion?",
];
const EDGE_GUIDANCE: &str =
    "Add cases for boundaries and failures, or a property test over the input space.";
const INTERNALS_VERIFY: &[&str] = &[
    "Does the test reach into private fields or helpers?",
    "Would a behaviour-preserving refactor break it?",
];
const INTERNALS_GUIDANCE: &str = "Test through the public interface.";
const REIMPLEMENT_VERIFY: &[&str] = &[
    "Does the test compute its expectation with the same logic as the code?",
    "Would a shared bug pass unnoticed?",
];
const REIMPLEMENT_GUIDANCE: &str = "Use fixed expected values or an independent, simpler oracle.";

pub(super) const FILE: &[Probe] = &[
    smell(
        "tq_tests_mock_not_behavior",
        "tests mocks, not behaviour",
        "Tests check interactions with mocks rather than behaviour.",
        MOCK_VERIFY,
        MOCK_GUIDANCE,
    ),
    smell(
        "tq_coupled_to_internals",
        "coupled to internals",
        "Tests depend on private implementation details.",
        INTERNALS_VERIFY,
        INTERNALS_GUIDANCE,
    ),
    smell(
        "tq_vacuous_assertion",
        "vacuous assertions",
        "Assertions that cannot meaningfully fail.",
        VACUOUS_VERIFY,
        VACUOUS_GUIDANCE,
    ),
    smell(
        "tq_tests_trivial_boilerplate",
        "tests trivial boilerplate",
        "Tests cover trivial code such as getters or wiring.",
        TRIVIAL_VERIFY,
        TRIVIAL_GUIDANCE,
    ),
    smell(
        "tq_redundant_or_bloated_clones",
        "redundant or cloned tests",
        "Tests repeat each other with little variation.",
        &[
            "Do the tests differ in a way that matters?",
            "Would a table or property test express them more clearly?",
        ],
        "Merge near-duplicates into a table-driven or property test.",
    ),
    smell(
        "tq_flaky_or_sleepy_timing",
        "timing-dependent",
        "Tests depend on sleeps or wall-clock timing.",
        TIMING_VERIFY,
        TIMING_GUIDANCE,
    ),
    missing(
        "tq_tests_real_behavior_or_contract",
        "doesn't test real behaviour",
        "Tests do not exercise real behaviour or a public contract.",
        BEHAVIOUR_VERIFY,
        BEHAVIOUR_GUIDANCE,
    ),
    missing(
        "tq_covers_edge_case_or_invariant",
        "misses edge cases",
        "Tests do not cover edge cases or invariants.",
        EDGE_VERIFY,
        EDGE_GUIDANCE,
    ),
    smell(
        "tq_conditional_or_skipped_assertions",
        "conditional assertions",
        "Assertions may be skipped by branches or early returns.",
        CONDITIONAL_VERIFY,
        CONDITIONAL_GUIDANCE,
    ),
    smell(
        "tq_reimplements_production_logic",
        "reimplements production logic",
        "Tests recompute expectations with the production algorithm.",
        REIMPLEMENT_VERIFY,
        REIMPLEMENT_GUIDANCE,
    ),
    smell(
        "tq_leaks_global_or_env_state",
        "leaks global state",
        "Tests change global or environment state without restoring it.",
        &[
            "Does the test mutate env vars, singletons, files or stores?",
            "Is the state restored even when the test fails?",
        ],
        "Isolate state per test and restore it in teardown.",
    ),
    smell(
        "tq_overspecified_string_or_dom_match",
        "over-specified matching",
        "Tests match exact strings or DOM structure beyond the contract.",
        &[
            "Is the matched text or markup part of the public contract?",
            "Would a harmless wording or layout change break the test?",
        ],
        "Assert on roles, names and the parts of the output that are the contract.",
    ),
    smell(
        "tq_happy_path_only",
        "happy path only",
        "Tests cover only the success path.",
        &[
            "Which failure, empty or boundary inputs are untested?",
            "What does the code do when a dependency fails?",
        ],
        "Add failure and boundary cases.",
    ),
    smell(
        "tq_swallows_errors_in_test",
        "swallows errors",
        "Tests catch and ignore errors.",
        SWALLOW_VERIFY,
        SWALLOW_GUIDANCE,
    ),
];

pub(super) const CASE: &[Probe] = &[
    smell(
        "tc_tests_mock_not_behavior",
        "tests mocks, not behaviour",
        "This test checks interactions with mocks rather than behaviour.",
        MOCK_VERIFY,
        MOCK_GUIDANCE,
    ),
    smell(
        "tc_vacuous_assertion",
        "vacuous assertion",
        "This test's assertion cannot meaningfully fail.",
        VACUOUS_VERIFY,
        VACUOUS_GUIDANCE,
    ),
    smell(
        "tc_tests_trivial_boilerplate",
        "tests trivial boilerplate",
        "This test covers trivial code.",
        TRIVIAL_VERIFY,
        TRIVIAL_GUIDANCE,
    ),
    smell(
        "tc_conditional_or_skipped_assertions",
        "conditional assertions",
        "This test's assertions may be skipped.",
        CONDITIONAL_VERIFY,
        CONDITIONAL_GUIDANCE,
    ),
    smell(
        "tc_swallows_errors_in_test",
        "swallows errors",
        "This test catches and ignores errors.",
        SWALLOW_VERIFY,
        SWALLOW_GUIDANCE,
    ),
    smell(
        "tc_flaky_or_sleepy_timing",
        "timing-dependent",
        "This test depends on sleeps or wall-clock timing.",
        TIMING_VERIFY,
        TIMING_GUIDANCE,
    ),
    missing(
        "tc_tests_real_behavior_or_contract",
        "doesn't test real behaviour",
        "This test does not exercise real behaviour or a public contract.",
        BEHAVIOUR_VERIFY,
        BEHAVIOUR_GUIDANCE,
    ),
    missing(
        "tc_covers_edge_case_or_invariant",
        "misses edge cases",
        "This test does not cover an edge case or invariant.",
        EDGE_VERIFY,
        EDGE_GUIDANCE,
    ),
];

pub(super) const PAIR: &[Probe] = &[
    smell(
        "tp_misses_error_or_edge_branches",
        "misses error or edge branches",
        "The tests skip error or edge branches of the production code.",
        &[
            "Which branches of the production code have no test?",
            "Are failure paths exercised?",
        ],
        "Add tests for the untested branches.",
    ),
    smell(
        "tp_reimplements_prod_logic",
        "reimplements production logic",
        "The tests recompute expectations with the production algorithm.",
        REIMPLEMENT_VERIFY,
        REIMPLEMENT_GUIDANCE,
    ),
    smell(
        "tp_coupled_to_private_internals",
        "coupled to internals",
        "The tests depend on private implementation details.",
        INTERNALS_VERIFY,
        INTERNALS_GUIDANCE,
    ),
    smell(
        "tp_mock_bypasses_real_logic",
        "mocks bypass real logic",
        "Mocks replace the logic the tests should exercise.",
        MOCK_VERIFY,
        MOCK_GUIDANCE,
    ),
    missing(
        "tp_tests_actual_behavior",
        "doesn't test actual behaviour",
        "The tests do not exercise the production code's actual behaviour.",
        BEHAVIOUR_VERIFY,
        BEHAVIOUR_GUIDANCE,
    ),
    missing(
        "tp_well_aligned_with_code",
        "misaligned with the code",
        "The tests do not line up with what the production code does.",
        &[
            "Do the tests target the functions that changed?",
            "Do test names describe the production behaviour?",
        ],
        "Point the tests at the production behaviour they claim to cover.",
    ),
];
