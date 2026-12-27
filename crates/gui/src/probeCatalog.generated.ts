// Generated from vertebrae_code_scoring::CATALOG by generate-probe-catalog. Do not edit.
export const PROBE_CATALOG = {
  "bands": {
    "fires_at": 0.5,
    "strong_at": 0.8
  },
  "heads": [
    {
      "name": "block_form",
      "scope": "block",
      "probes": [
        {
          "id": "data_shape",
          "label": "data shape",
          "meaning": "Declares types, records or structures that hold data.",
          "review": null
        },
        {
          "id": "constants_and_config",
          "label": "constants and config",
          "meaning": "Defines constants, settings or configuration values.",
          "review": null
        },
        {
          "id": "checks",
          "label": "checks",
          "meaning": "Validates input or guards a precondition.",
          "review": null
        },
        {
          "id": "conversion",
          "label": "conversion",
          "meaning": "Converts, parses or formats data between representations.",
          "review": null
        },
        {
          "id": "rules_and_computation",
          "label": "rules and computation",
          "meaning": "Computes a result or applies a business or domain rule.",
          "review": null
        },
        {
          "id": "state_change",
          "label": "state change",
          "meaning": "Mutates state: assigns fields, updates stores or records.",
          "review": null
        },
        {
          "id": "outside_boundary",
          "label": "outside boundary",
          "meaning": "Talks to something outside the process: I/O, network, OS or a library boundary.",
          "review": null
        },
        {
          "id": "wiring",
          "label": "wiring",
          "meaning": "Connects components: construction, registration, routing or dependency setup.",
          "review": null
        },
        {
          "id": "presentation",
          "label": "presentation",
          "meaning": "Renders or lays out what a user sees.",
          "review": null
        },
        {
          "id": "test",
          "label": "test",
          "meaning": "Test code: setup, actions and assertions.",
          "review": null
        }
      ]
    },
    {
      "name": "block_subject",
      "scope": "block",
      "probes": [
        {
          "id": "background_jobs",
          "label": "background jobs",
          "meaning": "Scheduled, queued or long-running background work.",
          "review": null
        },
        {
          "id": "web_serving",
          "label": "web serving",
          "meaning": "HTTP handlers, routes and web server concerns.",
          "review": null
        },
        {
          "id": "command_line",
          "label": "command line",
          "meaning": "Command-line parsing and terminal interaction.",
          "review": null
        },
        {
          "id": "user_interface",
          "label": "user interface",
          "meaning": "Interactive UI components and their state.",
          "review": null
        },
        {
          "id": "storage",
          "label": "storage",
          "meaning": "Databases, files, caches and persistence.",
          "review": null
        },
        {
          "id": "messaging",
          "label": "messaging",
          "meaning": "Queues, events, pub/sub and message passing.",
          "review": null
        },
        {
          "id": "network_protocols",
          "label": "network protocols",
          "meaning": "Wire protocols, sockets and transport clients.",
          "review": null
        },
        {
          "id": "access_control",
          "label": "access control",
          "meaning": "Authentication, authorization and permissions.",
          "review": null
        },
        {
          "id": "analytics",
          "label": "analytics",
          "meaning": "Metrics, tracking and reporting.",
          "review": null
        },
        {
          "id": "data_processing",
          "label": "data processing",
          "meaning": "Transforming, aggregating or pipelining data.",
          "review": null
        },
        {
          "id": "ml_and_ai",
          "label": "ML and AI",
          "meaning": "Models, inference, prompts and training.",
          "review": null
        },
        {
          "id": "runtime_and_concurrency",
          "label": "runtime and concurrency",
          "meaning": "Tasks, threads, actors and scheduling.",
          "review": null
        },
        {
          "id": "platform_integration",
          "label": "platform integration",
          "meaning": "Operating system, desktop shell or platform APIs.",
          "review": null
        },
        {
          "id": "language_tooling",
          "label": "language tooling",
          "meaning": "Parsers, compilers, linters and code analysis.",
          "review": null
        },
        {
          "id": "build_and_delivery",
          "label": "build and delivery",
          "meaning": "Builds, packaging, CI and release.",
          "review": null
        },
        {
          "id": "business_domain",
          "label": "business domain",
          "meaning": "Rules and entities of the product's domain.",
          "review": null
        },
        {
          "id": "general_utility",
          "label": "general utility",
          "meaning": "Reusable helpers without a specific subject.",
          "review": null
        },
        {
          "id": "infrastructure",
          "label": "infrastructure",
          "meaning": "Deployment, provisioning and environment setup.",
          "review": null
        },
        {
          "id": "hardware_and_devices",
          "label": "hardware and devices",
          "meaning": "Devices, drivers and hardware access.",
          "review": null
        },
        {
          "id": "graphics_and_rendering",
          "label": "graphics and rendering",
          "meaning": "Drawing, graphics pipelines and visual rendering.",
          "review": null
        },
        {
          "id": "none",
          "label": "no clear subject",
          "meaning": "The model found no dominant subject.",
          "review": null
        }
      ]
    },
    {
      "name": "block_flags",
      "scope": "block",
      "probes": [
        {
          "id": "generated",
          "label": "generated code",
          "meaning": "This block looks machine-generated: codegen output, bindings or bulk boilerplate.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the file produced by a generator, and is the generator or its input also in this change?",
              "Was the output edited by hand where regeneration would overwrite it?"
            ],
            "guidance": "Review the generator or its input instead, and regenerate rather than hand-edit the output."
          }
        },
        {
          "id": "example",
          "label": "example code",
          "meaning": "This block reads like sample or demo code rather than production logic.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does this code run in production paths, or only in docs, demos or fixtures?",
              "Are placeholder values, credentials or shortcuts left in place?"
            ],
            "guidance": "Keep examples in docs, examples or test fixtures, and replace placeholders before shipping."
          }
        }
      ]
    },
    {
      "name": "hunk_doing",
      "scope": "hunk",
      "probes": [
        {
          "id": "new_behaviour",
          "label": "new behaviour",
          "meaning": "Adds behaviour that did not exist before.",
          "review": null
        },
        {
          "id": "behaviour_change",
          "label": "behaviour change",
          "meaning": "Changes what existing code does.",
          "review": null
        },
        {
          "id": "fix",
          "label": "fix",
          "meaning": "Corrects a defect.",
          "review": null
        },
        {
          "id": "shape_or_contract",
          "label": "shape or contract",
          "meaning": "Changes a type, signature or interface contract.",
          "review": null
        },
        {
          "id": "error_handling",
          "label": "error handling",
          "meaning": "Adds or changes how failures are handled.",
          "review": null
        },
        {
          "id": "migration",
          "label": "migration",
          "meaning": "Moves data or callers from one form to another.",
          "review": null
        },
        {
          "id": "call_site_update",
          "label": "call-site update",
          "meaning": "Updates callers after a change elsewhere.",
          "review": null
        },
        {
          "id": "wiring",
          "label": "wiring",
          "meaning": "Connects or registers components.",
          "review": null
        },
        {
          "id": "refactor",
          "label": "refactor",
          "meaning": "Restructures code without changing behaviour.",
          "review": null
        },
        {
          "id": "moved",
          "label": "moved",
          "meaning": "Moves code without changing it.",
          "review": null
        },
        {
          "id": "removal",
          "label": "removal",
          "meaning": "Deletes code or behaviour.",
          "review": null
        },
        {
          "id": "configuration",
          "label": "configuration",
          "meaning": "Changes settings or configuration.",
          "review": null
        },
        {
          "id": "test",
          "label": "test",
          "meaning": "Adds or changes tests.",
          "review": null
        },
        {
          "id": "docs_comments",
          "label": "docs and comments",
          "meaning": "Changes documentation or comments only.",
          "review": null
        },
        {
          "id": "formatting",
          "label": "formatting",
          "meaning": "Changes layout or style only.",
          "review": null
        },
        {
          "id": "generated",
          "label": "generated",
          "meaning": "Changes generated output.",
          "review": null
        },
        {
          "id": "other",
          "label": "other",
          "meaning": "None of the other categories fits.",
          "review": null
        }
      ]
    },
    {
      "name": "hunk_importance",
      "scope": "hunk",
      "probes": [
        {
          "id": "low",
          "label": "low importance",
          "meaning": "Unlikely to need close review.",
          "review": null
        },
        {
          "id": "medium",
          "label": "medium importance",
          "meaning": "Worth a normal review.",
          "review": null
        },
        {
          "id": "high",
          "label": "high importance",
          "meaning": "Deserves close review.",
          "review": null
        }
      ]
    },
    {
      "name": "aposd_diff",
      "scope": "diff",
      "probes": [
        {
          "id": "s21_2_diff_adds_exposed_option",
          "label": "adds an exposed option",
          "meaning": "The change adds a configuration knob or parameter that callers must now understand.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Could the module choose a sensible default instead of asking the caller?",
              "Do most callers pass the same value?"
            ],
            "guidance": "Pick the default inside the module and expose an option only when callers genuinely differ."
          }
        },
        {
          "id": "s2_2_diff_shows_change_amplification",
          "label": "change amplification",
          "meaning": "A single conceptual change required edits in many places.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Count the places edited for one idea: is the knowledge they share duplicated?",
              "Would the next similar change touch the same set of files?"
            ],
            "guidance": "Pull the shared knowledge into one owner so the next change happens in one place."
          }
        },
        {
          "id": "s2_4_diff_adds_special_case",
          "label": "adds a special case",
          "meaning": "The change adds a branch or flag for one specific situation.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Could the general path handle this case with a better representation?",
              "Will more cases like this follow?"
            ],
            "guidance": "Generalise the normal path so the case is handled by construction instead of a branch."
          }
        },
        {
          "id": "s16_1_diff_adds_dependency_between_modules",
          "label": "adds a cross-module dependency",
          "meaning": "The change makes one module depend on another it did not use before.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the dependency point toward the module that owns the policy?",
              "Could the needed capability be passed in or exposed through an existing interface?"
            ],
            "guidance": "Invert or narrow the dependency so modules stay independently changeable."
          }
        },
        {
          "id": "s9_3_diff_same_fix_many_places",
          "label": "same fix in many places",
          "meaning": "The same edit was repeated across several locations.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Are the repeated edits identical in intent?",
              "Would a missed location now behave differently?"
            ],
            "guidance": "Extract the repeated logic once and call it from each site."
          }
        },
        {
          "id": "s6_2_interface_growth_from_features",
          "label": "interface grows per feature",
          "meaning": "A general interface gained methods or parameters for a specific feature.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the new member useful to more than this one caller?",
              "Could the feature be built from the existing operations?"
            ],
            "guidance": "Keep the interface general and build the feature on top of it."
          }
        },
        {
          "id": "s15_3_diff_lengthens_caveats",
          "label": "lengthens caveats",
          "meaning": "The change adds warnings or caveats to comments instead of simplifying the behaviour.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the new caveat describe a trap callers can fall into?",
              "Could the code remove the trap instead of documenting it?"
            ],
            "guidance": "Change the design so the caveat is unnecessary."
          }
        },
        {
          "id": "s19_2_diff_extends_abstraction_piecemeal",
          "label": "extends an abstraction piecemeal",
          "meaning": "An abstraction is stretched with a one-off addition rather than revisited.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the abstraction still describe one coherent idea after this change?",
              "Is the addition a symptom of the abstraction not fitting the problem?"
            ],
            "guidance": "Revisit the abstraction's boundary instead of bolting on another piece."
          }
        },
        {
          "id": "s3_1_diff_hardcodes_value",
          "label": "hardcodes a value",
          "meaning": "The change introduces a literal that encodes knowledge owned elsewhere.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the value defined somewhere else already, or does it depend on configuration?",
              "Would changing it require finding every copy?"
            ],
            "guidance": "Name the value at its owner and reference it."
          }
        },
        {
          "id": "s4_3_diff_leaks_detail_into_interface",
          "label": "leaks detail into an interface",
          "meaning": "Implementation detail now appears in a public signature or type.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do callers need this detail to use the interface correctly?",
              "Would changing the implementation now break callers?"
            ],
            "guidance": "Hide the detail behind the interface and expose only what callers need."
          }
        },
        {
          "id": "s12_2_comments_missing_on_new_code",
          "label": "new code lacks comments",
          "meaning": "New non-obvious code arrives without comments that explain intent.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is there behaviour a reader cannot infer from names and types alone?",
              "Are invariants, units or reasons for a choice left unstated?"
            ],
            "guidance": "Add comments that state intent and non-obvious constraints, not what the code literally does."
          }
        },
        {
          "id": "s12_2_comments_lag_complexity_growth",
          "label": "comments lag complexity",
          "meaning": "The code grew more complex but its comments did not keep up.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do existing comments still describe what the code does now?",
              "Is new complexity left unexplained?"
            ],
            "guidance": "Update comments alongside the code, or simplify the code so less needs explaining."
          }
        },
        {
          "id": "s9_1_diff_coordinated_edits",
          "label": "coordinated edits",
          "meaning": "Several places must change together to stay consistent.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Would forgetting one of the edits introduce a bug?",
              "Is the coupling between the edited places visible to the next reader?"
            ],
            "guidance": "Bring the coupled pieces together or derive one from the other."
          }
        },
        {
          "id": "s15_1_diff_adds_code_without_comments",
          "label": "added code lacks comments",
          "meaning": "Code was added without accompanying explanation.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Would a reviewer understand why this code exists without asking?",
              "Are edge cases or contracts documented?"
            ],
            "guidance": "Document intent and contracts where they are not obvious from the code."
          }
        },
        {
          "id": "s6_6_adding_variant_requires_core_change",
          "label": "variant needs a core change",
          "meaning": "Adding a new variant required editing general-purpose core code.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the core code switch on the variant?",
              "Will each future variant need the same core edit?"
            ],
            "guidance": "Move variant-specific behaviour to the variant so the core stays closed to change."
          }
        },
        {
          "id": "s2_4_diff_duplicates_existing_logic",
          "label": "duplicates existing logic",
          "meaning": "The change reimplements logic that already exists elsewhere.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Search for an existing helper or module doing the same thing.",
              "Would the two copies drift apart?"
            ],
            "guidance": "Reuse the existing implementation, or extract one shared version."
          }
        }
      ]
    },
    {
      "name": "aposd_file",
      "scope": "file",
      "probes": [
        {
          "id": "s5_2_shared_global_state",
          "label": "shared global state",
          "meaning": "The file relies on mutable global or shared state.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Which code paths read and write the state, and in what order?",
              "Could tests or concurrent callers interfere through it?"
            ],
            "guidance": "Give the state one owner and pass it explicitly."
          }
        },
        {
          "id": "s18_2_event_handler_invocation_undocumented",
          "label": "undocumented event handler",
          "meaning": "Event handlers are registered without documenting when they run.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can a reader tell what triggers each handler and in what context?",
              "Are ordering or threading assumptions stated?"
            ],
            "guidance": "Document each handler's trigger and guarantees at the registration site."
          }
        },
        {
          "id": "s10_6_transient_error_propagated",
          "label": "transient error propagated",
          "meaning": "Recoverable, transient failures are passed up to callers.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Could this layer retry or absorb the failure?",
              "Does every caller now need the same handling?"
            ],
            "guidance": "Handle transient failures where the knowledge to recover lives."
          }
        },
        {
          "id": "s5_8_instance_var_used_widely",
          "label": "instance state used widely",
          "meaning": "A field is read and written from many methods.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do the methods agree on the field's invariants?",
              "Could the field be a local or a parameter instead?"
            ],
            "guidance": "Narrow the field's use or split the state by responsibility."
          }
        },
        {
          "id": "s10_7_duplicate_handlers",
          "label": "duplicate error handlers",
          "meaning": "Similar error-handling code is repeated.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do the handlers differ in any way that matters?",
              "Could one handler at a higher level cover them?"
            ],
            "guidance": "Consolidate handling in one place."
          }
        },
        {
          "id": "s5_7_constructor_many_mandatory_args",
          "label": "constructor needs many arguments",
          "meaning": "Constructing the type requires many mandatory arguments.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do callers have to know values the type could default?",
              "Are arguments of the same type easy to swap by mistake?"
            ],
            "guidance": "Default what the type can decide and group related arguments."
          }
        },
        {
          "id": "s10_5_more_checks_more_bugs",
          "label": "many defensive checks",
          "meaning": "The file adds many checks that each need correct handling.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Are these checks guarding states that cannot happen?",
              "Could a stronger type rule them out?"
            ],
            "guidance": "Define errors out of existence with types or defaults instead of checks."
          }
        },
        {
          "id": "s6_4_caller_specific_conditionals",
          "label": "caller-specific conditionals",
          "meaning": "General code branches on which caller is using it.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the branch encode one caller's policy?",
              "Would a new caller need another branch?"
            ],
            "guidance": "Move caller-specific behaviour to the caller."
          }
        },
        {
          "id": "s10_8_crashes_on_expected_errors",
          "label": "crashes on expected errors",
          "meaning": "Expected failures lead to panics or crashes.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can this failure occur in normal operation (bad input, missing file, network)?",
              "Does the crash lose user work or state?"
            ],
            "guidance": "Return or handle the error; reserve crashes for broken invariants."
          }
        },
        {
          "id": "s18_2_generic_container_for_structured_data",
          "label": "generic container for structured data",
          "meaning": "Structured data travels in generic maps, tuples or lists.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do readers need to know positional or key conventions?",
              "Would a named type catch mistakes at compile time?"
            ],
            "guidance": "Introduce a named type with named fields."
          }
        },
        {
          "id": "s10_7_bespoke_recovery_per_error",
          "label": "bespoke recovery per error",
          "meaning": "Each error case has its own recovery logic.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do the recovery paths really differ?",
              "Is each path tested?"
            ],
            "guidance": "Aggregate errors so one recovery path handles them."
          }
        },
        {
          "id": "s5_5_classes_share_same_knowledge",
          "label": "duplicated knowledge across types",
          "meaning": "Several types encode the same design decision.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Would changing the decision require editing all of them?",
              "Which type should own it?"
            ],
            "guidance": "Give the decision one owner."
          }
        },
        {
          "id": "s21_2_config_knobs_exposed",
          "label": "exposes configuration knobs",
          "meaning": "The file exposes many configuration parameters.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do callers know enough to set these well?",
              "Which knobs are always left at their default?"
            ],
            "guidance": "Compute good values internally and remove knobs nobody needs."
          }
        },
        {
          "id": "s10_3_precondition_errors_dominate",
          "label": "precondition errors dominate",
          "meaning": "Much of the code reports violated preconditions.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Could the interface make invalid calls impossible?",
              "Are these errors reachable from real callers?"
            ],
            "guidance": "Redesign the interface so the preconditions hold by construction."
          }
        },
        {
          "id": "s2_4_accumulated_flags_on_function",
          "label": "accumulated flags",
          "meaning": "A function takes several boolean or mode flags.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Which flag combinations are valid?",
              "Do callers pass mostly the same flags?"
            ],
            "guidance": "Split the function by mode or replace flags with an explicit type."
          }
        },
        {
          "id": "s10_1_handler_can_raise_secondary_error",
          "label": "handler can fail again",
          "meaning": "Error-handling code can itself fail.",
          "review": {
            "polarity": "smell",
            "verify": [
              "What happens if the handler's own operation fails?",
              "Is the original error preserved?"
            ],
            "guidance": "Keep handlers simple and infallible, or report both failures."
          }
        },
        {
          "id": "s21_2_caller_must_know_ordering",
          "label": "caller must know call order",
          "meaning": "Callers must invoke operations in a particular order.",
          "review": {
            "polarity": "smell",
            "verify": [
              "What breaks if the order is wrong?",
              "Can the module enforce the order itself?"
            ],
            "guidance": "Offer one operation that performs the sequence, or make wrong orders unrepresentable."
          }
        },
        {
          "id": "s2_2_high_cognitive_load_api",
          "label": "high cognitive load API",
          "meaning": "Using this API requires holding many details in mind.",
          "review": {
            "polarity": "smell",
            "verify": [
              "How many concepts must a caller learn to make a correct call?",
              "Which details could the API handle itself?"
            ],
            "guidance": "Simplify the interface so common uses need little knowledge."
          }
        },
        {
          "id": "s2_3_dependency_on_external_format",
          "label": "depends on an external format",
          "meaning": "The code depends directly on an external format or protocol.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the format parsed in one place or throughout?",
              "Would a format change ripple through the module?"
            ],
            "guidance": "Translate the external format at the boundary."
          }
        },
        {
          "id": "s10_6_low_level_errors_pass_through",
          "label": "low-level errors pass through",
          "meaning": "Errors from lower layers reach callers unchanged.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can callers act on these errors in their own terms?",
              "Is context about the operation lost?"
            ],
            "guidance": "Translate errors into the vocabulary of this layer."
          }
        },
        {
          "id": "s5_4_protocol_constants_scattered",
          "label": "scattered protocol constants",
          "meaning": "Protocol constants and magic values are spread around.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Are the same values defined in more than one place?",
              "Does each use agree with the others?"
            ],
            "guidance": "Define protocol constants once at their owner."
          }
        },
        {
          "id": "s6_6_switch_on_type_in_general_code",
          "label": "switches on type in general code",
          "meaning": "General code switches on concrete types or kinds.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Will adding a new type require editing this switch?",
              "Could the behaviour live on the type?"
            ],
            "guidance": "Move type-specific behaviour to the types."
          }
        },
        {
          "id": "s4_1_single_coherent_responsibility",
          "label": "mixed responsibilities",
          "meaning": "The file does not have one coherent responsibility.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Can the file's purpose be stated in one sentence?",
              "Do parts of it change for unrelated reasons?"
            ],
            "guidance": "Split it along its responsibilities."
          }
        },
        {
          "id": "s4_4_interface_small_relative_to_functionality",
          "label": "shallow interface",
          "meaning": "The interface is large relative to the functionality it provides.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "How much must callers know compared with the work the module does?",
              "Are there pass-through methods that add little?"
            ],
            "guidance": "Deepen the module: fewer, more powerful operations that hide more work."
          }
        }
      ]
    },
    {
      "name": "aposd_fn",
      "scope": "function",
      "probes": [
        {
          "id": "s2_4_long_function_grown_over_time",
          "label": "long, accreted function",
          "meaning": "The function has grown long through incremental additions.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does it do several things a reader must untangle?",
              "Are there sections that could be named?"
            ],
            "guidance": "Extract cohesive sections into well-named functions."
          }
        },
        {
          "id": "s6_8_many_edge_case_branches",
          "label": "many edge-case branches",
          "meaning": "The function handles many edge cases with separate branches.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Could a different representation make the edge cases disappear?",
              "Is each branch tested?"
            ],
            "guidance": "Generalise the normal path so edge cases need no special handling."
          }
        },
        {
          "id": "s6_8_null_checks_for_absent_state",
          "label": "null checks for absent state",
          "meaning": "The function repeatedly checks for missing or null state.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can the state actually be absent here?",
              "Could a type guarantee presence?"
            ],
            "guidance": "Make absence impossible with types or defaults."
          }
        },
        {
          "id": "s9_3_repeated_statement_sequences",
          "label": "repeated statement sequences",
          "meaning": "The same sequence of statements appears more than once.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Are the repeated sequences identical in intent?",
              "Would a fix in one copy be missed in another?"
            ],
            "guidance": "Extract the sequence once."
          }
        },
        {
          "id": "s9_7_method_does_unrelated_tasks",
          "label": "does unrelated tasks",
          "meaning": "The function performs several unrelated tasks.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can its purpose be named without using 'and'?",
              "Do callers need all of the tasks together?"
            ],
            "guidance": "Split it so each function does one thing."
          }
        },
        {
          "id": "s10_1_verbose_try_blocks_obscure_logic",
          "label": "error handling obscures logic",
          "meaning": "Error handling dominates and hides the main logic.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the happy path easy to follow?",
              "Could errors be handled at a higher level?"
            ],
            "guidance": "Separate error handling from the main flow or aggregate it."
          }
        },
        {
          "id": "s18_2_generic_container_for_structured_data",
          "label": "generic container for structured data",
          "meaning": "Structured data travels in generic maps, tuples or lists.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do readers need to know positional or key conventions?",
              "Would a named type catch mistakes at compile time?"
            ],
            "guidance": "Introduce a named type with named fields."
          }
        }
      ]
    },
    {
      "name": "test_quality",
      "scope": "file",
      "probes": [
        {
          "id": "tq_tests_mock_not_behavior",
          "label": "tests mocks, not behaviour",
          "meaning": "Tests check interactions with mocks rather than behaviour.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test assert on mock calls rather than on an observable result?",
              "Would the test still pass if the real behaviour broke?"
            ],
            "guidance": "Assert on outcomes through the public interface; mock only the boundary that matters."
          }
        },
        {
          "id": "tq_coupled_to_internals",
          "label": "coupled to internals",
          "meaning": "Tests depend on private implementation details.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test reach into private fields or helpers?",
              "Would a behaviour-preserving refactor break it?"
            ],
            "guidance": "Test through the public interface."
          }
        },
        {
          "id": "tq_vacuous_assertion",
          "label": "vacuous assertions",
          "meaning": "Assertions that cannot meaningfully fail.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can the assertion fail for any plausible bug?",
              "Is it asserting a constant, a tautology or only that no error was thrown?"
            ],
            "guidance": "Assert the specific expected result of the behaviour under test."
          }
        },
        {
          "id": "tq_tests_trivial_boilerplate",
          "label": "tests trivial boilerplate",
          "meaning": "Tests cover trivial code such as getters or wiring.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test exercise logic, or only getters, constructors or framework wiring?",
              "Would deleting it lose any protection?"
            ],
            "guidance": "Spend tests on behaviour that can break; drop ones that only restate the code."
          }
        },
        {
          "id": "tq_redundant_or_bloated_clones",
          "label": "redundant or cloned tests",
          "meaning": "Tests repeat each other with little variation.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do the tests differ in a way that matters?",
              "Would a table or property test express them more clearly?"
            ],
            "guidance": "Merge near-duplicates into a table-driven or property test."
          }
        },
        {
          "id": "tq_flaky_or_sleepy_timing",
          "label": "timing-dependent",
          "meaning": "Tests depend on sleeps or wall-clock timing.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test sleep or rely on wall-clock timing?",
              "Could scheduling differences make it fail intermittently?"
            ],
            "guidance": "Coordinate with explicit signals, controlled clocks or deferred promises."
          }
        },
        {
          "id": "tq_tests_real_behavior_or_contract",
          "label": "doesn't test real behaviour",
          "meaning": "Tests do not exercise real behaviour or a public contract.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Which user-visible or contract-level outcome does the test check?",
              "Would it catch a regression a user would notice?"
            ],
            "guidance": "Exercise the entry point callers use and assert its observable result."
          }
        },
        {
          "id": "tq_covers_edge_case_or_invariant",
          "label": "misses edge cases",
          "meaning": "Tests do not cover edge cases or invariants.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Are boundaries, empty inputs and failure paths covered?",
              "Is the invariant that matters stated as an assertion?"
            ],
            "guidance": "Add cases for boundaries and failures, or a property test over the input space."
          }
        },
        {
          "id": "tq_conditional_or_skipped_assertions",
          "label": "conditional assertions",
          "meaning": "Assertions may be skipped by branches or early returns.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Are assertions inside branches or loops that might not run?",
              "Is anything skipped or early-returned?"
            ],
            "guidance": "Make every assertion unconditional; split cases into separate tests."
          }
        },
        {
          "id": "tq_reimplements_production_logic",
          "label": "reimplements production logic",
          "meaning": "Tests recompute expectations with the production algorithm.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test compute its expectation with the same logic as the code?",
              "Would a shared bug pass unnoticed?"
            ],
            "guidance": "Use fixed expected values or an independent, simpler oracle."
          }
        },
        {
          "id": "tq_leaks_global_or_env_state",
          "label": "leaks global state",
          "meaning": "Tests change global or environment state without restoring it.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test mutate env vars, singletons, files or stores?",
              "Is the state restored even when the test fails?"
            ],
            "guidance": "Isolate state per test and restore it in teardown."
          }
        },
        {
          "id": "tq_overspecified_string_or_dom_match",
          "label": "over-specified matching",
          "meaning": "Tests match exact strings or DOM structure beyond the contract.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the matched text or markup part of the public contract?",
              "Would a harmless wording or layout change break the test?"
            ],
            "guidance": "Assert on roles, names and the parts of the output that are the contract."
          }
        },
        {
          "id": "tq_happy_path_only",
          "label": "happy path only",
          "meaning": "Tests cover only the success path.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Which failure, empty or boundary inputs are untested?",
              "What does the code do when a dependency fails?"
            ],
            "guidance": "Add failure and boundary cases."
          }
        },
        {
          "id": "tq_swallows_errors_in_test",
          "label": "swallows errors",
          "meaning": "Tests catch and ignore errors.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test catch and ignore errors?",
              "Would an unexpected failure still fail the test?"
            ],
            "guidance": "Let unexpected errors fail the test; assert expected errors explicitly."
          }
        }
      ]
    },
    {
      "name": "concurrency_and_actors",
      "scope": "file",
      "probes": [
        {
          "id": "cc_lock_held_across_io_or_await",
          "label": "lock held across I/O or await",
          "meaning": "A lock stays held while performing I/O or awaiting.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the guard alive across an await point or blocking call?",
              "Could another task deadlock or stall waiting on it?"
            ],
            "guidance": "Copy what you need, release the lock, then do the I/O."
          }
        },
        {
          "id": "cc_check_then_act_race",
          "label": "check-then-act race",
          "meaning": "State is checked and then acted on without holding it stable.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can the state change between the check and the action?",
              "Who else writes it concurrently?"
            ],
            "guidance": "Make the check and the action one atomic operation."
          }
        },
        {
          "id": "cc_unbounded_fan_out",
          "label": "unbounded fan-out",
          "meaning": "Work is spawned for every item without a limit.",
          "review": {
            "polarity": "smell",
            "verify": [
              "How many tasks can a large input create?",
              "What happens to memory and downstream services under load?"
            ],
            "guidance": "Bound concurrency with a semaphore, pool or buffered stream."
          }
        },
        {
          "id": "cc_fire_and_forget_task",
          "label": "fire-and-forget task",
          "meaning": "A task is spawned and never awaited or supervised.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Who sees the task's errors?",
              "Is it cancelled when its owner goes away?"
            ],
            "guidance": "Keep the handle, await or supervise it, and tie its lifetime to an owner."
          }
        },
        {
          "id": "cc_blocking_in_async_runtime",
          "label": "blocking in async code",
          "meaning": "Blocking work runs on an async executor thread.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does this call block on I/O, locks or heavy CPU?",
              "Could it starve other tasks on the runtime?"
            ],
            "guidance": "Move blocking work to a blocking pool or use the async equivalent."
          }
        },
        {
          "id": "cc_unbounded_queue_or_channel",
          "label": "unbounded queue",
          "meaning": "A queue or channel can grow without limit.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can producers outpace consumers?",
              "What bounds memory if they do?"
            ],
            "guidance": "Use a bounded channel and decide how to apply backpressure."
          }
        },
        {
          "id": "cc_actor_bottleneck_slow_io",
          "label": "actor bottleneck",
          "meaning": "An actor or single owner performs slow I/O inline.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do other messages wait while this I/O runs?",
              "Is the actor on the hot path for many callers?"
            ],
            "guidance": "Offload slow work from the actor and keep its loop responsive."
          }
        }
      ]
    },
    {
      "name": "resilience_and_observability",
      "scope": "file",
      "probes": [
        {
          "id": "ro_swallowed_error",
          "label": "swallowed error",
          "meaning": "An error is caught and silently ignored.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does anyone learn that the operation failed?",
              "Is the ignored failure truly harmless?"
            ],
            "guidance": "Handle, report or propagate the error; log it with context if it is ignored on purpose."
          }
        },
        {
          "id": "ro_context_free_error_or_log",
          "label": "error lacks context",
          "meaning": "Errors or logs lack the context needed to diagnose them.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Would an operator know which operation and input failed?",
              "Are identifiers and causes included?"
            ],
            "guidance": "Attach operation, identifiers and the cause to the error or log."
          }
        },
        {
          "id": "ro_n_plus_one_io",
          "label": "N+1 I/O",
          "meaning": "I/O happens once per item inside a loop.",
          "review": {
            "polarity": "smell",
            "verify": [
              "How many round trips does a large input cause?",
              "Is there a batch API?"
            ],
            "guidance": "Batch the I/O or load everything needed up front."
          }
        },
        {
          "id": "ro_unbounded_eager_loading",
          "label": "unbounded eager loading",
          "meaning": "Data is loaded fully into memory without a limit.",
          "review": {
            "polarity": "smell",
            "verify": [
              "How large can the input grow?",
              "Is all of it needed at once?"
            ],
            "guidance": "Paginate, stream or cap what is loaded."
          }
        },
        {
          "id": "ro_resource_leak_risk",
          "label": "resource leak risk",
          "meaning": "A resource may not be released on every path.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Is the resource released on error and early-return paths?",
              "Who owns its cleanup?"
            ],
            "guidance": "Tie cleanup to ownership (RAII, `finally`, `using`, defer)."
          }
        },
        {
          "id": "ro_assertion_vs_error_confusion",
          "label": "assertion used for errors",
          "meaning": "Assertions guard conditions that can fail in normal operation.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can this condition be false for valid inputs or environments?",
              "Are assertions disabled in some builds?"
            ],
            "guidance": "Return an error for expected failures; assert only invariants."
          }
        }
      ]
    },
    {
      "name": "type_and_domain",
      "scope": "file",
      "probes": [
        {
          "id": "td_parallel_booleans_or_nullable_state",
          "label": "parallel flags or nullable state",
          "meaning": "Several booleans or nullable fields encode one state.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Which combinations are invalid, and can they occur?",
              "Do callers check the flags consistently?"
            ],
            "guidance": "Model the states as one enum or discriminated union."
          }
        },
        {
          "id": "td_primitive_obsession",
          "label": "primitive obsession",
          "meaning": "Domain concepts are passed as raw strings or numbers.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Could two values of the same primitive type be swapped by mistake?",
              "Is validation repeated wherever the value is used?"
            ],
            "guidance": "Introduce a small domain type that validates on construction."
          }
        },
        {
          "id": "td_data_clumps",
          "label": "data clumps",
          "meaning": "The same group of values travels together.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do these values always appear together?",
              "Do they share invariants?"
            ],
            "guidance": "Group them into one named type."
          }
        },
        {
          "id": "td_feature_envy",
          "label": "feature envy",
          "meaning": "Code works mostly with another type's data.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does this logic belong with the data it reads?",
              "Would moving it shrink the interface?"
            ],
            "guidance": "Move the behaviour to the type that owns the data."
          }
        },
        {
          "id": "td_patternitis_speculative_abstraction",
          "label": "speculative abstraction",
          "meaning": "Abstractions exist for variation that is not present.",
          "review": {
            "polarity": "smell",
            "verify": [
              "How many real implementations does the abstraction have?",
              "Does deleting it move meaningful work into callers?"
            ],
            "guidance": "Inline the abstraction until real variation appears."
          }
        },
        {
          "id": "td_revalidating_internal_precondition",
          "label": "revalidates internal preconditions",
          "meaning": "Internal code re-checks what was already validated.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Where was the value validated first?",
              "Could a type carry the proof instead?"
            ],
            "guidance": "Validate once at the boundary and pass a validated type inward."
          }
        }
      ]
    },
    {
      "name": "architecture_and_ddd",
      "scope": "file",
      "probes": [
        {
          "id": "arch_dependency_rule_violation",
          "label": "dependency rule violation",
          "meaning": "Inner policy code depends on outer infrastructure.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does domain or core code import a framework, transport or storage module?",
              "Which side owns the policy?"
            ],
            "guidance": "Point the dependency inward: let the policy define an interface the infrastructure implements."
          }
        },
        {
          "id": "arch_anemic_domain_model",
          "label": "anemic domain model",
          "meaning": "Domain types hold data while services hold all the rules.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do invariants live outside the type they protect?",
              "Can callers put the type in an invalid state?"
            ],
            "guidance": "Move rules onto the domain types that own the data."
          }
        },
        {
          "id": "arch_domain_leaks_persistence_or_wire",
          "label": "domain leaks persistence or wire details",
          "meaning": "Domain code knows about storage or wire formats.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Do domain types carry database or serialization concerns?",
              "Would a schema change ripple into the domain?"
            ],
            "guidance": "Translate between domain and persistence or wire models at the boundary."
          }
        },
        {
          "id": "arch_mixed_io_and_domain_branching",
          "label": "I/O mixed with domain decisions",
          "meaning": "I/O and domain decisions are interleaved.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can the decision logic be tested without I/O?",
              "Are side effects scattered through the branches?"
            ],
            "guidance": "Separate a pure decision step from the I/O that executes it."
          }
        },
        {
          "id": "arch_state_mutation_before_validation",
          "label": "mutates before validating",
          "meaning": "State changes before the input is fully validated.",
          "review": {
            "polarity": "smell",
            "verify": [
              "What state remains if validation fails halfway?",
              "Can a partial update be observed?"
            ],
            "guidance": "Validate first, then apply the change atomically."
          }
        },
        {
          "id": "arch_missing_causation_correlation",
          "label": "missing causation or correlation IDs",
          "meaning": "Events or messages lack IDs linking cause and effect.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can you trace this event back to the request that caused it?",
              "Are IDs propagated across boundaries?"
            ],
            "guidance": "Carry correlation and causation IDs through messages and logs."
          }
        }
      ]
    },
    {
      "name": "distributed_and_otp",
      "scope": "file",
      "probes": [
        {
          "id": "ds_non_idempotent_retry_or_handler",
          "label": "non-idempotent retry",
          "meaning": "A retried operation or handler is not idempotent.",
          "review": {
            "polarity": "smell",
            "verify": [
              "What happens if the same message or request arrives twice?",
              "Is there a deduplication key?"
            ],
            "guidance": "Make the operation idempotent or deduplicate by a stable key."
          }
        },
        {
          "id": "ds_missing_timeout_or_deadline",
          "label": "missing timeout",
          "meaning": "A remote call or wait has no timeout or deadline.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can this wait forever if the other side stalls?",
              "Is a deadline propagated from the caller?"
            ],
            "guidance": "Add a timeout or propagate the caller's deadline."
          }
        },
        {
          "id": "ds_blocking_init_or_startup",
          "label": "blocking startup",
          "meaning": "Startup or initialization blocks on slow or remote work.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can the process start if the dependency is slow or down?",
              "Does a supervisor time out waiting for init?"
            ],
            "guidance": "Start fast and load slow dependencies asynchronously."
          }
        },
        {
          "id": "ds_unsupervised_or_unlinked_process",
          "label": "unsupervised process",
          "meaning": "A process or task runs without supervision or linking.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Who restarts it if it crashes?",
              "Does its owner learn about failures?"
            ],
            "guidance": "Run it under a supervisor or link it to its owner."
          }
        },
        {
          "id": "ds_partial_failure_inconsistent_state",
          "label": "partial failure leaves inconsistent state",
          "meaning": "A multi-step operation can fail halfway and leave state inconsistent.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Which steps have committed if a later one fails?",
              "Is there compensation or a transaction?"
            ],
            "guidance": "Use a transaction, an outbox or compensating actions."
          }
        }
      ]
    },
    {
      "name": "test_case_quality",
      "scope": "function",
      "probes": [
        {
          "id": "tc_tests_mock_not_behavior",
          "label": "tests mocks, not behaviour",
          "meaning": "This test checks interactions with mocks rather than behaviour.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test assert on mock calls rather than on an observable result?",
              "Would the test still pass if the real behaviour broke?"
            ],
            "guidance": "Assert on outcomes through the public interface; mock only the boundary that matters."
          }
        },
        {
          "id": "tc_vacuous_assertion",
          "label": "vacuous assertion",
          "meaning": "This test's assertion cannot meaningfully fail.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Can the assertion fail for any plausible bug?",
              "Is it asserting a constant, a tautology or only that no error was thrown?"
            ],
            "guidance": "Assert the specific expected result of the behaviour under test."
          }
        },
        {
          "id": "tc_tests_trivial_boilerplate",
          "label": "tests trivial boilerplate",
          "meaning": "This test covers trivial code.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test exercise logic, or only getters, constructors or framework wiring?",
              "Would deleting it lose any protection?"
            ],
            "guidance": "Spend tests on behaviour that can break; drop ones that only restate the code."
          }
        },
        {
          "id": "tc_conditional_or_skipped_assertions",
          "label": "conditional assertions",
          "meaning": "This test's assertions may be skipped.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Are assertions inside branches or loops that might not run?",
              "Is anything skipped or early-returned?"
            ],
            "guidance": "Make every assertion unconditional; split cases into separate tests."
          }
        },
        {
          "id": "tc_swallows_errors_in_test",
          "label": "swallows errors",
          "meaning": "This test catches and ignores errors.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test catch and ignore errors?",
              "Would an unexpected failure still fail the test?"
            ],
            "guidance": "Let unexpected errors fail the test; assert expected errors explicitly."
          }
        },
        {
          "id": "tc_flaky_or_sleepy_timing",
          "label": "timing-dependent",
          "meaning": "This test depends on sleeps or wall-clock timing.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test sleep or rely on wall-clock timing?",
              "Could scheduling differences make it fail intermittently?"
            ],
            "guidance": "Coordinate with explicit signals, controlled clocks or deferred promises."
          }
        },
        {
          "id": "tc_tests_real_behavior_or_contract",
          "label": "doesn't test real behaviour",
          "meaning": "This test does not exercise real behaviour or a public contract.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Which user-visible or contract-level outcome does the test check?",
              "Would it catch a regression a user would notice?"
            ],
            "guidance": "Exercise the entry point callers use and assert its observable result."
          }
        },
        {
          "id": "tc_covers_edge_case_or_invariant",
          "label": "misses edge cases",
          "meaning": "This test does not cover an edge case or invariant.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Are boundaries, empty inputs and failure paths covered?",
              "Is the invariant that matters stated as an assertion?"
            ],
            "guidance": "Add cases for boundaries and failures, or a property test over the input space."
          }
        }
      ]
    },
    {
      "name": "test_pair_quality",
      "scope": "test_pair",
      "probes": [
        {
          "id": "tp_misses_error_or_edge_branches",
          "label": "misses error or edge branches",
          "meaning": "The tests skip error or edge branches of the production code.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Which branches of the production code have no test?",
              "Are failure paths exercised?"
            ],
            "guidance": "Add tests for the untested branches."
          }
        },
        {
          "id": "tp_reimplements_prod_logic",
          "label": "reimplements production logic",
          "meaning": "The tests recompute expectations with the production algorithm.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test compute its expectation with the same logic as the code?",
              "Would a shared bug pass unnoticed?"
            ],
            "guidance": "Use fixed expected values or an independent, simpler oracle."
          }
        },
        {
          "id": "tp_coupled_to_private_internals",
          "label": "coupled to internals",
          "meaning": "The tests depend on private implementation details.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test reach into private fields or helpers?",
              "Would a behaviour-preserving refactor break it?"
            ],
            "guidance": "Test through the public interface."
          }
        },
        {
          "id": "tp_mock_bypasses_real_logic",
          "label": "mocks bypass real logic",
          "meaning": "Mocks replace the logic the tests should exercise.",
          "review": {
            "polarity": "smell",
            "verify": [
              "Does the test assert on mock calls rather than on an observable result?",
              "Would the test still pass if the real behaviour broke?"
            ],
            "guidance": "Assert on outcomes through the public interface; mock only the boundary that matters."
          }
        },
        {
          "id": "tp_tests_actual_behavior",
          "label": "doesn't test actual behaviour",
          "meaning": "The tests do not exercise the production code's actual behaviour.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Which user-visible or contract-level outcome does the test check?",
              "Would it catch a regression a user would notice?"
            ],
            "guidance": "Exercise the entry point callers use and assert its observable result."
          }
        },
        {
          "id": "tp_well_aligned_with_code",
          "label": "misaligned with the code",
          "meaning": "The tests do not line up with what the production code does.",
          "review": {
            "polarity": "missing_quality",
            "verify": [
              "Do the tests target the functions that changed?",
              "Do test names describe the production behaviour?"
            ],
            "guidance": "Point the tests at the production behaviour they claim to cover."
          }
        }
      ]
    }
  ]
} as const;
