//! Design probes from A Philosophy of Software Design (APOSD); the `sN_M`
//! prefix names the book's chapter and section.
use super::{missing, smell, Probe};

pub(super) const DIFF: &[Probe] = &[
    smell(
        "s21_2_diff_adds_exposed_option",
        "adds an exposed option",
        "The change adds a configuration knob or parameter that callers must now understand.",
        &[
            "Could the module choose a sensible default instead of asking the caller?",
            "Do most callers pass the same value?",
        ],
        "Pick the default inside the module and expose an option only when callers genuinely differ.",
    ),
    smell(
        "s2_2_diff_shows_change_amplification",
        "change amplification",
        "A single conceptual change required edits in many places.",
        &[
            "Count the places edited for one idea: is the knowledge they share duplicated?",
            "Would the next similar change touch the same set of files?",
        ],
        "Pull the shared knowledge into one owner so the next change happens in one place.",
    ),
    smell(
        "s2_4_diff_adds_special_case",
        "adds a special case",
        "The change adds a branch or flag for one specific situation.",
        &[
            "Could the general path handle this case with a better representation?",
            "Will more cases like this follow?",
        ],
        "Generalise the normal path so the case is handled by construction instead of a branch.",
    ),
    smell(
        "s16_1_diff_adds_dependency_between_modules",
        "adds a cross-module dependency",
        "The change makes one module depend on another it did not use before.",
        &[
            "Does the dependency point toward the module that owns the policy?",
            "Could the needed capability be passed in or exposed through an existing interface?",
        ],
        "Invert or narrow the dependency so modules stay independently changeable.",
    ),
    smell(
        "s9_3_diff_same_fix_many_places",
        "same fix in many places",
        "The same edit was repeated across several locations.",
        &[
            "Are the repeated edits identical in intent?",
            "Would a missed location now behave differently?",
        ],
        "Extract the repeated logic once and call it from each site.",
    ),
    smell(
        "s6_2_interface_growth_from_features",
        "interface grows per feature",
        "A general interface gained methods or parameters for a specific feature.",
        &[
            "Is the new member useful to more than this one caller?",
            "Could the feature be built from the existing operations?",
        ],
        "Keep the interface general and build the feature on top of it.",
    ),
    smell(
        "s15_3_diff_lengthens_caveats",
        "lengthens caveats",
        "The change adds warnings or caveats to comments instead of simplifying the behaviour.",
        &[
            "Does the new caveat describe a trap callers can fall into?",
            "Could the code remove the trap instead of documenting it?",
        ],
        "Change the design so the caveat is unnecessary.",
    ),
    smell(
        "s19_2_diff_extends_abstraction_piecemeal",
        "extends an abstraction piecemeal",
        "An abstraction is stretched with a one-off addition rather than revisited.",
        &[
            "Does the abstraction still describe one coherent idea after this change?",
            "Is the addition a symptom of the abstraction not fitting the problem?",
        ],
        "Revisit the abstraction's boundary instead of bolting on another piece.",
    ),
    smell(
        "s3_1_diff_hardcodes_value",
        "hardcodes a value",
        "The change introduces a literal that encodes knowledge owned elsewhere.",
        &[
            "Is the value defined somewhere else already, or does it depend on configuration?",
            "Would changing it require finding every copy?",
        ],
        "Name the value at its owner and reference it.",
    ),
    smell(
        "s4_3_diff_leaks_detail_into_interface",
        "leaks detail into an interface",
        "Implementation detail now appears in a public signature or type.",
        &[
            "Do callers need this detail to use the interface correctly?",
            "Would changing the implementation now break callers?",
        ],
        "Hide the detail behind the interface and expose only what callers need.",
    ),
    smell(
        "s12_2_comments_missing_on_new_code",
        "new code lacks comments",
        "New non-obvious code arrives without comments that explain intent.",
        &[
            "Is there behaviour a reader cannot infer from names and types alone?",
            "Are invariants, units or reasons for a choice left unstated?",
        ],
        "Add comments that state intent and non-obvious constraints, not what the code literally does.",
    ),
    smell(
        "s12_2_comments_lag_complexity_growth",
        "comments lag complexity",
        "The code grew more complex but its comments did not keep up.",
        &[
            "Do existing comments still describe what the code does now?",
            "Is new complexity left unexplained?",
        ],
        "Update comments alongside the code, or simplify the code so less needs explaining.",
    ),
    smell(
        "s9_1_diff_coordinated_edits",
        "coordinated edits",
        "Several places must change together to stay consistent.",
        &[
            "Would forgetting one of the edits introduce a bug?",
            "Is the coupling between the edited places visible to the next reader?",
        ],
        "Bring the coupled pieces together or derive one from the other.",
    ),
    smell(
        "s15_1_diff_adds_code_without_comments",
        "added code lacks comments",
        "Code was added without accompanying explanation.",
        &[
            "Would a reviewer understand why this code exists without asking?",
            "Are edge cases or contracts documented?",
        ],
        "Document intent and contracts where they are not obvious from the code.",
    ),
    smell(
        "s6_6_adding_variant_requires_core_change",
        "variant needs a core change",
        "Adding a new variant required editing general-purpose core code.",
        &[
            "Does the core code switch on the variant?",
            "Will each future variant need the same core edit?",
        ],
        "Move variant-specific behaviour to the variant so the core stays closed to change.",
    ),
    smell(
        "s2_4_diff_duplicates_existing_logic",
        "duplicates existing logic",
        "The change reimplements logic that already exists elsewhere.",
        &[
            "Search for an existing helper or module doing the same thing.",
            "Would the two copies drift apart?",
        ],
        "Reuse the existing implementation, or extract one shared version.",
    ),
];

pub(super) const FILE: &[Probe] = &[
    smell(
        "s5_2_shared_global_state",
        "shared global state",
        "The file relies on mutable global or shared state.",
        &[
            "Which code paths read and write the state, and in what order?",
            "Could tests or concurrent callers interfere through it?",
        ],
        "Give the state one owner and pass it explicitly.",
    ),
    smell(
        "s18_2_event_handler_invocation_undocumented",
        "undocumented event handler",
        "Event handlers are registered without documenting when they run.",
        &[
            "Can a reader tell what triggers each handler and in what context?",
            "Are ordering or threading assumptions stated?",
        ],
        "Document each handler's trigger and guarantees at the registration site.",
    ),
    smell(
        "s10_6_transient_error_propagated",
        "transient error propagated",
        "Recoverable, transient failures are passed up to callers.",
        &[
            "Could this layer retry or absorb the failure?",
            "Does every caller now need the same handling?",
        ],
        "Handle transient failures where the knowledge to recover lives.",
    ),
    smell(
        "s5_8_instance_var_used_widely",
        "instance state used widely",
        "A field is read and written from many methods.",
        &[
            "Do the methods agree on the field's invariants?",
            "Could the field be a local or a parameter instead?",
        ],
        "Narrow the field's use or split the state by responsibility.",
    ),
    smell(
        "s10_7_duplicate_handlers",
        "duplicate error handlers",
        "Similar error-handling code is repeated.",
        &[
            "Do the handlers differ in any way that matters?",
            "Could one handler at a higher level cover them?",
        ],
        "Consolidate handling in one place.",
    ),
    smell(
        "s5_7_constructor_many_mandatory_args",
        "constructor needs many arguments",
        "Constructing the type requires many mandatory arguments.",
        &[
            "Do callers have to know values the type could default?",
            "Are arguments of the same type easy to swap by mistake?",
        ],
        "Default what the type can decide and group related arguments.",
    ),
    smell(
        "s10_5_more_checks_more_bugs",
        "many defensive checks",
        "The file adds many checks that each need correct handling.",
        &[
            "Are these checks guarding states that cannot happen?",
            "Could a stronger type rule them out?",
        ],
        "Define errors out of existence with types or defaults instead of checks.",
    ),
    smell(
        "s6_4_caller_specific_conditionals",
        "caller-specific conditionals",
        "General code branches on which caller is using it.",
        &[
            "Does the branch encode one caller's policy?",
            "Would a new caller need another branch?",
        ],
        "Move caller-specific behaviour to the caller.",
    ),
    smell(
        "s10_8_crashes_on_expected_errors",
        "crashes on expected errors",
        "Expected failures lead to panics or crashes.",
        &[
            "Can this failure occur in normal operation (bad input, missing file, network)?",
            "Does the crash lose user work or state?",
        ],
        "Return or handle the error; reserve crashes for broken invariants.",
    ),
    smell(
        "s18_2_generic_container_for_structured_data",
        "generic container for structured data",
        "Structured data travels in generic maps, tuples or lists.",
        &[
            "Do readers need to know positional or key conventions?",
            "Would a named type catch mistakes at compile time?",
        ],
        "Introduce a named type with named fields.",
    ),
    smell(
        "s10_7_bespoke_recovery_per_error",
        "bespoke recovery per error",
        "Each error case has its own recovery logic.",
        &[
            "Do the recovery paths really differ?",
            "Is each path tested?",
        ],
        "Aggregate errors so one recovery path handles them.",
    ),
    smell(
        "s5_5_classes_share_same_knowledge",
        "duplicated knowledge across types",
        "Several types encode the same design decision.",
        &[
            "Would changing the decision require editing all of them?",
            "Which type should own it?",
        ],
        "Give the decision one owner.",
    ),
    smell(
        "s21_2_config_knobs_exposed",
        "exposes configuration knobs",
        "The file exposes many configuration parameters.",
        &[
            "Do callers know enough to set these well?",
            "Which knobs are always left at their default?",
        ],
        "Compute good values internally and remove knobs nobody needs.",
    ),
    smell(
        "s10_3_precondition_errors_dominate",
        "precondition errors dominate",
        "Much of the code reports violated preconditions.",
        &[
            "Could the interface make invalid calls impossible?",
            "Are these errors reachable from real callers?",
        ],
        "Redesign the interface so the preconditions hold by construction.",
    ),
    smell(
        "s2_4_accumulated_flags_on_function",
        "accumulated flags",
        "A function takes several boolean or mode flags.",
        &[
            "Which flag combinations are valid?",
            "Do callers pass mostly the same flags?",
        ],
        "Split the function by mode or replace flags with an explicit type.",
    ),
    smell(
        "s10_1_handler_can_raise_secondary_error",
        "handler can fail again",
        "Error-handling code can itself fail.",
        &[
            "What happens if the handler's own operation fails?",
            "Is the original error preserved?",
        ],
        "Keep handlers simple and infallible, or report both failures.",
    ),
    smell(
        "s21_2_caller_must_know_ordering",
        "caller must know call order",
        "Callers must invoke operations in a particular order.",
        &[
            "What breaks if the order is wrong?",
            "Can the module enforce the order itself?",
        ],
        "Offer one operation that performs the sequence, or make wrong orders unrepresentable.",
    ),
    smell(
        "s2_2_high_cognitive_load_api",
        "high cognitive load API",
        "Using this API requires holding many details in mind.",
        &[
            "How many concepts must a caller learn to make a correct call?",
            "Which details could the API handle itself?",
        ],
        "Simplify the interface so common uses need little knowledge.",
    ),
    smell(
        "s2_3_dependency_on_external_format",
        "depends on an external format",
        "The code depends directly on an external format or protocol.",
        &[
            "Is the format parsed in one place or throughout?",
            "Would a format change ripple through the module?",
        ],
        "Translate the external format at the boundary.",
    ),
    smell(
        "s10_6_low_level_errors_pass_through",
        "low-level errors pass through",
        "Errors from lower layers reach callers unchanged.",
        &[
            "Can callers act on these errors in their own terms?",
            "Is context about the operation lost?",
        ],
        "Translate errors into the vocabulary of this layer.",
    ),
    smell(
        "s5_4_protocol_constants_scattered",
        "scattered protocol constants",
        "Protocol constants and magic values are spread around.",
        &[
            "Are the same values defined in more than one place?",
            "Does each use agree with the others?",
        ],
        "Define protocol constants once at their owner.",
    ),
    smell(
        "s6_6_switch_on_type_in_general_code",
        "switches on type in general code",
        "General code switches on concrete types or kinds.",
        &[
            "Will adding a new type require editing this switch?",
            "Could the behaviour live on the type?",
        ],
        "Move type-specific behaviour to the types.",
    ),
    missing(
        "s4_1_single_coherent_responsibility",
        "mixed responsibilities",
        "The file does not have one coherent responsibility.",
        &[
            "Can the file's purpose be stated in one sentence?",
            "Do parts of it change for unrelated reasons?",
        ],
        "Split it along its responsibilities.",
    ),
    missing(
        "s4_4_interface_small_relative_to_functionality",
        "shallow interface",
        "The interface is large relative to the functionality it provides.",
        &[
            "How much must callers know compared with the work the module does?",
            "Are there pass-through methods that add little?",
        ],
        "Deepen the module: fewer, more powerful operations that hide more work.",
    ),
];

pub(super) const FUNCTION: &[Probe] = &[
    smell(
        "s2_4_long_function_grown_over_time",
        "long, accreted function",
        "The function has grown long through incremental additions.",
        &[
            "Does it do several things a reader must untangle?",
            "Are there sections that could be named?",
        ],
        "Extract cohesive sections into well-named functions.",
    ),
    smell(
        "s6_8_many_edge_case_branches",
        "many edge-case branches",
        "The function handles many edge cases with separate branches.",
        &[
            "Could a different representation make the edge cases disappear?",
            "Is each branch tested?",
        ],
        "Generalise the normal path so edge cases need no special handling.",
    ),
    smell(
        "s6_8_null_checks_for_absent_state",
        "null checks for absent state",
        "The function repeatedly checks for missing or null state.",
        &[
            "Can the state actually be absent here?",
            "Could a type guarantee presence?",
        ],
        "Make absence impossible with types or defaults.",
    ),
    smell(
        "s9_3_repeated_statement_sequences",
        "repeated statement sequences",
        "The same sequence of statements appears more than once.",
        &[
            "Are the repeated sequences identical in intent?",
            "Would a fix in one copy be missed in another?",
        ],
        "Extract the sequence once.",
    ),
    smell(
        "s9_7_method_does_unrelated_tasks",
        "does unrelated tasks",
        "The function performs several unrelated tasks.",
        &[
            "Can its purpose be named without using 'and'?",
            "Do callers need all of the tasks together?",
        ],
        "Split it so each function does one thing.",
    ),
    smell(
        "s10_1_verbose_try_blocks_obscure_logic",
        "error handling obscures logic",
        "Error handling dominates and hides the main logic.",
        &[
            "Is the happy path easy to follow?",
            "Could errors be handled at a higher level?",
        ],
        "Separate error handling from the main flow or aggregate it.",
    ),
    smell(
        "s18_2_generic_container_for_structured_data",
        "generic container for structured data",
        "Structured data travels in generic maps, tuples or lists.",
        &[
            "Do readers need to know positional or key conventions?",
            "Would a named type catch mistakes at compile time?",
        ],
        "Introduce a named type with named fields.",
    ),
];
